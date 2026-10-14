//! Generic per-node ergonomics: socket lookup and unlinked-default setting.
//!
//! [`NodeExt`] is blanket-implemented for everything implementing the generated `NodeMethods`,
//! so the 552 typed node newtypes and the base [`Node`](crate::types::nodes::Node) all get these
//! methods. Typed per-node RNA properties (e.g. `mode` on an extrude node) come from the
//! generated `*Methods` traits, not from here.
//! A dispatched unlinked-default write invalidates outstanding evaluated-mesh reservations;
//! socket lookup and other preflight failures preserve them.
use blr_sys::bpy::types::{NodeMethods, NodeSocket, NodeSocketMethods};
use blr_sys::{PyCollection, PyObjectBase, PyTypeMarker};
use pyo3::{conversion::IntoPyObjectExt, intern, prelude::*};

use crate::{error::BlError, result::Result, runtime::SessionAccess};

/// Finds a socket by name in a typed `inputs`/`outputs` collection (first match, like bpy);
/// unknown names produce a `ValueError` listing the available socket names.
fn socket_by_name(
    py: Python,
    sockets: &PyCollection<NodeSocket>,
    name: &str,
    side: &str,
) -> Result<NodeSocket> {
    if let Some(socket) = sockets.get_by_key(py, name)? {
        return Ok(socket);
    }
    let mut available = Vec::new();
    for socket in sockets.iter(py)? {
        available.push(socket.name(py)?);
    }
    Err(BlError::ValueError(format!(
        "node has no {side} socket named {name:?} (available: {available:?})"
    )))
}

/// Finds a socket by positional index in a typed collection; out-of-range indices produce a
/// `ValueError` with the socket count.
fn socket_by_index(
    py: Python,
    sockets: &PyCollection<NodeSocket>,
    index: usize,
    side: &str,
) -> Result<NodeSocket> {
    match sockets.get(py, index)? {
        Some(socket) => Ok(socket),
        None => Err(BlError::ValueError(format!(
            "node has no {side} socket at index {index} (socket count: {})",
            sockets.len(py)?
        ))),
    }
}

/// Converts a value before Python assignment dispatch, then invalidates evaluated-mesh
/// reservations even when Blender rejects the assignment.
fn set_socket_default_value<'py, V: IntoPyObject<'py>>(
    py: Python<'py>,
    socket: &NodeSocket,
    value: V,
) -> Result<()> {
    let value = value.into_bound_py_any(py)?;
    let result = socket.bind(py).setattr(intern!(py, "default_value"), value);
    crate::types::objects::mesh_geometry::invalidate_all_evaluated_mesh_slots();
    Ok(result?)
}

/// Generic socket access for any node (blanket-implemented over the generated `NodeMethods`).
pub trait NodeExt: NodeMethods {
    /// Returns the input socket named `name` (first match; nodes can have duplicate socket
    /// names — use [`NodeExt::input_at`] to disambiguate).
    fn input(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<NodeSocket> {
        let py = access.raw_python();
        socket_by_name(py, &self.inputs(py)?, name, "input")
    }
    /// Returns the input socket at positional `index`.
    fn input_at(&self, access: SessionAccess<'_, '_>, index: usize) -> Result<NodeSocket> {
        let py = access.raw_python();
        socket_by_index(py, &self.inputs(py)?, index, "input")
    }
    /// Returns the output socket named `name` (first match).
    fn output(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<NodeSocket> {
        let py = access.raw_python();
        socket_by_name(py, &self.outputs(py)?, name, "output")
    }
    /// Returns the output socket at positional `index`.
    fn output_at(&self, access: SessionAccess<'_, '_>, index: usize) -> Result<NodeSocket> {
        let py = access.raw_python();
        socket_by_index(py, &self.outputs(py)?, index, "output")
    }
    /// Returns the input socket named `name` downcast to the concrete socket newtype `S`
    /// (e.g. `NodeSocketFloat`) for typed `default_value` access; wrong socket types error.
    fn input_as<S: PyTypeMarker>(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<S> {
        let py = access.raw_python();
        Ok(self.input(access, name)?.downcast::<S>(py)?)
    }
    /// Sets the unlinked default (`socket.default_value`) of the input named `name`; pyo3
    /// converts `value`, bpy validates it. Value-less sockets (e.g. Geometry) error at the bpy
    /// layer.
    fn set_input<'py, V: IntoPyObject<'py>>(
        &self,
        access: SessionAccess<'_, 'py>,
        name: &str,
        value: V,
    ) -> Result<()> {
        let py = access.raw_python();
        let socket = self.input(access, name)?;
        set_socket_default_value(py, &socket, value)
    }
    /// Sets the unlinked default (`socket.default_value`) of the input at positional `index`;
    /// useful when a node has duplicate socket names. Rust-to-Python conversion happens before
    /// assignment dispatch. Value-less sockets (e.g. Geometry) error at the bpy layer.
    fn set_input_at<'py, V: IntoPyObject<'py>>(
        &self,
        access: SessionAccess<'_, 'py>,
        index: usize,
        value: V,
    ) -> Result<()> {
        let py = access.raw_python();
        let socket = self.input_at(access, index)?;
        set_socket_default_value(py, &socket, value)
    }
}

impl<T: NodeMethods> NodeExt for T {}
