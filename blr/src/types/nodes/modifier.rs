//! Blender 5.2 geometry-nodes modifier input plumbing.
//!
//! The 4.x IDProperty scheme (`modifier["Socket_N"]`) is gone in 5.x; group inputs live at
//! `modifier.properties.inputs.<identifier>.value` on RUNTIME-registered RNA types that the
//! static schema (and therefore `blr_sys`) cannot see. Everything below `properties` is
//! deliberately raw attribute access.
use blr_sys::bpy::types::{
    NodeTreeInterfaceMethods, NodeTreeMethods, NodesModifier, NodesModifierMethods,
};
use pyo3::{intern, prelude::*};

use crate::{error::BlError, result::Result};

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
    let tree = modifier.node_group(py)?;
    let mut available = Vec::new();
    for item in tree.interface(py)?.items_tree(py)?.iter(py)? {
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
        py: Python<'py>,
        key: &str,
        value: V,
    ) -> Result<()>;
    /// Reads a modifier-level group input value (same key resolution), extracted to `V`.
    fn input_value<'py, V: for<'a> FromPyObject<'a, 'py>>(
        &self,
        py: Python<'py>,
        key: &str,
    ) -> Result<V>;
    /// Drives the input identified by `key` from the named mesh attribute `attribute_name` instead
    /// of a single value: sets the input's mode to ATTRIBUTE and records the attribute name, then
    /// tags the owning object. An empty `attribute_name` is accepted (bpy treats it as "no
    /// attribute set yet"). Key resolution matches [`set_input`](NodesModifierExt::set_input);
    /// reading evaluated data afterwards still requires a `view_layer.update()`.
    fn set_input_attribute(&self, py: Python, key: &str, attribute_name: &str) -> Result<()>;
    /// Returns `Some(attribute_name)` when the input identified by `key` is in ATTRIBUTE mode, or
    /// `None` when it is in VALUE mode (the mode is authoritative — a stale attribute name left over
    /// from a previous ATTRIBUTE assignment is not reported while the input is in VALUE mode).
    fn input_attribute(&self, py: Python, key: &str) -> Result<Option<String>>;
    /// Returns whether the input identified by `key` is driven by an attribute (mode == ATTRIBUTE).
    fn input_uses_attribute(&self, py: Python, key: &str) -> Result<bool>;
}

impl NodesModifierExt for NodesModifier {
    fn set_input<'py, V: IntoPyObject<'py>>(
        &self,
        py: Python<'py>,
        key: &str,
        value: V,
    ) -> Result<()> {
        let item = input_item(self, py, key)?;
        // Force VALUE mode so the written value is authoritative even if the input was previously
        // switched to ATTRIBUTE (a value write alone is silently ignored in ATTRIBUTE mode).
        item.setattr(intern!(py, "type"), "VALUE")?;
        item.setattr(intern!(py, "value"), value)?;
        tag_owner(self, py)
    }

    fn input_value<'py, V: for<'a> FromPyObject<'a, 'py>>(
        &self,
        py: Python<'py>,
        key: &str,
    ) -> Result<V> {
        // `V::Error` is only bound `Into<PyErr>` (not `Into<BlError>`), so `?` cannot convert it
        // directly; route it through `PyErr` (which `BlError` does implement `From` for).
        Ok(input_item(self, py, key)?
            .getattr(intern!(py, "value"))?
            .extract::<V>()
            .map_err(Into::<PyErr>::into)?)
    }

    fn set_input_attribute(&self, py: Python, key: &str, attribute_name: &str) -> Result<()> {
        let item = input_item(self, py, key)?;
        item.setattr(intern!(py, "type"), "ATTRIBUTE")?;
        item.setattr(intern!(py, "attribute_name"), attribute_name)?;
        tag_owner(self, py)
    }

    fn input_uses_attribute(&self, py: Python, key: &str) -> Result<bool> {
        let mode: String = input_item(self, py, key)?
            .getattr(intern!(py, "type"))?
            .extract()?;
        Ok(mode == "ATTRIBUTE")
    }

    fn input_attribute(&self, py: Python, key: &str) -> Result<Option<String>> {
        let item = input_item(self, py, key)?;
        let mode: String = item.getattr(intern!(py, "type"))?.extract()?;
        if mode != "ATTRIBUTE" {
            return Ok(None);
        }
        Ok(Some(
            item.getattr(intern!(py, "attribute_name"))?.extract()?,
        ))
    }
}
