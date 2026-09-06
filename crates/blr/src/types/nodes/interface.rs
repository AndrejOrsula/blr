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
    NodeTreeInterface, NodeTreeInterfaceMethods, NodeTreeInterfaceSocket,
    NodeTreeInterfaceSocketMethods,
};
use blr_sys::PyObjectBase;
use blr_sys::PyTypeMarker;

// Re-exported (publicly) so callers can name the interface-socket config enums without reaching
// into `blr_sys`, matching the crate's other config-enum re-exports (`Modifier_type`, etc.).
pub use blr_sys::bpy::types::{
    NodeTreeInterfaceSocket_attribute_domain, NodeTreeInterfaceSocket_default_input,
};
use pyo3::types::PyDict;
use pyo3::{intern, prelude::*};

use crate::types::nodes::bl_idname;
use crate::utils::pyx::rna_pointer;
use crate::utils::transaction::{self, RollbackRunner};
use crate::{error::BlError, result::Result, runtime::SessionAccess};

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
    let result = interface
        .bind(py)
        .call_method(intern!(py, "new_socket"), (name,), Some(&kwargs));
    crate::types::objects::mesh_geometry::invalidate_all_evaluated_mesh_slots();
    Ok(result?)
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
    let item_type: blr_sys::bpy::types::NodeTreeInterfaceItem_item_type =
        socket.getattr(intern!(py, "item_type"))?.extract()?;
    if item_type != blr_sys::bpy::types::NodeTreeInterfaceItem_item_type::Socket {
        return Err(BlError::ValueError(
            "interface.new_socket returned a non-socket item".to_string(),
        ));
    }
    let actual_in_out: blr_sys::bpy::types::NodeTreeInterfaceSocket_in_out =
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
        let item_type: blr_sys::bpy::types::NodeTreeInterfaceItem_item_type =
            item.getattr(intern!(py, "item_type"))?.extract()?;
        if item_type == blr_sys::bpy::types::NodeTreeInterfaceItem_item_type::Socket {
            pointers.push(rna_pointer(item.as_any())?);
        }
    }
    Ok(pointers)
}

fn socket_membership_delta(before: &[usize], after: &[usize]) -> (Vec<usize>, Vec<usize>) {
    let added = after
        .iter()
        .copied()
        .filter(|pointer| !before.contains(pointer))
        .collect();
    let removed = before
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
        let item_type: blr_sys::bpy::types::NodeTreeInterfaceItem_item_type =
            item.getattr(intern!(py, "item_type"))?.extract()?;
        if item_type == blr_sys::bpy::types::NodeTreeInterfaceItem_item_type::Socket
            && rna_pointer(item.as_any())? == expected_pointer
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
            let result = interface.call_method1(intern!(py, "remove"), (item, false));
            crate::types::objects::mesh_geometry::invalidate_all_evaluated_mesh_slots();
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

fn register_socket_rollback<'a>(
    runner: &mut RollbackRunner<'a>,
    interface: &NodeTreeInterface,
    py: Python<'a>,
    expected_before: Vec<usize>,
    added_pointers: Vec<usize>,
) {
    let rollback_interface = interface.__pyo3_obj().clone_ref(py);
    runner.register_rollback(move || {
        remove_added_sockets(
            rollback_interface.bind(py),
            &expected_before,
            &added_pointers,
        )
    });
}

fn create_socket<'a>(
    runner: &mut RollbackRunner<'a>,
    interface: &NodeTreeInterface,
    py: Python<'a>,
    name: &str,
    in_out: &str,
    socket_type: &str,
    before: &[usize],
) -> Result<Bound<'a, PyAny>> {
    let socket =
        runner.irreversible_step(|| new_socket(interface, py, name, in_out, socket_type))?;
    if socket.is_none() {
        return Err(BlError::ValueError(
            "interface.new_socket returned no socket".to_string(),
        ));
    }

    let returned_pointer = runner.non_restorable_step(|| rna_pointer(socket.as_any()))?;
    let after = runner.non_restorable_step(|| interface_socket_pointers(interface.bind(py)))?;
    let (added_pointers, _) = socket_membership_delta(before, &after);

    // Register cleanup from the observed post-create delta before validating it. If Blender
    // substituted a pre-existing or foreign returned handle, only genuinely new pointers can be
    // removed; the substituted handle is never treated as ours.
    if !added_pointers.is_empty() {
        register_socket_rollback(runner, interface, py, before.to_vec(), added_pointers);
    }
    runner.non_restorable_step(|| validate_socket_creation(before, &after, returned_pointer))?;
    Ok(socket)
}

fn add_socket<S: PyTypeMarker>(
    interface: &NodeTreeInterface,
    access: SessionAccess<'_, '_>,
    name: &str,
    in_out: &str,
) -> Result<NodeTreeInterfaceSocket> {
    let py = access.raw_python();
    let socket_type = bl_idname::<S>();
    let before = interface_socket_pointers(interface.bind(py))?;
    transaction::run("add node interface socket", |runner| {
        let socket = create_socket(runner, interface, py, name, in_out, socket_type, &before)?;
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
    fn add_input<S: PyTypeMarker>(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
    ) -> Result<NodeTreeInterfaceSocket>;
    /// Declares a new OUTPUT socket of socket type `S` named `name`.
    fn add_output<S: PyTypeMarker>(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
    ) -> Result<NodeTreeInterfaceSocket>;
    /// Declares the Geometry INPUT + OUTPUT pair (both named "Geometry"), in that order, and
    /// returns `(input, output)`. Errors if the interface already has items: the NODES modifier
    /// feeds object geometry into the FIRST Geometry input socket, so geometry must come first.
    fn add_geometry_io(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<(NodeTreeInterfaceSocket, NodeTreeInterfaceSocket)>;
}

impl NodeTreeInterfaceExt for NodeTreeInterface {
    fn add_input<S: PyTypeMarker>(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
    ) -> Result<NodeTreeInterfaceSocket> {
        add_socket::<S>(self, access, name, "INPUT")
    }

    fn add_output<S: PyTypeMarker>(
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
        let py = access.raw_python();
        if !self.items_tree(py)?.iter(py)?.is_empty() {
            return Err(BlError::ValueError(
                "add_geometry_io requires an empty interface: the NODES modifier feeds object \
                 geometry into the FIRST Geometry input socket"
                    .to_string(),
            ));
        }
        let before = interface_socket_pointers(self.bind(py))?;
        transaction::run("add geometry node interface I/O", |runner| {
            let input = create_socket(
                runner,
                self,
                py,
                "Geometry",
                "INPUT",
                "NodeSocketGeometry",
                &before,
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
                self,
                py,
                "Geometry",
                "OUTPUT",
                "NodeSocketGeometry",
                &before_output,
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
    py: Python<'_>,
    expected: NodeTreeInterfaceSocket_attribute_domain,
) -> Result<()> {
    let result = socket.set_attribute_domain(py, &expected);
    crate::types::objects::mesh_geometry::invalidate_all_evaluated_mesh_slots();
    result?;
    let actual = socket.attribute_domain(py)?;
    validate_attribute_domain_readback(expected, actual)
}

fn set_default_attribute_name_checked(
    socket: &NodeTreeInterfaceSocket,
    py: Python<'_>,
    expected: &str,
) -> Result<()> {
    let result = socket.set_default_attribute_name(py, expected);
    crate::types::objects::mesh_geometry::invalidate_all_evaluated_mesh_slots();
    result?;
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
        let py = access.raw_python();
        let previous_domain = self.attribute_domain(py)?;
        let previous_default_name = self.default_attribute_name(py)?;

        transaction::run("configure node interface attribute", |runner| {
            configure_attribute_plan(
                runner,
                || set_attribute_domain_checked(self, py, *domain),
                move || set_attribute_domain_checked(self, py, previous_domain),
                || set_default_attribute_name_checked(self, py, default_name),
                move || set_default_attribute_name_checked(self, py, &previous_default_name),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };

    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct AttributeState {
        domain: &'static str,
        default_name: &'static str,
    }

    fn mutate(
        state: &Rc<RefCell<AttributeState>>,
        attempt: &Rc<Cell<usize>>,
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
                            state.domain = "FACE"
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

            assert!(result.is_err());
            assert_eq!(*state.borrow(), before, "failure {fail_at} leaked state");
        }
    }

    #[test]
    fn socket_postcondition_accepts_only_requested_direction_and_family() {
        assert!(validate_socket_postcondition(
            "INPUT",
            "NodeSocketFloat",
            "INPUT",
            "NodeSocketFloat",
        )
        .is_ok());
        assert!(validate_socket_postcondition(
            "OUTPUT",
            "NodeSocketFloat",
            "INPUT",
            "NodeSocketFloat",
        )
        .is_err());
        assert!(validate_socket_postcondition(
            "INPUT",
            "NodeSocketInt",
            "INPUT",
            "NodeSocketFloat",
        )
        .is_err());
    }

    #[test]
    fn socket_creation_requires_one_new_returned_pointer() {
        assert!(validate_socket_creation(&[11, 22], &[11, 22, 33], 33).is_ok());
        // A substituted pre-existing handle must fail even when the collection did grow.
        assert!(validate_socket_creation(&[11, 22], &[11, 22, 33], 11).is_err());
        // A foreign handle must fail even when a different socket was appended.
        assert!(validate_socket_creation(&[11, 22], &[11, 22, 33], 44).is_err());
        // Collateral removal and an extra addition are both rejected by the exact delta check.
        assert!(validate_socket_creation(&[11, 22], &[11, 33], 33).is_err());
        assert!(validate_socket_creation(&[11, 22], &[11, 22, 33, 44], 33).is_err());
    }

    #[test]
    fn attribute_readback_rejects_forward_and_inverse_mismatches() {
        assert!(validate_attribute_domain_readback(
            NodeTreeInterfaceSocket_attribute_domain::Face,
            NodeTreeInterfaceSocket_attribute_domain::Face,
        )
        .is_ok());
        assert!(validate_attribute_domain_readback(
            NodeTreeInterfaceSocket_attribute_domain::Face,
            NodeTreeInterfaceSocket_attribute_domain::Point,
        )
        .is_err());
        assert!(validate_default_attribute_name_readback("density", "density").is_ok());
        assert!(validate_default_attribute_name_readback("density", "other").is_err());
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
                assert!(matches!(*primary, BlError::PartialMutation { .. }));
                assert!(matches!(*cleanup, BlError::ValueError(_)));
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
            let state = std::rc::Rc::new(std::cell::RefCell::new(FakeSocketPlan {
                fail_at,
                ..FakeSocketPlan::default()
            }));
            let result = transaction::run("fake geometry interface", |runner| {
                let create_state = std::rc::Rc::clone(&state);
                runner.irreversible_step(|| {
                    let mut state = create_state.borrow_mut();
                    fake_socket_step(&mut state, "input", true).map(|_| "input")
                })?;
                let rollback_state = std::rc::Rc::clone(&state);
                runner.register_rollback(move || {
                    rollback_state
                        .borrow_mut()
                        .sockets
                        .retain(|name| *name != "input");
                    Ok(())
                });
                let verify_state = std::rc::Rc::clone(&state);
                runner.non_restorable_step(|| {
                    fake_socket_step(&mut verify_state.borrow_mut(), "input", false)
                })?;
                let extract_state = std::rc::Rc::clone(&state);
                runner.non_restorable_step(|| {
                    fake_socket_step(&mut extract_state.borrow_mut(), "input", false)
                })?;

                let create_state = std::rc::Rc::clone(&state);
                runner.irreversible_step(|| {
                    let mut state = create_state.borrow_mut();
                    fake_socket_step(&mut state, "output", true).map(|_| "output")
                })?;
                let rollback_state = std::rc::Rc::clone(&state);
                runner.register_rollback(move || {
                    rollback_state
                        .borrow_mut()
                        .sockets
                        .retain(|name| *name != "output");
                    Ok(())
                });
                let verify_state = std::rc::Rc::clone(&state);
                runner.non_restorable_step(|| {
                    fake_socket_step(&mut verify_state.borrow_mut(), "output", false)
                })?;
                let extract_state = std::rc::Rc::clone(&state);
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
}
