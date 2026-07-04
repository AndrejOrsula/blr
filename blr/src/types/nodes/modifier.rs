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

/// Modifier-level group-input access for the generated [`NodesModifier`] newtype.
pub trait NodesModifierExt {
    /// Sets a modifier-level group input. `key` is an interface socket NAME or a `Socket_N`
    /// identifier; the write lands on `properties.inputs.<identifier>.value` and the owning
    /// object is tagged (`id_data.update_tag()`) so the depsgraph re-evaluates. Reading
    /// evaluated data afterwards still requires a `view_layer.update()`.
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
}

impl NodesModifierExt for NodesModifier {
    fn set_input<'py, V: IntoPyObject<'py>>(
        &self,
        py: Python<'py>,
        key: &str,
        value: V,
    ) -> Result<()> {
        input_item(self, py, key)?.setattr(intern!(py, "value"), value)?;
        // Nested property writes do not invalidate the depsgraph on their own; tag the owning
        // object instead (never `Depsgraph.update()` — it segfaults background bpy).
        self.bind(py)
            .getattr(intern!(py, "id_data"))?
            .call_method0(intern!(py, "update_tag"))?;
        Ok(())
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
}
