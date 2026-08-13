//! Group-interface ergonomics: declaring the sockets a node group exposes to its users
//! (group-instance nodes and the geometry-nodes modifier).
//!
//! [`NodeTreeInterfaceSocketExt::set_attribute`] configures an input for attribute use (domain +
//! default attribute name); the other socket hints — `set_force_non_field` ("single value"),
//! `set_hide_value` (UI), `set_default_input` (unlinked field source) — are generated setters on
//! the prelude'd `NodeTreeInterfaceSocketMethods`.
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
use crate::utils::transaction::{self, RollbackRunner};
use crate::{error::BlError, result::Result, runtime::SessionAccess};

/// Calls bpy's `interface.new_socket` via kwargs — the generated binding requires the optional
/// `parent` panel positionally and cannot express "no parent".
fn new_socket(
    interface: &NodeTreeInterface,
    py: Python,
    name: &str,
    in_out: &str,
    socket_type: &str,
) -> Result<NodeTreeInterfaceSocket> {
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "in_out"), in_out)?;
    kwargs.set_item(intern!(py, "socket_type"), socket_type)?;
    Ok(interface
        .bind(py)
        .call_method(intern!(py, "new_socket"), (name,), Some(&kwargs))?
        .extract()?)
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
        let py = access.raw_python();
        new_socket(self, py, name, "INPUT", bl_idname::<S>())
    }

    fn add_output<S: PyTypeMarker>(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
    ) -> Result<NodeTreeInterfaceSocket> {
        let py = access.raw_python();
        new_socket(self, py, name, "OUTPUT", bl_idname::<S>())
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
        transaction::run("add geometry node interface I/O", |runner| {
            let input = runner.non_restorable_step(|| {
                new_socket(self, py, "Geometry", "INPUT", "NodeSocketGeometry")
            })?;
            let rollback_input = input.clone_ref(py);
            runner.register_rollback(move || {
                self.remove(py, rollback_input.as_ref(), false)?;
                Ok(())
            });

            let output = runner.non_restorable_step(|| {
                new_socket(self, py, "Geometry", "OUTPUT", "NodeSocketGeometry")
            })?;
            let rollback_output = output.clone_ref(py);
            runner.register_rollback(move || {
                self.remove(py, rollback_output.as_ref(), false)?;
                Ok(())
            });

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
                || self.set_attribute_domain(py, domain).map_err(Into::into),
                move || {
                    self.set_attribute_domain(py, &previous_domain)?;
                    Ok(())
                },
                || {
                    self.set_default_attribute_name(py, default_name)
                        .map_err(Into::into)
                },
                move || {
                    self.set_default_attribute_name(py, &previous_default_name)?;
                    Ok(())
                },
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
}
