//! Group-interface ergonomics: declaring the sockets a node group exposes to its users
//! (group-instance nodes and the geometry-nodes modifier).
//!
//! [`NodeTreeInterfaceSocketExt::set_attribute`] configures an input for attribute use (domain +
//! default attribute name); the other socket hints — `set_force_non_field` ("single value"),
//! `set_hide_value` (UI), `set_default_input` (unlinked field source) — are generated setters on
//! the prelude'd `NodeTreeInterfaceSocketMethods`.
//! A dispatched socket creation or attribute configuration invalidates outstanding
//! evaluated-mesh reservations; validation failures before dispatch preserve them.
use blr_sys::bpy::types::{
    NodeSocketMethods, NodeTreeInterface, NodeTreeInterfaceSocket, NodeTreeInterfaceSocketMethods,
};
use blr_sys::{PyObjectBase, PyTypeMarker};
use std::cell::Cell;

// Re-exported (publicly) so callers can name the interface-socket config enums without reaching
// into `blr_sys`, matching the crate's other config-enum re-exports (`Modifier_type`, etc.).
pub use blr_sys::bpy::types::{
    NodeTreeInterfaceSocket_attribute_domain, NodeTreeInterfaceSocket_default_input,
};
use pyo3::intern;
use pyo3::prelude::{Bound, PyAny, Python};
use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods};

use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::types::nodes;
use crate::types::objects::mesh_geometry;
use crate::utils::python_helpers;
use crate::utils::transaction::{self, RollbackRunner};
use blr_sys::bpy::types::{NodeTreeInterfaceItem_item_type, NodeTreeInterfaceSocket_in_out};

/// Calls bpy's `interface.new_socket` via kwargs — the generated binding requires the optional
/// `parent` panel positionally and cannot express "no parent".
fn new_socket<'py>(
    interface: &NodeTreeInterface,
    py: Python<'py>,
    name: &str,
    in_out: &str,
    socket_type: &str,
) -> Result<Bound<'py, PyAny>> {
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "in_out"), in_out)?;
    kwargs.set_item(intern!(py, "socket_type"), socket_type)?;
    mesh_geometry::fenced(|| {
        interface
            .bind(py)
            .call_method(intern!(py, "new_socket"), (name,), Some(&kwargs))
    })
}

fn validate_socket_postcondition(
    actual_in_out: &str,
    actual_socket_type: &str,
    expected_in_out: &str,
    expected_socket_type: &str,
) -> Result<()> {
    if actual_in_out != expected_in_out {
        return Err(BlError::ValueError(format!(
            "interface socket direction changed (expected {expected_in_out}, got {actual_in_out})"
        )));
    }
    if actual_socket_type != expected_socket_type {
        return Err(BlError::ValueError(format!(
            "interface socket family changed (expected {expected_socket_type}, got {actual_socket_type})"
        )));
    }
    Ok(())
}

fn verify_socket_postcondition(
    socket: &Bound<'_, PyAny>,
    expected_in_out: &str,
    expected_socket_type: &str,
) -> Result<()> {
    let py = socket.py();
    let item_type: NodeTreeInterfaceItem_item_type =
        socket.getattr(intern!(py, "item_type"))?.extract()?;
    if item_type != NodeTreeInterfaceItem_item_type::Socket {
        return Err(BlError::ValueError(
            "interface.new_socket returned a non-socket item".to_string(),
        ));
    }
    let actual_in_out: NodeTreeInterfaceSocket_in_out =
        socket.getattr(intern!(py, "in_out"))?.extract()?;
    let actual_socket_type: String = socket.getattr(intern!(py, "bl_socket_idname"))?.extract()?;
    validate_socket_postcondition(
        actual_in_out.as_py_name(),
        &actual_socket_type,
        expected_in_out,
        expected_socket_type,
    )
}

/// Captures the complete ordered set of socket RNA identities currently exposed by an interface.
///
/// `items_tree` also contains panels. They are intentionally excluded from this snapshot: the
/// operation under test promises to add one socket, so the socket count and pointer set are the
/// post-create contract while unrelated panel membership remains untouched.
fn interface_socket_pointers(interface: &Bound<'_, PyAny>) -> Result<Vec<usize>> {
    let py = interface.py();
    let items = interface.getattr(intern!(py, "items_tree"))?;
    let mut pointers = Vec::new();
    for item in items.try_iter()? {
        let item = item?;
        let item_type: NodeTreeInterfaceItem_item_type =
            item.getattr(intern!(py, "item_type"))?.extract()?;
        if item_type == NodeTreeInterfaceItem_item_type::Socket {
            pointers.push(python_helpers::rna_pointer(item.as_any())?);
        }
    }
    Ok(pointers)
}

fn socket_membership_delta(before: &[usize], after: &[usize]) -> (Vec<usize>, Vec<usize>) {
    let added: Vec<usize> = after
        .iter()
        .copied()
        .filter(|pointer| !before.contains(pointer))
        .collect();
    let removed: Vec<usize> = before
        .iter()
        .copied()
        .filter(|pointer| !after.contains(pointer))
        .collect();
    (added, removed)
}

fn validate_socket_creation(
    before: &[usize],
    after: &[usize],
    returned_pointer: usize,
) -> Result<()> {
    let (added, removed) = socket_membership_delta(before, after);
    if after.len() != before.len() + 1
        || !removed.is_empty()
        || added.as_slice() != [returned_pointer].as_slice()
    {
        return Err(BlError::ValueError(format!(
            "interface.new_socket changed socket membership unexpectedly (before {before:?}, after {after:?}, returned pointer {returned_pointer})"
        )));
    }
    Ok(())
}

fn find_socket_by_pointer<'py>(
    interface: &Bound<'py, PyAny>,
    expected_pointer: usize,
) -> Result<Option<Bound<'py, PyAny>>> {
    let py = interface.py();
    let items = interface.getattr(intern!(py, "items_tree"))?;
    for item in items.try_iter()? {
        let item = item?;
        let item_type: NodeTreeInterfaceItem_item_type =
            item.getattr(intern!(py, "item_type"))?.extract()?;
        if item_type == NodeTreeInterfaceItem_item_type::Socket
            && python_helpers::rna_pointer(item.as_any())? == expected_pointer
        {
            return Ok(Some(item));
        }
    }
    Ok(None)
}

/// Removes only pointers proven to be added by the current operation, then checks that the socket
/// membership returned exactly to its pre-mutation snapshot. In particular, a returned
/// pre-existing or foreign pointer is never passed to `interface.remove`.
fn remove_added_sockets(
    interface: &Bound<'_, PyAny>,
    expected_before: &[usize],
    added_pointers: &[usize],
) -> Result<()> {
    let py = interface.py();
    for pointer in added_pointers.iter().rev().copied() {
        if let Some(item) = find_socket_by_pointer(interface, pointer)? {
            let result = mesh_geometry::fenced(|| {
                interface.call_method1(intern!(py, "remove"), (item, false))
            });
            result?;
        }
    }
    let after = interface_socket_pointers(interface)?;
    if after != expected_before {
        return Err(BlError::ValueError(format!(
            "interface socket rollback changed socket membership unexpectedly (expected {expected_before:?}, got {after:?})"
        )));
    }
    Ok(())
}

/// Finds additions only when every original socket remains in its original relative order.
fn socket_additions_preserving_original(before: &[usize], after: &[usize]) -> Option<Vec<usize>> {
    let mut original_index = 0;
    let mut added = Vec::new();
    for pointer in after.iter().copied() {
        if before.get(original_index) == Some(&pointer) {
            original_index += 1;
        } else if before.contains(&pointer) || added.contains(&pointer) {
            return None;
        } else {
            added.push(pointer);
        }
    }
    (original_index == before.len()).then_some(added)
}

/// Removes only a uniquely attributable socket. If the caller returned a readable RNA identity,
/// that witness must identify one of the additions; without a witness, exactly one addition and
/// an unchanged original sequence are required. Any other additions remain untouched.
fn remove_sockets_added_since(
    interface: &Bound<'_, PyAny>,
    expected_before: &[usize],
    returned_pointer: Option<usize>,
) -> Result<()> {
    let after = interface_socket_pointers(interface)?;
    if after == expected_before {
        return Ok(());
    }
    let added = socket_additions_preserving_original(expected_before, &after).ok_or_else(|| {
        BlError::ValueError(
            "interface socket rollback cannot attribute additions while original membership changed"
                .to_string(),
        )
    })?;

    let pointer_to_remove = match returned_pointer {
        Some(pointer) if expected_before.contains(&pointer) => {
            return Err(BlError::ValueError(
                "interface socket rollback returned pointer was pre-existing".to_string(),
            ));
        }
        Some(pointer) if added.contains(&pointer) => pointer,
        Some(_) => {
            return Err(BlError::ValueError(
                "interface socket rollback returned pointer was not a unique addition".to_string(),
            ));
        }
        None if added.len() == 1 => added[0],
        None => {
            return Err(BlError::ValueError(
                "interface socket rollback found no uniquely attributable addition".to_string(),
            ));
        }
    };
    remove_added_sockets(interface, expected_before, &[pointer_to_remove])
}

fn register_socket_rollback<'a>(
    runner: &mut RollbackRunner<'a>,
    interface: &NodeTreeInterface,
    py: Python<'a>,
    expected_before: Vec<usize>,
    returned_pointer_witness: &'a Cell<Option<usize>>,
) {
    let rollback_interface = interface.__pyo3_obj().clone_ref(py);
    runner.register_rollback(move || {
        remove_sockets_added_since(
            rollback_interface.bind(py),
            &expected_before,
            returned_pointer_witness.get(),
        )
    });
}

#[derive(Clone, Copy)]
struct SocketSpec<'spec> {
    name: &'spec str,
    in_out: &'spec str,
    socket_type: &'spec str,
}

fn create_socket<'a>(
    runner: &mut RollbackRunner<'a>,
    integrity: impl Fn() -> Result<()>,
    interface: &NodeTreeInterface,
    py: Python<'a>,
    spec: SocketSpec<'_>,
    before: &[usize],
    returned_pointer_witness: &'a Cell<Option<usize>>,
) -> Result<Bound<'a, PyAny>> {
    // Arm exact-identity cleanup before dispatch: new_socket may mutate the interface and then
    // fail, or any of the handle/membership readbacks below may fail before an added pointer is
    // known. Rollback discovers the delta from the pre-mutation snapshot and removes only it.
    register_socket_rollback(
        runner,
        interface,
        py,
        before.to_vec(),
        returned_pointer_witness,
    );
    let socket = runner.irreversible_step(|| {
        let primary = new_socket(interface, py, spec.name, spec.in_out, spec.socket_type);
        python_helpers::finish_with_cleanup(primary, integrity())
    })?;
    if socket.is_none() {
        return Err(BlError::ValueError(
            "interface.new_socket returned no socket".to_string(),
        ));
    }

    let returned_pointer =
        runner.non_restorable_step(|| python_helpers::rna_pointer(socket.as_any()))?;
    returned_pointer_witness.set(Some(returned_pointer));
    let after = runner.non_restorable_step(|| interface_socket_pointers(interface.bind(py)))?;
    runner.non_restorable_step(|| validate_socket_creation(before, &after, returned_pointer))?;
    Ok(socket)
}

fn add_socket<S: NodeSocketMethods + PyTypeMarker>(
    interface: &NodeTreeInterface,
    access: SessionAccess<'_, '_>,
    name: &str,
    in_out: &str,
) -> Result<NodeTreeInterfaceSocket> {
    let py = access.checked_python()?;
    let socket_type = nodes::bl_idname::<S>();
    let before = interface_socket_pointers(interface.bind(py))?;
    let returned_pointer_witness = Cell::new(None);
    transaction::run("add node interface socket", |runner| {
        let socket = create_socket(
            runner,
            || access.ensure_live(),
            interface,
            py,
            SocketSpec {
                name,
                in_out,
                socket_type,
            },
            &before,
            &returned_pointer_witness,
        )?;
        runner.non_restorable_step(|| verify_socket_postcondition(&socket, in_out, socket_type))?;
        runner.non_restorable_step(|| {
            socket
                .extract::<NodeTreeInterfaceSocket>()
                .map_err(Into::into)
        })
    })
}

/// Interface-building ergonomics for the generated [`NodeTreeInterface`] newtype.
pub trait NodeTreeInterfaceExt {
    /// Declares a new INPUT socket of socket type `S` (e.g. `NodeSocketFloat`) named `name`;
    /// the returned interface item carries the stable `Socket_N` identifier.
    ///
    /// # Errors
    ///
    /// Propagates the Python error if the current interface sockets cannot be read before creation.
    /// Once `new_socket` has been dispatched, any failure (Blender raising, no socket returned, an
    /// unexpected membership change, or a socket whose direction or type differs from the request)
    /// is reported as [`BlError::PartialMutation`] after the attributable new socket is removed; if
    /// that removal fails, [`BlError::PrimaryAndCleanup`] retains both errors.
    ///
    /// ```compile_fail
    /// use blr::types::nodes::NodeTreeInterfaceExt;
    /// use blr::{Mesh, NodeTreeInterface, SessionAccess};
    ///
    /// fn reject_non_socket(interface: &NodeTreeInterface, access: SessionAccess<'_, '_>) {
    ///     let _ = interface.add_input::<Mesh>(access, "Value");
    /// }
    /// ```
    fn add_input<S: NodeSocketMethods + PyTypeMarker>(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
    ) -> Result<NodeTreeInterfaceSocket>;
    /// Declares a new OUTPUT socket of socket type `S` named `name`.
    ///
    /// # Errors
    ///
    /// Propagates the Python error if the current interface sockets cannot be read before creation.
    /// Once `new_socket` has been dispatched, any failure (Blender raising, no socket returned, an
    /// unexpected membership change, or a socket whose direction or type differs from the request)
    /// is reported as [`BlError::PartialMutation`] after the attributable new socket is removed; if
    /// that removal fails, [`BlError::PrimaryAndCleanup`] retains both errors.
    fn add_output<S: NodeSocketMethods + PyTypeMarker>(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
    ) -> Result<NodeTreeInterfaceSocket>;
    /// Declares the Geometry INPUT + OUTPUT pair (both named "Geometry"), in that order, and
    /// returns `(input, output)`. Errors if the interface already has items: the NODES modifier
    /// feeds object geometry into the FIRST Geometry input socket, so geometry must come first.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before mutation if the interface already has items, and
    /// propagates Python errors from reading the interface. Once the first socket is dispatched,
    /// any failure creating or verifying either socket is reported as [`BlError::PartialMutation`]
    /// after the sockets created by this call are removed, or as [`BlError::PrimaryAndCleanup`] if
    /// that removal fails.
    fn add_geometry_io(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<(NodeTreeInterfaceSocket, NodeTreeInterfaceSocket)>;
}

impl NodeTreeInterfaceExt for NodeTreeInterface {
    fn add_input<S: NodeSocketMethods + PyTypeMarker>(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
    ) -> Result<NodeTreeInterfaceSocket> {
        add_socket::<S>(self, access, name, "INPUT")
    }

    fn add_output<S: NodeSocketMethods + PyTypeMarker>(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
    ) -> Result<NodeTreeInterfaceSocket> {
        add_socket::<S>(self, access, name, "OUTPUT")
    }

    fn add_geometry_io(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<(NodeTreeInterfaceSocket, NodeTreeInterfaceSocket)> {
        use blr_sys::bpy::types::NodeTreeInterfaceMethods;

        let py = access.checked_python()?;
        if !self.items_tree(py)?.iter(py)?.is_empty() {
            return Err(BlError::ValueError(
                "add_geometry_io requires an empty interface: the NODES modifier feeds object \
                 geometry into the FIRST Geometry input socket"
                    .to_string(),
            ));
        }
        let before = interface_socket_pointers(self.bind(py))?;
        let input_pointer_witness = Cell::new(None);
        let output_pointer_witness = Cell::new(None);
        transaction::run("add geometry node interface I/O", |runner| {
            let input = create_socket(
                runner,
                || access.ensure_live(),
                self,
                py,
                SocketSpec {
                    name: "Geometry",
                    in_out: "INPUT",
                    socket_type: "NodeSocketGeometry",
                },
                &before,
                &input_pointer_witness,
            )?;
            runner.non_restorable_step(|| {
                verify_socket_postcondition(&input, "INPUT", "NodeSocketGeometry")
            })?;
            let input = runner.non_restorable_step(|| {
                input
                    .extract::<NodeTreeInterfaceSocket>()
                    .map_err(Into::into)
            })?;

            let before_output =
                runner.non_restorable_step(|| interface_socket_pointers(self.bind(py)))?;
            let output = create_socket(
                runner,
                || access.ensure_live(),
                self,
                py,
                SocketSpec {
                    name: "Geometry",
                    in_out: "OUTPUT",
                    socket_type: "NodeSocketGeometry",
                },
                &before_output,
                &output_pointer_witness,
            )?;
            runner.non_restorable_step(|| {
                verify_socket_postcondition(&output, "OUTPUT", "NodeSocketGeometry")
            })?;
            let output = runner.non_restorable_step(|| {
                output
                    .extract::<NodeTreeInterfaceSocket>()
                    .map_err(Into::into)
            })?;

            Ok((input, output))
        })
    }
}

/// Attribute-input configuration for a group-interface socket — the design-time counterpart to the
/// modifier-side [`NodesModifierExt`](crate::types::nodes::NodesModifierExt) attribute inputs.
///
/// Implemented for the [`NodeTreeInterfaceSocket`] that `NodeTreeInterfaceExt::add_input`/
/// `NodeTreeInterfaceExt::add_geometry_io` return.
pub trait NodeTreeInterfaceSocketExt {
    /// Configures this input for attribute use: sets the attribute `domain` the modifier searches
    /// and a `default_name` default attribute name (pass `""` for none). The modifier can then
    /// drive the input from an attribute via
    /// [`NodesModifierExt::set_input_attribute`](crate::types::nodes::NodesModifierExt::set_input_attribute).
    /// The other interface-socket hints are generated setters on the prelude'd
    /// `NodeTreeInterfaceSocketMethods`: `set_force_non_field` (the "single value" toggle, the
    /// opposite of attribute use), `set_hide_value` (UI), and `set_default_input` (unlinked field
    /// source; socket-type constrained).
    ///
    /// # Errors
    ///
    /// Propagates the Python error if the current attribute domain or default name cannot be read.
    /// A failed setter, or a readback that differs from the requested value, is reported as
    /// [`BlError::PartialMutation`] after the previous values are restored, or as
    /// [`BlError::PrimaryAndCleanup`] if restoration also fails.
    fn set_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        domain: &NodeTreeInterfaceSocket_attribute_domain,
        default_name: &str,
    ) -> Result<()>;
}

fn configure_attribute_plan<'a>(
    runner: &mut RollbackRunner<'a>,
    set_domain: impl FnOnce() -> Result<()>,
    restore_domain: impl FnOnce() -> Result<()> + 'a,
    set_default_name: impl FnOnce() -> Result<()>,
    restore_default_name: impl FnOnce() -> Result<()> + 'a,
) -> Result<()> {
    runner.register_rollback(restore_domain);
    runner.non_restorable_step(set_domain)?;
    runner.register_rollback(restore_default_name);
    runner.non_restorable_step(set_default_name)?;
    Ok(())
}

fn set_attribute_domain_checked(
    socket: &NodeTreeInterfaceSocket,
    access: SessionAccess<'_, '_>,
    py: Python<'_>,
    expected: NodeTreeInterfaceSocket_attribute_domain,
) -> Result<()> {
    let result = mesh_geometry::fenced(|| socket.set_attribute_domain(py, &expected));
    python_helpers::finish_with_cleanup(result, access.ensure_live())?;
    let actual = socket.attribute_domain(py)?;
    validate_attribute_domain_readback(expected, actual)
}

fn set_default_attribute_name_checked(
    socket: &NodeTreeInterfaceSocket,
    access: SessionAccess<'_, '_>,
    py: Python<'_>,
    expected: &str,
) -> Result<()> {
    let result = mesh_geometry::fenced(|| socket.set_default_attribute_name(py, expected));
    python_helpers::finish_with_cleanup(result, access.ensure_live())?;
    let actual = socket.default_attribute_name(py)?;
    validate_default_attribute_name_readback(expected, &actual)
}

fn validate_attribute_domain_readback(
    expected: NodeTreeInterfaceSocket_attribute_domain,
    actual: NodeTreeInterfaceSocket_attribute_domain,
) -> Result<()> {
    if actual != expected {
        return Err(BlError::ValueError(format!(
            "interface socket attribute domain readback mismatch (expected {}, got {})",
            expected.as_py_name(),
            actual.as_py_name()
        )));
    }
    Ok(())
}

fn validate_default_attribute_name_readback(expected: &str, actual: &str) -> Result<()> {
    if actual != expected {
        return Err(BlError::ValueError(format!(
            "interface socket default attribute name readback mismatch (expected {expected:?}, got {actual:?})"
        )));
    }
    Ok(())
}

impl NodeTreeInterfaceSocketExt for NodeTreeInterfaceSocket {
    fn set_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        domain: &NodeTreeInterfaceSocket_attribute_domain,
        default_name: &str,
    ) -> Result<()> {
        let py = access.checked_python()?;
        let previous_domain = self.attribute_domain(py)?;
        let previous_default_name = self.default_attribute_name(py)?;

        transaction::run("configure node interface attribute", |runner| {
            configure_attribute_plan(
                runner,
                || set_attribute_domain_checked(self, access, py, *domain),
                move || set_attribute_domain_checked(self, access, py, previous_domain),
                || set_default_attribute_name_checked(self, access, py, default_name),
                move || {
                    set_default_attribute_name_checked(self, access, py, &previous_default_name)
                },
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::utils::test_tracing;
    use std::ffi::CString;

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct AttributeState {
        domain: &'static str,
        default_name: &'static str,
    }

    fn mutate(
        state: &RefCell<AttributeState>,
        attempt: &Cell<usize>,
        fail_at: usize,
        apply: impl FnOnce(&mut AttributeState),
    ) -> Result<()> {
        apply(&mut state.borrow_mut());
        let current = attempt.get();
        attempt.set(current + 1);
        if current == fail_at {
            Err(BlError::ValueError(format!(
                "attribute step {current} failed"
            )))
        } else {
            Ok(())
        }
    }

    #[test]
    fn attribute_plan_restores_both_fields_after_every_uncertain_failure() {
        let before = AttributeState {
            domain: "POINT",
            default_name: "old",
        };
        for fail_at in 0..2 {
            let state = Rc::new(RefCell::new(before.clone()));
            let attempt = Rc::new(Cell::new(0));
            let set_domain_state = Rc::clone(&state);
            let set_domain_attempt = Rc::clone(&attempt);
            let restore_domain_state = Rc::clone(&state);
            let set_name_state = Rc::clone(&state);
            let set_name_attempt = Rc::clone(&attempt);
            let restore_name_state = Rc::clone(&state);

            let result = transaction::run("record interface attribute", |runner| {
                configure_attribute_plan(
                    runner,
                    move || {
                        mutate(&set_domain_state, &set_domain_attempt, fail_at, |state| {
                            state.domain = "FACE";
                        })
                    },
                    move || {
                        restore_domain_state.borrow_mut().domain = "POINT";
                        Ok(())
                    },
                    move || {
                        mutate(&set_name_state, &set_name_attempt, fail_at, |state| {
                            state.default_name = "new";
                        })
                    },
                    move || {
                        restore_name_state.borrow_mut().default_name = "old";
                        Ok(())
                    },
                )
            });

            assert!(result.is_err(), "attribute plan step {fail_at} must fail");
            assert_eq!(*state.borrow(), before, "failure {fail_at} leaked state");
        }
    }

    #[test]
    fn socket_postcondition_accepts_only_requested_direction_and_family() {
        assert!(
            validate_socket_postcondition("INPUT", "NodeSocketFloat", "INPUT", "NodeSocketFloat",)
                .is_ok(),
            "matching socket direction and family must pass"
        );
        assert!(
            validate_socket_postcondition("OUTPUT", "NodeSocketFloat", "INPUT", "NodeSocketFloat",)
                .is_err(),
            "socket direction mismatch must fail"
        );
        assert!(
            validate_socket_postcondition("INPUT", "NodeSocketInt", "INPUT", "NodeSocketFloat",)
                .is_err(),
            "socket family mismatch must fail"
        );
    }

    #[test]
    fn socket_creation_requires_one_new_returned_pointer() {
        assert!(
            validate_socket_creation(&[11, 22], &[11, 22, 33], 33).is_ok(),
            "one returned socket addition must pass"
        );
        // A substituted pre-existing handle must fail even when the collection did grow.
        assert!(
            validate_socket_creation(&[11, 22], &[11, 22, 33], 11).is_err(),
            "a pre-existing returned socket must fail"
        );
        // A foreign handle must fail even when a different socket was appended.
        assert!(
            validate_socket_creation(&[11, 22], &[11, 22, 33], 44).is_err(),
            "a foreign returned socket must fail"
        );
        // Collateral removal and an extra addition are both rejected by the exact delta check.
        assert!(
            validate_socket_creation(&[11, 22], &[11, 33], 33).is_err(),
            "collateral socket removal must fail"
        );
        assert!(
            validate_socket_creation(&[11, 22], &[11, 22, 33, 44], 33).is_err(),
            "an extra socket addition must fail"
        );
    }

    #[test]
    fn attribute_readback_rejects_forward_and_inverse_mismatches() {
        assert!(
            validate_attribute_domain_readback(
                NodeTreeInterfaceSocket_attribute_domain::Face,
                NodeTreeInterfaceSocket_attribute_domain::Face,
            )
            .is_ok(),
            "matching attribute domains must pass"
        );
        assert!(
            validate_attribute_domain_readback(
                NodeTreeInterfaceSocket_attribute_domain::Face,
                NodeTreeInterfaceSocket_attribute_domain::Point,
            )
            .is_err(),
            "attribute domain mismatch must fail"
        );
        assert!(
            validate_default_attribute_name_readback("density", "density").is_ok(),
            "matching default attribute names must pass"
        );
        assert!(
            validate_default_attribute_name_readback("density", "other").is_err(),
            "default attribute name mismatch must fail"
        );
    }

    #[test]
    fn attribute_readback_mismatch_preserves_partial_and_cleanup_diagnostics() {
        let expected = NodeTreeInterfaceSocket_attribute_domain::Face;
        let actual = NodeTreeInterfaceSocket_attribute_domain::Point;
        let result = transaction::run("attribute readback mismatch", |runner| {
            configure_attribute_plan(
                runner,
                || validate_attribute_domain_readback(expected, actual),
                || validate_attribute_domain_readback(expected, actual),
                || Ok(()),
                || Ok(()),
            )
        });

        match result {
            Err(BlError::PrimaryAndCleanup { primary, cleanup }) => {
                assert!(
                    matches!(primary.as_ref(), BlError::PartialMutation { .. }),
                    "expected partial-mutation primary error, got {primary:?}"
                );
                assert!(
                    matches!(cleanup.as_ref(), BlError::ValueError(_)),
                    "expected value-error cleanup, got {cleanup:?}"
                );
            }
            other => panic!("expected partial mutation with cleanup diagnostics, got {other:?}"),
        }
    }

    #[derive(Debug, Default, PartialEq, Eq)]
    struct FakeSocketPlan {
        sockets: Vec<&'static str>,
        step: usize,
        fail_at: usize,
    }

    fn fake_socket_step(
        state: &mut FakeSocketPlan,
        socket: &'static str,
        mutate: bool,
    ) -> Result<()> {
        let step = state.step;
        state.step += 1;
        if mutate {
            state.sockets.push(socket);
        }
        if step == state.fail_at {
            Err(BlError::ValueError(format!(
                "fake interface step {step} failed"
            )))
        } else {
            Ok(())
        }
    }

    #[test]
    fn geometry_interface_failure_at_each_step_rolls_back_known_sockets() {
        // Two socket creations each have creation, postcondition, and typed-readback steps. The
        // inverse is registered immediately after each successful creation. Failures during a
        // creation itself are structural PartialMutation because Blender may have no returned RNA
        // handle; every later failure removes all handles that are known exactly.
        for fail_at in 0..6 {
            let state = Rc::new(RefCell::new(FakeSocketPlan {
                fail_at,
                ..FakeSocketPlan::default()
            }));
            let result = transaction::run("fake geometry interface", |runner| {
                let create_state = Rc::clone(&state);
                runner.irreversible_step(|| {
                    let mut state = create_state.borrow_mut();
                    fake_socket_step(&mut state, "input", true).map(|()| "input")
                })?;
                let rollback_state = Rc::clone(&state);
                runner.register_rollback(move || {
                    rollback_state
                        .borrow_mut()
                        .sockets
                        .retain(|name| *name != "input");
                    Ok(())
                });
                let verify_state = Rc::clone(&state);
                runner.non_restorable_step(|| {
                    fake_socket_step(&mut verify_state.borrow_mut(), "input", false)
                })?;
                let extract_state = Rc::clone(&state);
                runner.non_restorable_step(|| {
                    fake_socket_step(&mut extract_state.borrow_mut(), "input", false)
                })?;

                let create_state = Rc::clone(&state);
                runner.irreversible_step(|| {
                    let mut state = create_state.borrow_mut();
                    fake_socket_step(&mut state, "output", true).map(|()| "output")
                })?;
                let rollback_state = Rc::clone(&state);
                runner.register_rollback(move || {
                    rollback_state
                        .borrow_mut()
                        .sockets
                        .retain(|name| *name != "output");
                    Ok(())
                });
                let verify_state = Rc::clone(&state);
                runner.non_restorable_step(|| {
                    fake_socket_step(&mut verify_state.borrow_mut(), "output", false)
                })?;
                let extract_state = Rc::clone(&state);
                runner.non_restorable_step(|| {
                    fake_socket_step(&mut extract_state.borrow_mut(), "output", false)
                })?;
                Ok(())
            });

            assert!(result.is_err(), "failure at interface step {fail_at}");
            if fail_at > 0 && fail_at != 3 {
                assert!(
                    state.borrow().sockets.is_empty(),
                    "known sockets leaked at interface step {fail_at}"
                );
            }
        }
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "the embedded Python fake interface and its checks read clearest as one scenario"
    )]
    fn production_socket_creation_rolls_back_when_returned_pointer_read_fails() {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| {
            let source = CString::new(
                r"
class FakeSocket:
    item_type = 'SOCKET'
    in_out = 'INPUT'
    bl_socket_idname = 'NodeSocketFloat'
    def __init__(self, pointer):
        self.pointer = pointer
    def as_pointer(self):
        return self.pointer

class ReturnedSocket:
    def __init__(self, socket, fail_pointer):
        self.socket = socket
        self.fail_pointer = fail_pointer
    def as_pointer(self):
        if self.fail_pointer:
            raise RuntimeError('returned pointer read failed')
        return self.socket.as_pointer()
    def __getattr__(self, name):
        return getattr(self.socket, name)

class FakeInterface:
    def __init__(self, fail_on_call, fail_remove):
        self.items_tree = [FakeSocket(10)]
        self.fail_on_call = fail_on_call
        self.fail_remove = fail_remove
        self.calls = 0
    def new_socket(self, name, *, in_out, socket_type):
        self.calls += 1
        socket = FakeSocket(10 + self.calls)
        self.items_tree.append(socket)
        return ReturnedSocket(socket, self.calls == self.fail_on_call)
    def remove(self, item, do_unlink):
        if self.fail_remove:
            raise RuntimeError('socket removal failed')
        self.items_tree.remove(item)

fake_interface = FakeInterface(fail_on_call, fail_remove)
",
            )
            .expect("fake interface source has no interior NUL");

            for (fail_on_call, fail_second_socket, fail_remove) in
                [(1, false, false), (2, true, false), (1, false, true)]
            {
                let globals = PyDict::new(py);
                globals
                    .set_item("fail_on_call", fail_on_call)
                    .expect("set fake failure call");
                globals
                    .set_item("fail_remove", fail_remove)
                    .expect("set fake remove behavior");
                py.run(source.as_c_str(), Some(&globals), None)
                    .expect("create fake interface");
                let fake = PyDictMethods::get_item(&globals, "fake_interface")
                    .expect("read fake interface")
                    .expect("fake interface exists");
                let interface = NodeTreeInterface::__from_obj(fake.unbind());
                let before = interface_socket_pointers(interface.bind(py).as_any())
                    .expect("read initial fake membership");
                let first_pointer_witness = Cell::new(None);
                let second_pointer_witness = Cell::new(None);
                let result = transaction::run("fake interface socket creation", |runner| {
                    let first = create_socket(
                        runner,
                        || Ok(()),
                        &interface,
                        py,
                        SocketSpec {
                            name: "Input",
                            in_out: "INPUT",
                            socket_type: "NodeSocketFloat",
                        },
                        &before,
                        &first_pointer_witness,
                    )?;
                    if fail_second_socket {
                        let first_pointer = python_helpers::rna_pointer(first.as_any())?;
                        let before_second = interface_socket_pointers(interface.bind(py).as_any())?;
                        assert!(
                            before_second.contains(&first_pointer),
                            "first socket pointer {first_pointer} must remain before second creation"
                        );
                        create_socket(
                            runner,
                            || Ok(()),
                            &interface,
                            py,
                            SocketSpec {
                                name: "Output",
                                in_out: "OUTPUT",
                                socket_type: "NodeSocketFloat",
                            },
                            &before_second,
                            &second_pointer_witness,
                        )?;
                    }
                    Ok(())
                });
                assert!(result.is_err(), "pointer readback failure must fail");
                let after = interface_socket_pointers(interface.bind(py).as_any())
                    .expect("read final fake membership");
                if fail_remove {
                    assert!(
                        matches!(
                            &result,
                            Err(BlError::PrimaryAndCleanup { primary, cleanup })
                                if matches!(primary.as_ref(), BlError::PartialMutation { .. })
                                    && matches!(cleanup.as_ref(), BlError::PyError(_))
                        ),
                        "uncertain cleanup must preserve primary and cleanup errors: {result:?}"
                    );
                    assert!(
                        after.contains(&before[0]),
                        "failed cleanup must leave the pre-existing socket untouched"
                    );
                } else {
                    assert_eq!(
                        after, before,
                        "failed socket creation must preserve pre-existing identities"
                    );
                }
            }
        });
    }

    fn production_fake_interface(
        py: Python<'_>,
        fail_on_call: usize,
        behavior: &str,
        fail_remove: bool,
    ) -> NodeTreeInterface {
        let source = CString::new(
            r"
class FakeSocket:
    item_type = 'SOCKET'
    in_out = 'INPUT'
    bl_socket_idname = 'NodeSocketFloat'
    def __init__(self, pointer):
        self.pointer = pointer
    def as_pointer(self):
        return self.pointer

class ReturnedSocket:
    def __init__(self, socket, fail_pointer=False):
        self.socket = socket
        self.fail_pointer = fail_pointer
    def as_pointer(self):
        if self.fail_pointer:
            raise RuntimeError('returned pointer read failed')
        return self.socket.as_pointer()
    def __getattr__(self, name):
        return getattr(self.socket, name)

class FakeInterface:
    def __init__(self, fail_on_call, behavior, fail_remove):
        self.items_tree = [FakeSocket(10)]
        self.fail_on_call = fail_on_call
        self.behavior = behavior
        self.fail_remove = fail_remove
        self.calls = 0
        self.remove_attempts = []
    def new_socket(self, name, *, in_out, socket_type):
        self.calls += 1
        mode = self.behavior if self.calls == self.fail_on_call else 'normal'
        if mode == 'none_no_mutation':
            return None
        socket = FakeSocket(10 + self.calls)
        self.items_tree.append(socket)
        if mode == 'mutate_then_raise':
            raise RuntimeError('creation failed after mutation')
        if mode == 'multi_add':
            self.items_tree.append(FakeSocket(100 + self.calls))
        if mode == 'foreign_return':
            return ReturnedSocket(self.items_tree[0])
        if mode == 'none_after_mutation':
            return None
        return ReturnedSocket(socket, mode == 'pointer_error')
    def remove(self, item, do_unlink):
        self.remove_attempts.append(item.as_pointer())
        if self.fail_remove:
            raise RuntimeError('socket removal failed')
        self.items_tree.remove(item)

fake_interface = FakeInterface(fail_on_call, behavior, fail_remove)
",
        )
        .expect("fake interface source has no interior NUL");
        let globals = PyDict::new(py);
        globals
            .set_item("fail_on_call", fail_on_call)
            .expect("set fake failure call");
        globals
            .set_item("behavior", behavior)
            .expect("set fake behavior");
        globals
            .set_item("fail_remove", fail_remove)
            .expect("set fake remove behavior");
        py.run(source.as_c_str(), Some(&globals), None)
            .expect("create fake interface");
        let fake = PyDictMethods::get_item(&globals, "fake_interface")
            .expect("read fake interface")
            .expect("fake interface exists");
        NodeTreeInterface::__from_obj(fake.unbind())
    }

    #[test]
    fn production_creation_errors_use_only_unambiguous_socket_deltas() {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| {
            for (behavior, expected_pointers, expect_cleanup_error) in [
                ("mutate_then_raise", vec![10], false),
                ("none_after_mutation", vec![10], false),
                ("none_no_mutation", vec![10], false),
            ] {
                let interface = production_fake_interface(py, 1, behavior, false);
                let before = interface_socket_pointers(interface.bind(py).as_any())
                    .expect("read initial fake membership");
                let pointer_witness = Cell::new(None);
                let result = transaction::run("fake uncertain socket creation", |runner| {
                    create_socket(
                        runner,
                        || Ok(()),
                        &interface,
                        py,
                        SocketSpec {
                            name: "Input",
                            in_out: "INPUT",
                            socket_type: "NodeSocketFloat",
                        },
                        &before,
                        &pointer_witness,
                    )?;
                    Ok(())
                });
                assert!(result.is_err(), "{behavior} must fail");
                assert_eq!(
                    interface_socket_pointers(interface.bind(py).as_any())
                        .expect("read final fake membership"),
                    expected_pointers,
                    "{behavior} must clean its unique addition or accept exact no-mutation state"
                );
                assert_eq!(
                    matches!(&result, Err(BlError::PrimaryAndCleanup { .. })),
                    expect_cleanup_error,
                    "{behavior} cleanup diagnostics"
                );
            }
        });
    }

    #[test]
    fn production_rollback_refuses_ambiguous_or_foreign_socket_identity() {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| {
            for (behavior, expected) in [
                ("multi_add", vec![10, 101]),
                ("foreign_return", vec![10, 11]),
            ] {
                let interface = production_fake_interface(py, 1, behavior, false);
                let before = interface_socket_pointers(interface.bind(py).as_any())
                    .expect("read initial fake membership");
                let pointer_witness = Cell::new(None);
                let result = transaction::run("fake ambiguous socket creation", |runner| {
                    create_socket(
                        runner,
                        || Ok(()),
                        &interface,
                        py,
                        SocketSpec {
                            name: "Input",
                            in_out: "INPUT",
                            socket_type: "NodeSocketFloat",
                        },
                        &before,
                        &pointer_witness,
                    )?;
                    Ok(())
                });
                assert!(
                    matches!(&result, Err(BlError::PrimaryAndCleanup { .. })),
                    "{behavior} must report both primary and cleanup errors: {result:?}"
                );
                assert_eq!(
                    interface_socket_pointers(interface.bind(py).as_any())
                        .expect("read final fake membership"),
                    expected,
                    "{behavior} must not remove collateral or pre-existing sockets"
                );
            }
        });
    }

    #[test]
    fn geometry_rollback_does_not_retry_a_failed_second_socket_removal() {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| {
            let interface = production_fake_interface(py, 2, "pointer_error", true);
            let before = interface_socket_pointers(interface.bind(py).as_any())
                .expect("read initial fake membership");
            let input_pointer_witness = Cell::new(None);
            let output_pointer_witness = Cell::new(None);
            let result = transaction::run("fake geometry socket creation", |runner| {
                let input = create_socket(
                    runner,
                    || Ok(()),
                    &interface,
                    py,
                    SocketSpec {
                        name: "Input",
                        in_out: "INPUT",
                        socket_type: "NodeSocketFloat",
                    },
                    &before,
                    &input_pointer_witness,
                )?;
                let input_pointer = python_helpers::rna_pointer(input.as_any())?;
                let before_output = interface_socket_pointers(interface.bind(py).as_any())?;
                assert!(
                    before_output.contains(&input_pointer),
                    "input socket pointer {input_pointer} must remain before output creation"
                );
                create_socket(
                    runner,
                    || Ok(()),
                    &interface,
                    py,
                    SocketSpec {
                        name: "Output",
                        in_out: "OUTPUT",
                        socket_type: "NodeSocketFloat",
                    },
                    &before_output,
                    &output_pointer_witness,
                )?;
                Ok(())
            });
            assert!(
                matches!(&result, Err(BlError::PrimaryAndCleanup { .. })),
                "second-socket failure and cleanup must both be retained: {result:?}"
            );
            let fake = interface.__pyo3_obj().bind(py);
            let attempts = fake
                .getattr(intern!(py, "remove_attempts"))
                .expect("read removal attempts");
            let attempted: Vec<usize> = attempts.extract().expect("extract removal attempts");
            assert!(
                attempted
                    .iter()
                    .all(|pointer| *pointer == 11 || *pointer == 12),
                "only this transaction's two sockets may be targeted: {attempted:?}"
            );
            assert_eq!(
                attempted.iter().filter(|pointer| **pointer == 12).count(),
                1,
                "the failed output removal must not be retried by input rollback"
            );
            assert_eq!(
                attempted.iter().filter(|pointer| **pointer == 11).count(),
                1,
                "input rollback gets one attempt of its own identity"
            );
            assert_eq!(
                interface_socket_pointers(interface.bind(py).as_any())
                    .expect("read final fake membership"),
                [10, 11, 12],
                "failed removes retain both created sockets and preserve the original"
            );
        });
    }
}
