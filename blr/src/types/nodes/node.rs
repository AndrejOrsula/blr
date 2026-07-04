//! Generic per-node ergonomics: socket lookup and unlinked-default setting.
//!
//! [`NodeExt`] is blanket-implemented for everything implementing the generated `NodeMethods`,
//! so the 562 typed node newtypes and the base [`Node`](crate::types::nodes::Node) all get these
//! methods. Typed per-node RNA properties (e.g. `mode` on an extrude node) come from the
//! generated `*Methods` traits, not from here.
use blr_sys::bpy::types::{NodeMethods, NodeSocket};
use blr_sys::{PyObjectBase, PyTypeMarker};
use pyo3::{intern, prelude::*};

use crate::{error::BlError, result::Result};

/// Finds a socket by name in a bound `inputs`/`outputs` collection (first match, like bpy);
/// unknown names produce a `ValueError` listing the available socket names.
fn socket_by_name(sockets: &Bound<'_, PyAny>, name: &str, side: &str) -> Result<NodeSocket> {
    if let Ok(socket) = sockets.get_item(name) {
        return Ok(socket.extract()?);
    }
    let py = sockets.py();
    let mut available = Vec::new();
    for socket in sockets.try_iter()? {
        available.push(socket?.getattr(intern!(py, "name"))?.extract::<String>()?);
    }
    Err(BlError::ValueError(format!(
        "node has no {side} socket named {name:?} (available: {available:?})"
    )))
}

/// Finds a socket by positional index in a bound collection; out-of-range indices produce a
/// `ValueError` with the socket count.
fn socket_by_index(sockets: &Bound<'_, PyAny>, index: usize, side: &str) -> Result<NodeSocket> {
    match sockets.get_item(index) {
        Ok(socket) => Ok(socket.extract()?),
        Err(_) => Err(BlError::ValueError(format!(
            "node has no {side} socket at index {index} (socket count: {})",
            sockets.len()?
        ))),
    }
}

/// Generic socket access for any node (blanket-implemented over the generated `NodeMethods`).
pub trait NodeExt: NodeMethods {
    /// Returns the input socket named `name` (first match; nodes can have duplicate socket
    /// names — use [`NodeExt::input_at`] to disambiguate).
    fn input(&self, py: Python, name: &str) -> Result<NodeSocket> {
        socket_by_name(self.inputs(py)?.bind(py), name, "input")
    }
    /// Returns the input socket at positional `index`.
    fn input_at(&self, py: Python, index: usize) -> Result<NodeSocket> {
        socket_by_index(self.inputs(py)?.bind(py), index, "input")
    }
    /// Returns the output socket named `name` (first match).
    fn output(&self, py: Python, name: &str) -> Result<NodeSocket> {
        socket_by_name(self.outputs(py)?.bind(py), name, "output")
    }
    /// Returns the output socket at positional `index`.
    fn output_at(&self, py: Python, index: usize) -> Result<NodeSocket> {
        socket_by_index(self.outputs(py)?.bind(py), index, "output")
    }
    /// Returns the input socket named `name` downcast to the concrete socket newtype `S`
    /// (e.g. `NodeSocketFloat`) for typed `default_value` access; wrong socket types error.
    fn input_as<S: PyTypeMarker>(&self, py: Python, name: &str) -> Result<S> {
        Ok(self.input(py, name)?.downcast::<S>(py)?)
    }
    /// Sets the unlinked default (`socket.default_value`) of the input named `name`; pyo3
    /// converts `value`, bpy validates it. Value-less sockets (e.g. Geometry) error at the bpy
    /// layer.
    fn set_input<'py, V: IntoPyObject<'py>>(
        &self,
        py: Python<'py>,
        name: &str,
        value: V,
    ) -> Result<()> {
        self.input(py, name)?
            .bind(py)
            .setattr(intern!(py, "default_value"), value)?;
        Ok(())
    }
}

impl<T: NodeMethods> NodeExt for T {}
