//! Blender 5.2 geometry-nodes modifier input plumbing.
//!
//! The 4.x IDProperty scheme (`modifier["Socket_N"]`) is gone in 5.x; group inputs live at
//! `modifier.properties.inputs.<identifier>.value` on RUNTIME-registered RNA types that the
//! static schema (and therefore `blr_sys`) cannot see. Everything below `properties` is
//! deliberately raw attribute access.
use blr_sys::bpy::types::{
    NodeTreeInterfaceMethods, NodeTreeMethods, NodesModifier, NodesModifierBakeMethods,
    NodesModifierMethods,
};
use blr_sys::PyObjectBase;
use pyo3::exceptions::PyAttributeError;
use pyo3::types::{PyDict, PyList};
use pyo3::{intern, prelude::*};

use crate::types::TempOverride;
use crate::utils::pyx::finish_with_cleanup;
use crate::{bpy, error::BlError, result::Result, runtime::SessionAccess};

// Re-exported (publicly) so callers can name the bake config enums without reaching into `blr_sys`,
// matching the crate's other config-enum re-exports.
pub use blr_sys::bpy::types::{
    NodesModifierBake_bake_mode, NodesModifierBake_bake_target, NodesModifier_bake_target,
};

/// Resolves `key` — a `Socket_N` identifier (tried directly) or an interface socket NAME
/// (resolved through the group's `items_tree`, first INPUT match) — to the modifier's per-input
/// item object (`{name, value, type, attribute_name}` for value sockets).
fn input_item<'py>(
    modifier: &NodesModifier,
    py: Python<'py>,
    key: &str,
) -> Result<Bound<'py, PyAny>> {
    let inputs = modifier
        .bind(py)
        .getattr(intern!(py, "properties"))?
        .getattr(intern!(py, "inputs"))?;
    if let Ok(item) = inputs.getattr(key) {
        return Ok(item);
    }
    // Resolving a socket NAME requires the assigned group's interface; a modifier without a
    // node group (or a tree without an interface) cannot resolve any name.
    let tree = modifier.node_group(py)?.ok_or_else(|| {
        BlError::ValueError(format!(
            "geometry-nodes modifier has no node group assigned, cannot resolve input {key:?}"
        ))
    })?;
    let interface = tree.interface(py)?.ok_or_else(|| {
        BlError::ValueError(format!(
            "geometry-nodes modifier's node group has no interface, cannot resolve input {key:?}"
        ))
    })?;
    let mut available = Vec::new();
    for item in interface.items_tree(py)?.iter(py)? {
        let bound = item.bind(py);
        // Interface panels have no `in_out`; skip anything that is not an input socket.
        let Ok(in_out) = bound.getattr(intern!(py, "in_out")) else {
            continue;
        };
        if in_out.extract::<String>()? != "INPUT" {
            continue;
        }
        let name: String = bound.getattr(intern!(py, "name"))?.extract()?;
        let identifier: String = bound.getattr(intern!(py, "identifier"))?.extract()?;
        if name == key {
            return Ok(inputs.getattr(identifier.as_str())?);
        }
        available.push(format!("{name} ({identifier})"));
    }
    Err(BlError::ValueError(format!(
        "geometry-nodes modifier has no input {key:?} (available: {available:?})"
    )))
}

/// Tags the modifier's owning object so the depsgraph re-evaluates after a nested property write
/// (never `Depsgraph.update()` — it segfaults background bpy).
fn tag_owner(modifier: &NodesModifier, py: Python) -> Result<()> {
    modifier
        .bind(py)
        .getattr(intern!(py, "id_data"))?
        .call_method0(intern!(py, "update_tag"))?;
    Ok(())
}

/// Runs `bpy.context.view_layer.update()` so the modifier's `bakes` collection is populated/synced
/// before a bake (never `Depsgraph.update()` — it segfaults background bpy).
fn sync_bakes(py: Python) -> Result<()> {
    py.import(intern!(py, "bpy"))?
        .getattr(intern!(py, "context"))?
        .getattr(intern!(py, "view_layer"))?
        .call_method0(intern!(py, "update"))?;
    Ok(())
}

/// Builds the operator context override (`object`/`active_object`/`selected_objects`) for the
/// modifier's owning object, and returns it with the object's `session_uid` and the modifier name —
/// the arguments the geometry-nodes bake operators require.
fn bake_context<'py>(
    modifier: &NodesModifier,
    py: Python<'py>,
) -> Result<(Bound<'py, PyDict>, i64, String)> {
    let object = modifier.bind(py).getattr(intern!(py, "id_data"))?;
    let session_uid: i64 = object.getattr(intern!(py, "session_uid"))?.extract()?;
    let name: String = modifier.bind(py).getattr(intern!(py, "name"))?.extract()?;
    let overrides = PyDict::new(py);
    overrides.set_item(intern!(py, "object"), &object)?;
    overrides.set_item(intern!(py, "active_object"), &object)?;
    overrides.set_item(intern!(py, "selected_objects"), PyList::new(py, [&object])?)?;
    Ok((overrides, session_uid, name))
}

/// Collects the `bake_id` of every bake entry in the modifier (one per `GeometryNodeBake` node and
/// per simulation zone).
fn bake_ids(modifier: &NodesModifier, py: Python) -> Result<Vec<i64>> {
    let mut ids = Vec::new();
    for bake in modifier.bakes(py)?.iter(py)? {
        ids.push(bake.bake_id(py)?);
    }
    Ok(ids)
}

/// Runs a per-entry bake operator (`geometry_node_bake_single` / `geometry_node_bake_delete_single`)
/// for one `bake_id`. Must be called while a [`TempOverride`] for the object is active.
fn bake_op_single(
    py: Python,
    op: &str,
    session_uid: i64,
    modifier_name: &str,
    bake_id: i64,
) -> Result<()> {
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "session_uid"), session_uid)?;
    kwargs.set_item(intern!(py, "modifier_name"), modifier_name)?;
    kwargs.set_item(intern!(py, "bake_id"), bake_id)?;
    bpy::ops_call(py, "object", op, &kwargs)?;
    Ok(())
}

/// Runs a simulation-cache operator (`simulation_nodes_cache_bake` / `simulation_nodes_cache_delete`)
/// with `selected=True`. Must be called while a [`TempOverride`] for the object is active.
fn sim_op(py: Python, op: &str) -> Result<()> {
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "selected"), true)?;
    bpy::ops_call(py, "object", op, &kwargs)?;
    Ok(())
}

/// Modifier-level group-input access for the generated [`NodesModifier`] newtype.
pub trait NodesModifierExt {
    /// Sets a modifier-level group input to a single value. `key` is an interface socket NAME or a
    /// `Socket_N` identifier; the write lands on `properties.inputs.<identifier>.value` and the
    /// owning object is tagged (`id_data.update_tag()`) so the depsgraph re-evaluates. The input is
    /// also reset to VALUE mode, so the value takes effect even if the input was previously driven
    /// by an attribute (see [`set_input_attribute`](NodesModifierExt::set_input_attribute)).
    /// Reading evaluated data afterwards still requires a `view_layer.update()`.
    fn set_input<'py, V: IntoPyObject<'py>>(
        &self,
        access: SessionAccess<'_, 'py>,
        key: &str,
        value: V,
    ) -> Result<()>;
    /// Reads a modifier-level group input value (same key resolution), extracted to `V`.
    fn input_value<'py, V: for<'a> FromPyObject<'a, 'py>>(
        &self,
        access: SessionAccess<'_, 'py>,
        key: &str,
    ) -> Result<V>;
    /// Drives the input identified by `key` from the named mesh attribute `attribute_name` instead
    /// of a single value: sets the input's mode to ATTRIBUTE and records the attribute name, then
    /// tags the owning object. An empty `attribute_name` is accepted (bpy treats it as "no
    /// attribute set yet"). Key resolution matches [`set_input`](NodesModifierExt::set_input);
    /// reading evaluated data afterwards still requires a `view_layer.update()`.
    fn set_input_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        key: &str,
        attribute_name: &str,
    ) -> Result<()>;
    /// Returns `Some(attribute_name)` when the input identified by `key` is in ATTRIBUTE mode, or
    /// `None` when it is in VALUE mode (the mode is authoritative — a stale attribute name left over
    /// from a previous ATTRIBUTE assignment is not reported while the input is in VALUE mode).
    fn input_attribute(&self, access: SessionAccess<'_, '_>, key: &str) -> Result<Option<String>>;
    /// Returns whether the input identified by `key` is driven by an attribute (mode == ATTRIBUTE).
    fn input_uses_attribute(&self, access: SessionAccess<'_, '_>, key: &str) -> Result<bool>;
    /// Bakes every bake entry in this modifier — each `GeometryNodeBake` node and each simulation
    /// zone (the latter as a single frame). Syncs `bakes` (`view_layer.update()`), then runs
    /// `geometry_node_bake_single` per entry under a context override for the owning object. Honors
    /// the bake target/directory configured on each entry (and the modifier's `bake_directory`). For
    /// a full-range simulation cache use [`bake_simulations`](NodesModifierExt::bake_simulations).
    fn bake(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Bakes a single bake entry by its `bake_id` (read from `self.bakes(py)?.iter(py)?`), via
    /// `geometry_node_bake_single`.
    fn bake_single(&self, access: SessionAccess<'_, '_>, bake_id: i64) -> Result<()>;
    /// Clears all baked data for this modifier: loops `bakes` running
    /// `geometry_node_bake_delete_single` per `bake_id` (there is no delete-all operator).
    fn delete_bakes(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Bakes all simulation zones on this modifier's object over the scene frame range
    /// (`simulation_nodes_cache_bake(selected=True)`) — the full-range path for simulation zones.
    fn bake_simulations(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Clears all simulation caches on this modifier's object
    /// (`simulation_nodes_cache_delete(selected=True)`).
    fn delete_simulations(&self, access: SessionAccess<'_, '_>) -> Result<()>;
}

impl NodesModifierExt for NodesModifier {
    fn set_input<'py, V: IntoPyObject<'py>>(
        &self,
        access: SessionAccess<'_, 'py>,
        key: &str,
        value: V,
    ) -> Result<()> {
        let py = access.raw_python();
        let item = input_item(self, py, key)?;
        // Force VALUE mode so the written value is authoritative even if the input was previously
        // switched to ATTRIBUTE (a value write alone is silently ignored in ATTRIBUTE mode).
        //
        // The `type` flip is committed before the `value` write, so if that write fails (e.g. a
        // type-mismatched value) the flip must be rolled back — otherwise a failed call would
        // silently discard the input's prior ATTRIBUTE binding. Capture the prior mode/binding
        // first and best-effort restore both if the value write errors.
        // Field-capable value sockets expose a `type` enum (VALUE/ATTRIBUTE); reference sockets
        // (Object/Material/Collection/Image/String/Menu) have no attribute mode and therefore no
        // `type` attribute. Only force VALUE mode when the toggle exists — reading it
        // unconditionally would spuriously fail for a reference input.
        let previous_type = match item.getattr(intern!(py, "type")) {
            Ok(previous_type) => Some(previous_type),
            Err(err) if err.is_instance_of::<PyAttributeError>(py) => None,
            Err(err) => return Err(err.into()),
        };
        let previous_attribute = item.getattr(intern!(py, "attribute_name")).ok();
        if previous_type.is_some() {
            item.setattr(intern!(py, "type"), "VALUE")?;
        }
        if let Err(err) = item.setattr(intern!(py, "value"), value) {
            if let Some(previous_type) = &previous_type {
                let _ = item.setattr(intern!(py, "type"), previous_type);
            }
            if let Some(previous_attribute) = previous_attribute {
                let _ = item.setattr(intern!(py, "attribute_name"), &previous_attribute);
            }
            return Err(err.into());
        }
        tag_owner(self, py)
    }

    fn input_value<'py, V: for<'a> FromPyObject<'a, 'py>>(
        &self,
        access: SessionAccess<'_, 'py>,
        key: &str,
    ) -> Result<V> {
        let py = access.raw_python();
        // `V::Error` is only bound `Into<PyErr>` (not `Into<BlError>`), so `?` cannot convert it
        // directly; route it through `PyErr` (which `BlError` does implement `From` for).
        Ok(input_item(self, py, key)?
            .getattr(intern!(py, "value"))?
            .extract::<V>()
            .map_err(Into::<PyErr>::into)?)
    }

    fn set_input_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        key: &str,
        attribute_name: &str,
    ) -> Result<()> {
        let py = access.raw_python();
        let item = input_item(self, py, key)?;
        item.setattr(intern!(py, "type"), "ATTRIBUTE")?;
        item.setattr(intern!(py, "attribute_name"), attribute_name)?;
        tag_owner(self, py)
    }

    fn input_uses_attribute(&self, access: SessionAccess<'_, '_>, key: &str) -> Result<bool> {
        let py = access.raw_python();
        // A reference input has no `type` toggle, so it can never be in ATTRIBUTE mode.
        match input_item(self, py, key)?.getattr(intern!(py, "type")) {
            Ok(mode) => Ok(mode.extract::<String>()? == "ATTRIBUTE"),
            Err(err) if err.is_instance_of::<PyAttributeError>(py) => Ok(false),
            Err(err) => Err(err.into()),
        }
    }

    fn input_attribute(&self, access: SessionAccess<'_, '_>, key: &str) -> Result<Option<String>> {
        let py = access.raw_python();
        let item = input_item(self, py, key)?;
        // A reference input has no `type` toggle, so it is never in ATTRIBUTE mode.
        let mode: String = match item.getattr(intern!(py, "type")) {
            Ok(type_attr) => type_attr.extract()?,
            Err(err) if err.is_instance_of::<PyAttributeError>(py) => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        if mode != "ATTRIBUTE" {
            return Ok(None);
        }
        Ok(Some(
            item.getattr(intern!(py, "attribute_name"))?.extract()?,
        ))
    }

    fn bake(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.raw_python();
        sync_bakes(py)?;
        let ids = bake_ids(self, py)?;
        let (overrides, session_uid, name) = bake_context(self, py)?;
        let mut guard = TempOverride::new(access, &overrides)?;
        let primary = (|| {
            for bake_id in ids {
                bake_op_single(py, "geometry_node_bake_single", session_uid, &name, bake_id)?;
            }
            Ok(())
        })();
        finish_with_cleanup(primary, guard.close(access))
    }

    fn bake_single(&self, access: SessionAccess<'_, '_>, bake_id: i64) -> Result<()> {
        let py = access.raw_python();
        sync_bakes(py)?;
        let (overrides, session_uid, name) = bake_context(self, py)?;
        let mut guard = TempOverride::new(access, &overrides)?;
        let primary = bake_op_single(py, "geometry_node_bake_single", session_uid, &name, bake_id);
        finish_with_cleanup(primary, guard.close(access))
    }

    fn delete_bakes(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.raw_python();
        sync_bakes(py)?;
        let ids = bake_ids(self, py)?;
        let (overrides, session_uid, name) = bake_context(self, py)?;
        let mut guard = TempOverride::new(access, &overrides)?;
        let primary = (|| {
            for bake_id in ids {
                bake_op_single(
                    py,
                    "geometry_node_bake_delete_single",
                    session_uid,
                    &name,
                    bake_id,
                )?;
            }
            Ok(())
        })();
        finish_with_cleanup(primary, guard.close(access))
    }

    fn bake_simulations(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.raw_python();
        let (overrides, ..) = bake_context(self, py)?;
        let mut guard = TempOverride::new(access, &overrides)?;
        let primary = sim_op(py, "simulation_nodes_cache_bake");
        finish_with_cleanup(primary, guard.close(access))
    }

    fn delete_simulations(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.raw_python();
        let (overrides, ..) = bake_context(self, py)?;
        let mut guard = TempOverride::new(access, &overrides)?;
        let primary = sim_op(py, "simulation_nodes_cache_delete");
        finish_with_cleanup(primary, guard.close(access))
    }
}
