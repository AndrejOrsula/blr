//! Generic per-node ergonomics: socket lookup and unlinked-default setting.
//!
//! [`NodeExt`] is blanket-implemented for everything implementing the generated `NodeMethods`,
//! so the 552 typed node newtypes and the base [`Node`](crate::types::nodes::Node) all get these
//! methods. Typed per-node RNA properties (e.g. `mode` on an extrude node) come from the
//! generated `*Methods` traits, not from here.
//! A dispatched unlinked-default write invalidates outstanding evaluated-mesh reservations;
//! socket lookup and other preflight failures preserve them.
use blr_sys::bpy::types::{NodeMethods, NodeSocket, NodeSocketMethods};
use blr_sys::{PyCollection, PyTypeMarker};
use pyo3::intern;
use pyo3::prelude::{IntoPyObject, Python};

use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::types::objects::mesh_geometry;
use crate::utils::python_helpers;
use crate::utils::transaction::DispatchOutcome;

/// Finds a socket by name in a typed `inputs`/`outputs` collection (first match, like bpy);
/// unknown names produce a `ValueError` listing the available socket names.
fn socket_by_name(
    py: Python<'_>,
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
    py: Python<'_>,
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
/// reservations and preserves dispatch uncertainty when Blender rejects the assignment.
fn set_socket_default_value<'py, V: IntoPyObject<'py>>(
    access: SessionAccess<'_, 'py>,
    py: Python<'py>,
    socket: &NodeSocket,
    value: V,
) -> Result<()> {
    let result = dispatch_socket_default_value(py, socket, value)?;
    finish_socket_default_dispatch(result, access.ensure_live())
}

fn dispatch_socket_default_value<'py, V: IntoPyObject<'py>>(
    py: Python<'py>,
    socket: &NodeSocket,
    value: V,
) -> Result<DispatchOutcome<()>> {
    use blr_sys::PyObjectBase;
    use pyo3::conversion::IntoPyObjectExt;
    use pyo3::types::PyAnyMethods;

    let value = value.into_bound_py_any(py)?;
    Ok(mesh_geometry::fenced_outcome(|| {
        socket.bind(py).setattr(intern!(py, "default_value"), value)
    }))
}

fn finish_socket_default_dispatch(
    dispatch: DispatchOutcome<()>,
    liveness: Result<()>,
) -> Result<()> {
    match dispatch {
        DispatchOutcome::Blocked(primary) => {
            python_helpers::finish_with_cleanup(Err(primary), liveness)
        }
        DispatchOutcome::Attempted(Ok(())) => liveness.map_err(|source| BlError::PartialMutation {
            operation: "set node input default",
            completed_steps: 1,
            source: Box::new(source),
        }),
        DispatchOutcome::Attempted(Err(source)) => {
            let primary = match source {
                BlError::PrimaryAndCleanup { .. } | BlError::PartialMutation { .. } => source,
                source @ (BlError::BuilderUninitializedFieldError(_)
                | BlError::DependencyError(_)
                | BlError::IoError(_)
                | BlError::PyError(_)
                | BlError::TypeError(_)
                | BlError::ResourceClosed { .. }
                | BlError::WrongOwner { .. }
                | BlError::StaleDocument { .. }
                | BlError::PrimaryAndValidation { .. }
                | BlError::OperatorOutcome(_)
                | BlError::OperatorAdapter(_)
                | BlError::ValueError(_)) => BlError::PartialMutation {
                    operation: "set node input default",
                    completed_steps: 0,
                    source: Box::new(source),
                },
            };
            python_helpers::finish_with_cleanup(Err(primary), liveness)
        }
    }
}

/// Generic socket access for any node (blanket-implemented over the generated `NodeMethods`).
pub trait NodeExt: NodeMethods {
    /// Returns the input socket named `name` (first match; nodes can have duplicate socket
    /// names — use [`NodeExt::input_at`] to disambiguate).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] listing the available input socket names when none is
    /// named `name`. Python exceptions from reading the node's `inputs` are propagated.
    fn input(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<NodeSocket> {
        let py = access.checked_python()?;
        socket_by_name(py, &self.inputs(py)?, name, "input")
    }
    /// Returns the input socket at positional `index`.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] with the socket count when `index` is out of range.
    /// Python exceptions from reading the node's `inputs` are propagated.
    fn input_at(&self, access: SessionAccess<'_, '_>, index: usize) -> Result<NodeSocket> {
        let py = access.checked_python()?;
        socket_by_index(py, &self.inputs(py)?, index, "input")
    }
    /// Returns the output socket named `name` (first match).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] listing the available output socket names when none is
    /// named `name`. Python exceptions from reading the node's `outputs` are propagated.
    fn output(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<NodeSocket> {
        let py = access.checked_python()?;
        socket_by_name(py, &self.outputs(py)?, name, "output")
    }
    /// Returns the output socket at positional `index`.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] with the socket count when `index` is out of range.
    /// Python exceptions from reading the node's `outputs` are propagated.
    fn output_at(&self, access: SessionAccess<'_, '_>, index: usize) -> Result<NodeSocket> {
        let py = access.checked_python()?;
        socket_by_index(py, &self.outputs(py)?, index, "output")
    }
    /// Returns the input socket named `name` downcast to the concrete socket newtype `S`
    /// (e.g. `NodeSocketFloat`) for typed `default_value` access; wrong socket types error.
    ///
    /// # Errors
    ///
    /// Returns the lookup errors of [`NodeExt::input`], and a Python `TypeError` converted to
    /// [`BlError::PyError`] when the socket is not an `S`.
    ///
    /// ```compile_fail
    /// use blr::blr_sys::bpy::types::ShaderNodeMath;
    /// use blr::{Mesh, NodeExt, SessionAccess};
    ///
    /// fn reject_non_socket(node: &ShaderNodeMath, access: SessionAccess<'_, '_>) {
    ///     let _ = node.input_as::<Mesh>(access, "Geometry");
    /// }
    /// ```
    fn input_as<S: NodeSocketMethods + PyTypeMarker>(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
    ) -> Result<S> {
        use blr_sys::PyObjectBase;

        let py = access.checked_python()?;
        Ok(self.input(access, name)?.downcast::<S>(py)?)
    }
    /// Returns the input socket at positional `index` downcast to the concrete socket newtype
    /// `S` (e.g. `NodeSocketFloat`) for typed `default_value` access; wrong socket types error.
    /// This disambiguates duplicate socket names while retaining the same lookup and downcast
    /// errors as [`NodeExt::input_at`] followed by
    /// [`PyObjectBase::downcast`](blr_sys::PyObjectBase::downcast).
    ///
    /// # Errors
    ///
    /// Returns the lookup errors of [`NodeExt::input_at`], and a Python `TypeError` converted to
    /// [`BlError::PyError`] when the socket is not an `S`.
    ///
    /// ```compile_fail
    /// use blr::blr_sys::bpy::types::ShaderNodeMath;
    /// use blr::{Mesh, NodeExt, SessionAccess};
    ///
    /// fn reject_non_socket(node: &ShaderNodeMath, access: SessionAccess<'_, '_>) {
    ///     let _ = node.input_at_as::<Mesh>(access, 0);
    /// }
    /// ```
    fn input_at_as<S: NodeSocketMethods + PyTypeMarker>(
        &self,
        access: SessionAccess<'_, '_>,
        index: usize,
    ) -> Result<S> {
        use blr_sys::PyObjectBase;

        let py = access.checked_python()?;
        Ok(self.input_at(access, index)?.downcast::<S>(py)?)
    }
    /// Sets the unlinked default (`socket.default_value`) of the input named `name`; pyo3
    /// converts `value`, bpy validates it. Value-less sockets (e.g. Geometry) error at the bpy
    /// layer.
    ///
    /// # Errors
    ///
    /// Returns the lookup errors of [`NodeExt::input`] and Python exceptions from converting
    /// `value`; these preserve evaluated-mesh reservations. When Blender rejects the dispatched
    /// assignment, returns [`BlError::PartialMutation`] after invalidating those reservations.
    fn set_input<'py, V: IntoPyObject<'py>>(
        &self,
        access: SessionAccess<'_, 'py>,
        name: &str,
        value: V,
    ) -> Result<()> {
        let py = access.checked_python()?;
        let socket = self.input(access, name)?;
        set_socket_default_value(access, py, &socket, value)
    }
    /// Sets the unlinked default (`socket.default_value`) of the input at positional `index`;
    /// useful when a node has duplicate socket names. Rust-to-Python conversion happens before
    /// assignment dispatch. Value-less sockets (e.g. Geometry) error at the bpy layer.
    ///
    /// # Errors
    ///
    /// Returns the lookup errors of [`NodeExt::input_at`] and Python exceptions from converting
    /// `value`; these preserve evaluated-mesh reservations. When Blender rejects the dispatched
    /// assignment, returns [`BlError::PartialMutation`] after invalidating those reservations.
    fn set_input_at<'py, V: IntoPyObject<'py>>(
        &self,
        access: SessionAccess<'_, 'py>,
        index: usize,
        value: V,
    ) -> Result<()> {
        let py = access.checked_python()?;
        let socket = self.input_at(access, index)?;
        set_socket_default_value(access, py, &socket, value)
    }
}

impl<T: NodeMethods> NodeExt for T {}

#[cfg(test)]
mod tests {
    use crate::error::BlError;
    use crate::types::nodes::NodeSocket;
    use crate::types::objects::mesh_geometry::EvaluatedMeshReservation;
    use crate::utils::test_tracing;
    use crate::utils::transaction::DispatchOutcome;
    use blr_sys::{PyObjectBase, PyTypeMarker};
    use pyo3::exceptions::PyValueError;
    use pyo3::prelude::{Bound, IntoPyObject, PyAny, PyErr, PyResult, Python};
    use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods};
    use std::ffi::CString;

    struct FailingPyConversion;

    impl<'py> IntoPyObject<'py> for FailingPyConversion {
        type Target = PyAny;
        type Output = Bound<'py, PyAny>;
        type Error = PyErr;

        fn into_pyobject(self, _py: Python<'py>) -> PyResult<Self::Output> {
            Err(PyValueError::new_err("intentional conversion failure"))
        }
    }

    fn fake_socket(py: Python<'_>, code: &str) -> NodeSocket {
        let globals = PyDict::new(py);
        let source = CString::new(code).expect("fake socket source has no interior NUL");
        py.run(source.as_c_str(), Some(&globals), None)
            .expect("create fake socket");
        let socket = globals
            .get_item("socket")
            .expect("read fake socket")
            .expect("fake socket exists");
        NodeSocket::__from_obj(socket.unbind())
    }

    fn reserve_slot(evaluated_object: usize) -> EvaluatedMeshReservation {
        EvaluatedMeshReservation::reserve(u64::MAX - 2, i64::MAX, evaluated_object)
            .expect("unique evaluated mesh slot is available")
    }

    #[test]
    fn setter_mutation_then_error_is_typed_partial_and_invalidates_reservation() {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| {
            let socket = fake_socket(
                py,
                r"
class FakeSocket:
    def __init__(self):
        self.events = []
        self.value = 0
    @property
    def default_value(self):
        return self.value
    @default_value.setter
    def default_value(self, value):
        self.events.append(value)
        self.value = value
        raise RuntimeError('setter failed after mutation')
socket = FakeSocket()
",
            );
            let reservation = reserve_slot(usize::MAX - 2);
            let result = super::dispatch_socket_default_value(py, &socket, 17_i64);
            let result = super::finish_socket_default_dispatch(
                result.expect("convert input before dispatch"),
                Ok(()),
            );
            assert!(
                matches!(
                    &result,
                    Err(BlError::PartialMutation {
                        operation: "set node input default",
                        completed_steps: 0,
                        source,
                    }) if matches!(source.as_ref(), BlError::PyError(_))
                ),
                "setter failure is classified as partial mutation"
            );
            let raw = socket.bind(py);
            assert_eq!(
                raw.getattr("value")
                    .expect("read fake socket value")
                    .extract::<i64>()
                    .expect("extract fake socket value"),
                17
            );
            assert_eq!(
                raw.getattr("events")
                    .expect("read setter events")
                    .len()
                    .expect("count setter events"),
                1
            );
            assert!(
                matches!(
                    EvaluatedMeshReservation::reserve(u64::MAX - 2, i64::MAX, usize::MAX - 2),
                    Err(BlError::ValueError(message)) if message.contains("invalidated by a dependency-graph change")
                ),
                "dispatched setter failure invalidates the reservation"
            );
            drop(reservation);
        });
    }

    #[test]
    fn conversion_failure_does_not_dispatch_or_invalidate_reservation() {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| {
            let socket = fake_socket(
                py,
                r"
class FakeSocket:
    def __init__(self):
        self.events = []
    @property
    def default_value(self):
        return None
    @default_value.setter
    def default_value(self, value):
        self.events.append(value)
socket = FakeSocket()
",
            );
            let reservation = reserve_slot(usize::MAX - 1);
            let result = super::dispatch_socket_default_value(py, &socket, FailingPyConversion);
            assert!(
                matches!(result, Err(BlError::PyError(_))),
                "conversion failure is returned"
            );
            assert_eq!(
                socket
                    .bind(py)
                    .getattr("events")
                    .expect("read setter events")
                    .len()
                    .expect("count setter events"),
                0
            );
            assert!(
                matches!(
                    EvaluatedMeshReservation::reserve(u64::MAX - 2, i64::MAX, usize::MAX - 1),
                    Err(BlError::ValueError(message)) if message.contains("outstanding")
                ),
                "conversion failure preserves the reservation"
            );
            drop(reservation);
        });
    }

    #[test]
    fn dispatched_success_with_dead_access_is_partial_mutation() {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| {
            let socket = fake_socket(
                py,
                r"
class FakeSocket:
    def __init__(self):
        self.value = 0
    @property
    def default_value(self):
        return self.value
    @default_value.setter
    def default_value(self, value):
        self.value = value
socket = FakeSocket()
",
            );
            let dispatch = super::dispatch_socket_default_value(py, &socket, 17_i64);
            let result = super::finish_socket_default_dispatch(
                dispatch.expect("convert input before dispatch"),
                Err(BlError::DependencyError("runtime invalidated".to_owned())),
            );
            assert!(
                matches!(
                    result,
                    Err(BlError::PartialMutation {
                        operation: "set node input default",
                        completed_steps: 1,
                        source,
                    }) if matches!(source.as_ref(), BlError::DependencyError(message) if message == "runtime invalidated")
                ),
                "dead access after dispatch is classified as partial mutation"
            );
            assert_eq!(
                socket
                    .bind(py)
                    .getattr("value")
                    .expect("read fake socket value")
                    .extract::<i64>()
                    .expect("extract fake socket value"),
                17
            );
        });
    }

    #[test]
    fn blocked_leading_fence_is_not_partial_mutation() {
        let result = super::finish_socket_default_dispatch(
            DispatchOutcome::Blocked(BlError::DependencyError("leading fence failed".to_owned())),
            Ok(()),
        );
        assert!(
            matches!(
                result,
                Err(BlError::DependencyError(message)) if message == "leading fence failed"
            ),
            "blocked leading fence preserves its dependency error"
        );
    }

    #[test]
    fn dispatch_and_liveness_failures_preserve_both_errors() {
        let result = super::finish_socket_default_dispatch(
            DispatchOutcome::Attempted(Err(BlError::PartialMutation {
                operation: "set node input default",
                completed_steps: 0,
                source: Box::new(BlError::ValueError("dispatch failed".to_owned())),
            })),
            Err(BlError::DependencyError("runtime invalidated".to_owned())),
        );
        assert!(
            matches!(
                result,
                Err(BlError::PrimaryAndCleanup { primary, cleanup })
                    if matches!(primary.as_ref(), BlError::PartialMutation { source, .. }
                        if matches!(source.as_ref(), BlError::ValueError(message) if message == "dispatch failed"))
                    && matches!(cleanup.as_ref(), BlError::DependencyError(message) if message == "runtime invalidated")
            ),
            "dispatch and liveness failures preserve both errors"
        );
    }
}
