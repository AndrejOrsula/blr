//! Nested node groups: instancing a reusable node group inside another tree.
//!
//! [`NodeGroupInstance`] ties each group-instance node type to the node-tree family it accepts,
//! so [`NodeTreeExt::add_group`](crate::types::nodes::NodeTreeExt::add_group) can assign a
//! sub-group with the family checked at compile time (a `ShaderNodeTree` cannot be assigned to a
//! [`GeometryNodeGroup`]). After assignment the instance node exposes the sub-group's interface
//! sockets, drivable through [`NodeExt`](crate::types::nodes::NodeExt) and
//! [`NodeTreeExt::link`](crate::types::nodes::NodeTreeExt::link). Direct assignment validates the
//! owning tree and requested family before dispatch, then proves the requested RNA identity. A
//! setter error or failed readback is classified as [`BlError::PartialMutation`] when the exact
//! prior assignment cannot be proved unchanged; guarded restoration preserves the prior raw RNA
//! value when it is still safe to do so.
use blr_sys::bpy::types::{
    CompositorNodeGroup, CompositorNodeGroupMethods, CompositorNodeTree, GeometryNodeGroup,
    GeometryNodeGroupMethods, GeometryNodeTree, NodeTree, ShaderNodeGroup, ShaderNodeGroupMethods,
    ShaderNodeTree,
};
use blr_sys::{PyObjectBase, PyTypeMarker};
use pyo3::intern;
use pyo3::prelude::{Bound, Py, PyAny, Python};
use pyo3::types::{PyAnyMethods, PyIterator};
use std::collections::HashSet;
use std::fmt::{self, Debug, Formatter};

use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::types::nodes;
use crate::types::objects::mesh_geometry;
use crate::utils::{python_helpers, transaction};

const GROUP_ASSIGNMENT_OPERATION: &str = "assign node tree";

#[derive(PartialEq, Eq)]
struct TreeIdentity {
    pointer: u64,
    session_uid: i64,
    rna_identifier: String,
}

// Rollback errors expose this private value's tuple-shaped Debug output; preserve that text.
impl Debug for TreeIdentity {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("")
            .field(&self.pointer)
            .field(&self.session_uid)
            .field(&self.rna_identifier)
            .finish()
    }
}

fn rna_identifier(value: &Bound<'_, PyAny>) -> Result<String> {
    let py = value.py();
    Ok(value
        .getattr(intern!(py, "bl_rna"))?
        .getattr(intern!(py, "identifier"))?
        .extract()?)
}

fn tree_identity(tree: &Bound<'_, PyAny>) -> Result<TreeIdentity> {
    let py = tree.py();
    Ok(TreeIdentity {
        pointer: tree.call_method0(intern!(py, "as_pointer"))?.extract()?,
        session_uid: tree.getattr(intern!(py, "session_uid"))?.extract()?,
        rna_identifier: tree
            .getattr(intern!(py, "bl_rna"))?
            .getattr(intern!(py, "identifier"))?
            .extract()?,
    })
}

fn group_assignment_identity(group: &Bound<'_, PyAny>) -> Result<Option<TreeIdentity>> {
    let py = group.py();
    let assigned = group.getattr(intern!(py, "node_tree"))?;
    if assigned.is_none() {
        Ok(None)
    } else {
        Ok(Some(tree_identity(&assigned)?))
    }
}

fn snapshot_group_assignment(
    group: &Bound<'_, PyAny>,
) -> Result<(Option<Py<PyAny>>, Option<TreeIdentity>)> {
    let py = group.py();
    let assigned = group.getattr(intern!(py, "node_tree"))?;
    if assigned.is_none() {
        Ok((None, None))
    } else {
        let identity = tree_identity(&assigned)?;
        Ok((Some(assigned.unbind()), Some(identity)))
    }
}

fn verify_group_assignment_identity(
    group: &Bound<'_, PyAny>,
    expected: Option<&TreeIdentity>,
) -> Result<bool> {
    let actual = group_assignment_identity(group)?;
    Ok(actual.as_ref() == expected)
}

fn restore_group_assignment(
    integrity: impl Fn() -> Result<()>,
    group: &Bound<'_, PyAny>,
    previous: Option<&Py<PyAny>>,
    previous_identity: Option<&TreeIdentity>,
    requested_identity: &TreeIdentity,
) -> Result<()> {
    let py = group.py();
    let actual = group_assignment_identity(group)?;
    if actual.as_ref() == previous_identity {
        return Ok(());
    }
    if actual.as_ref() != Some(requested_identity) {
        return Err(BlError::ValueError(format!(
            "{GROUP_ASSIGNMENT_OPERATION} rollback refused to overwrite an unexpected assignment (expected requested {requested_identity:?}, got {actual:?})"
        )));
    }

    mesh_geometry::ensure_evaluated_mesh_registry_healthy()?;
    let primary = mesh_geometry::fenced(|| match previous {
        Some(previous) => group.setattr(intern!(py, "node_tree"), previous.bind(py)),
        None => group.setattr(intern!(py, "node_tree"), py.None()),
    });
    python_helpers::finish_with_cleanup(primary, integrity())?;
    if verify_group_assignment_identity(group, previous_identity)? {
        Ok(())
    } else {
        Err(BlError::ValueError(format!(
            "{GROUP_ASSIGNMENT_OPERATION} rollback readback mismatch (expected {previous_identity:?})"
        )))
    }
}

fn validate_group_assignment_preflight(
    group: &Bound<'_, PyAny>,
    sub: &Bound<'_, PyAny>,
    expected_group_identifier: &str,
    expected_tree_identifier: &str,
) -> Result<(Option<Py<PyAny>>, Option<TreeIdentity>, TreeIdentity)> {
    let actual_group_identifier = rna_identifier(group)?;
    if actual_group_identifier != expected_group_identifier {
        return Err(BlError::TypeError(format!(
            "group node has RNA '{actual_group_identifier}', expected '{expected_group_identifier}'"
        )));
    }

    let py = group.py();
    let parent = group.getattr(intern!(py, "id_data"))?;
    if parent.is_none() {
        return Err(BlError::ValueError(
            "group node has no owning node tree".to_owned(),
        ));
    }
    let parent_identity = tree_identity(&parent)?;
    if parent_identity.rna_identifier != expected_tree_identifier {
        return Err(BlError::TypeError(format!(
            "group parent tree has RNA '{}', expected '{expected_tree_identifier}'",
            parent_identity.rna_identifier
        )));
    }

    let requested_identity = tree_identity(sub)?;
    if requested_identity.rna_identifier != expected_tree_identifier {
        return Err(BlError::TypeError(format!(
            "group sub tree has RNA '{}', expected '{expected_tree_identifier}'",
            requested_identity.rna_identifier
        )));
    }
    reject_recursive_assignment(&parent, sub)?;

    let (previous, previous_identity) = snapshot_group_assignment(group)?;
    Ok((previous, previous_identity, requested_identity))
}

fn assign_group_node_tree<F, I>(
    integrity: I,
    group: &Bound<'_, PyAny>,
    sub: &Bound<'_, PyAny>,
    expected_group_identifier: &str,
    expected_tree_identifier: &str,
    set: F,
) -> Result<()>
where
    F: FnOnce() -> Result<()>,
    I: Fn() -> Result<()> + Copy,
{
    let (previous, previous_identity, requested_identity) = validate_group_assignment_preflight(
        group,
        sub,
        expected_group_identifier,
        expected_tree_identifier,
    )?;
    let rollback_previous = previous.as_ref();
    let rollback_previous_identity = previous_identity.as_ref();
    let rollback_requested_identity = &requested_identity;

    transaction::run(GROUP_ASSIGNMENT_OPERATION, |runner| {
        let dispatch = || {
            let primary = mesh_geometry::fenced(set);
            python_helpers::finish_with_cleanup(primary, integrity())
        };
        match dispatch() {
            Ok(()) => {
                runner.register_rollback(move || {
                    restore_group_assignment(
                        integrity,
                        group,
                        rollback_previous,
                        rollback_previous_identity,
                        rollback_requested_identity,
                    )
                });
                match verify_group_assignment_identity(group, Some(&requested_identity)) {
                    Ok(true) => Ok(()),
                    Ok(false) => Err(BlError::PartialMutation {
                        operation: GROUP_ASSIGNMENT_OPERATION,
                        completed_steps: 1,
                        source: Box::new(BlError::ValueError(
                            "assign node tree postcondition readback mismatch".to_owned(),
                        )),
                    }),
                    Err(source) => Err(BlError::PartialMutation {
                        operation: GROUP_ASSIGNMENT_OPERATION,
                        completed_steps: 1,
                        source: Box::new(source),
                    }),
                }
            }
            Err(source) => {
                if integrity().is_err() {
                    return Err(source);
                }
                match verify_group_assignment_identity(group, previous_identity.as_ref()) {
                    Ok(true) => Err(source),
                    Ok(false) => {
                        runner.register_rollback(move || {
                            restore_group_assignment(
                                integrity,
                                group,
                                rollback_previous,
                                rollback_previous_identity,
                                rollback_requested_identity,
                            )
                        });
                        Err(BlError::PartialMutation {
                            operation: GROUP_ASSIGNMENT_OPERATION,
                            completed_steps: 0,
                            source: Box::new(source),
                        })
                    }
                    Err(observation) => {
                        runner.register_rollback(move || {
                            restore_group_assignment(
                                integrity,
                                group,
                                rollback_previous,
                                rollback_previous_identity,
                                rollback_requested_identity,
                            )
                        });
                        Err(BlError::PartialMutation {
                            operation: GROUP_ASSIGNMENT_OPERATION,
                            completed_steps: 0,
                            source: Box::new(BlError::PrimaryAndCleanup {
                                primary: Box::new(source),
                                cleanup: Box::new(observation),
                            }),
                        })
                    }
                }
            }
        }
    })
}

/// Returns whether any group nested below `root` uses the tree identified by `target_identity`.
///
/// Explicit iterator frames replace recursion, so deep acyclic nesting cannot exhaust the Rust
/// stack. Each tree's nodes are still iterated lazily and in order, and a nested tree is entered
/// as soon as its node has been inspected, exactly as a recursive walk would. Trees already
/// visited by identity are not entered again.
fn tree_references(root: &Bound<'_, PyAny>, target_identity: (u64, i64)) -> Result<bool> {
    let py = root.py();
    let mut visited = HashSet::new();
    let mut frames = Vec::new();
    enter_tree(root, &mut visited, &mut frames)?;
    while let Some(nodes) = frames.last_mut() {
        let Some(node) = nodes.next() else {
            frames.pop();
            continue;
        };
        let node = node?;
        if !node.hasattr(intern!(py, "node_tree"))? {
            continue;
        }
        let nested = node.getattr(intern!(py, "node_tree"))?;
        if nested.is_none() {
            continue;
        }
        let nested_identity = tree_identity(&nested)?;
        let (nested_pointer, nested_uid) = (nested_identity.pointer, nested_identity.session_uid);
        if (nested_pointer, nested_uid) == target_identity {
            return Ok(true);
        }
        enter_tree(&nested, &mut visited, &mut frames)?;
    }
    Ok(false)
}

/// Pushes a node iterator for `tree` unless a tree with the same identity was already entered.
fn enter_tree<'py>(
    tree: &Bound<'py, PyAny>,
    visited: &mut HashSet<(u64, i64)>,
    frames: &mut Vec<Bound<'py, PyIterator>>,
) -> Result<()> {
    let identity = tree_identity(tree)?;
    let (pointer, session_uid) = (identity.pointer, identity.session_uid);
    if visited.insert((pointer, session_uid)) {
        frames.push(tree.getattr(intern!(tree.py(), "nodes"))?.try_iter()?);
    }
    Ok(())
}

pub(crate) fn reject_recursive_assignment(
    parent: &Bound<'_, PyAny>,
    sub: &Bound<'_, PyAny>,
) -> Result<()> {
    let parent_identity = tree_identity(parent)?;
    let (parent_pointer, parent_uid) = (parent_identity.pointer, parent_identity.session_uid);
    let sub_identity = tree_identity(sub)?;
    let (sub_pointer, sub_uid) = (sub_identity.pointer, sub_identity.session_uid);
    if (parent_pointer, parent_uid) == (sub_pointer, sub_uid) {
        return Err(BlError::ValueError(
            "cannot assign a node tree to itself".to_string(),
        ));
    }
    if tree_references(sub, (parent_pointer, parent_uid))? {
        return Err(BlError::ValueError(
            "cannot assign a node tree that recursively references the parent tree".to_string(),
        ));
    }
    Ok(())
}

pub(crate) fn verify_group_assignment<G: NodeGroupInstance>(
    group: &G,
    sub: &G::Tree,
    py: Python<'_>,
) -> Result<()> {
    let expected = sub.as_ref().__pyo3_obj().bind(py);
    let expected_identity = tree_identity(expected)?;
    let node_tree = group
        .__pyo3_obj()
        .bind(py)
        .getattr(intern!(py, "node_tree"))?;
    if node_tree.is_none() {
        return Err(BlError::ValueError(
            "group node assignment did not set node_tree".to_string(),
        ));
    }
    let actual_identity = tree_identity(&node_tree)?;
    if actual_identity != expected_identity {
        return Err(BlError::ValueError(format!(
            "group node assignment changed tree identity (expected pointer {} / session_uid {} / {}, got pointer {} / session_uid {} / {})",
            expected_identity.pointer,
            expected_identity.session_uid,
            expected_identity.rna_identifier,
            actual_identity.pointer,
            actual_identity.session_uid,
            actual_identity.rna_identifier
        )));
    }
    Ok(())
}

/// A node that instantiates a reusable node group of a specific tree family.
///
/// Implemented for the three group-instance node types. `Tree` is the node-tree type this group
/// node accepts as its sub-group; `assign_node_tree` performs the family-specific assignment.
pub trait NodeGroupInstance: PyTypeMarker {
    /// The node-tree type this group node accepts as its sub-group.
    type Tree: AsRef<NodeTree> + PyTypeMarker;
    /// Assigns the family-typed sub-group `tree` to this instance (the family-specific generated
    /// `set_node_tree`). Takes `&Self::Tree` so a wrong-family tree is a compile-time type error.
    /// Every dispatched setter invalidates evaluated-mesh reservations; success requires an exact
    /// RNA identity readback.
    ///
    /// # Errors
    ///
    /// The owning tree, target family, recursive references, and prior assignment are validated
    /// before dispatch: [`BlError::TypeError`] if this node, its owning tree, or `tree` has an
    /// unexpected RNA type, and [`BlError::ValueError`] if this node has no owning tree or `tree`
    /// is, or recursively references, the owning tree. Python errors from these reads are
    /// propagated. A setter error that leaves the prior assignment intact is returned unchanged.
    /// If Blender reports an error after changing the assignment, or a readback is unavailable or
    /// mismatched, the result is a structural [`BlError::PartialMutation`] and a guarded exact
    /// restoration is attempted. A restoration failure is retained as
    /// [`BlError::PrimaryAndCleanup`].
    fn assign_node_tree(&self, access: SessionAccess<'_, '_>, tree: &Self::Tree) -> Result<()>;
}

impl NodeGroupInstance for GeometryNodeGroup {
    type Tree = GeometryNodeTree;
    fn assign_node_tree(&self, access: SessionAccess<'_, '_>, tree: &Self::Tree) -> Result<()> {
        let py = access.checked_python()?;
        // `node_tree` is a nullable pointer, so the generated setter takes `Option` (None
        // unassigns); this always assigns, hence `Some` of a cheap refcount clone.
        let tree: &NodeTree = tree.as_ref();
        assign_group_node_tree(
            || access.ensure_live(),
            self.__pyo3_obj().bind(py),
            tree.__pyo3_obj().bind(py),
            nodes::bl_idname::<Self>(),
            nodes::bl_idname::<Self::Tree>(),
            || {
                self.set_node_tree(py, Some(tree.clone_ref(py)))?;
                Ok(())
            },
        )
    }
}

impl NodeGroupInstance for ShaderNodeGroup {
    type Tree = ShaderNodeTree;
    fn assign_node_tree(&self, access: SessionAccess<'_, '_>, tree: &Self::Tree) -> Result<()> {
        let py = access.checked_python()?;
        let tree: &NodeTree = tree.as_ref();
        assign_group_node_tree(
            || access.ensure_live(),
            self.__pyo3_obj().bind(py),
            tree.__pyo3_obj().bind(py),
            nodes::bl_idname::<Self>(),
            nodes::bl_idname::<Self::Tree>(),
            || {
                self.set_node_tree(py, Some(tree.clone_ref(py)))?;
                Ok(())
            },
        )
    }
}

impl NodeGroupInstance for CompositorNodeGroup {
    type Tree = CompositorNodeTree;
    fn assign_node_tree(&self, access: SessionAccess<'_, '_>, tree: &Self::Tree) -> Result<()> {
        let py = access.checked_python()?;
        let tree: &NodeTree = tree.as_ref();
        assign_group_node_tree(
            || access.ensure_live(),
            self.__pyo3_obj().bind(py),
            tree.__pyo3_obj().bind(py),
            nodes::bl_idname::<Self>(),
            nodes::bl_idname::<Self::Tree>(),
            || {
                self.set_node_tree(py, Some(tree.clone_ref(py)))?;
                Ok(())
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::{test_child, test_tracing};
    use pyo3::types::{PyDict, PyDictMethods, PyModule};
    use std::cell::RefCell;
    use std::env;
    use std::ffi::CString;
    use std::rc::Rc;

    #[test]
    fn tree_identity_debug_and_equality_preserve_all_fields() {
        let identity = TreeIdentity {
            pointer: 42,
            session_uid: -7,
            rna_identifier: "ShaderNodeTree\n\"quoted\"".to_owned(),
        };
        assert_eq!(
            format!("{identity:?}"),
            r#"(42, -7, "ShaderNodeTree\n\"quoted\"")"#
        );

        assert_eq!(
            identity,
            TreeIdentity {
                pointer: identity.pointer,
                session_uid: identity.session_uid,
                rna_identifier: identity.rna_identifier.clone(),
            }
        );
        assert_ne!(
            identity,
            TreeIdentity {
                pointer: 43,
                session_uid: -7,
                rna_identifier: "ShaderNodeTree\n\"quoted\"".to_owned(),
            }
        );
        assert_ne!(
            identity,
            TreeIdentity {
                pointer: 42,
                session_uid: -8,
                rna_identifier: "ShaderNodeTree\n\"quoted\"".to_owned(),
            }
        );
        assert_ne!(
            identity,
            TreeIdentity {
                pointer: 42,
                session_uid: -7,
                rna_identifier: "OtherTree".to_owned(),
            }
        );
    }

    #[derive(Debug, Default, PartialEq, Eq)]
    struct FakeGroupState {
        nodes: usize,
        assigned: bool,
        verified: bool,
        step: usize,
        fail_at: usize,
    }

    fn fake_step(
        state: &RefCell<FakeGroupState>,
        action: impl FnOnce(&mut FakeGroupState),
    ) -> Result<()> {
        let mut state = state.borrow_mut();
        let step = state.step;
        state.step += 1;
        if step == state.fail_at {
            Err(BlError::ValueError(format!(
                "fake group step {step} failed"
            )))
        } else {
            action(&mut state);
            Ok(())
        }
    }

    #[test]
    fn group_creation_rollback_covers_creation_assignment_and_readback() {
        for fail_at in 0..3 {
            let state = Rc::new(RefCell::new(FakeGroupState {
                fail_at,
                ..FakeGroupState::default()
            }));
            let plan_state = Rc::clone(&state);
            let result = transaction::run("fake add group", |runner| {
                runner.non_restorable_step(|| fake_step(&plan_state, |state| state.nodes += 1))?;
                let rollback_state = Rc::clone(&state);
                runner.register_rollback(move || {
                    rollback_state.borrow_mut().nodes -= 1;
                    Ok(())
                });

                let assign_state = Rc::clone(&state);
                runner.non_restorable_step(|| {
                    fake_step(&assign_state, |state| state.assigned = true)
                })?;
                let verify_state = Rc::clone(&state);
                runner.non_restorable_step(|| {
                    fake_step(&verify_state, |state| state.verified = true)
                })?;
                Ok(())
            });

            assert!(result.is_err(), "failure at step {fail_at} must fail");
            let state = state.borrow();
            assert_eq!(state.nodes, 0, "failure at step {fail_at} orphaned a node");
        }
    }

    fn contains_partial_mutation(error: &BlError) -> bool {
        match error {
            BlError::PartialMutation { .. } => true,
            BlError::PrimaryAndCleanup { primary, cleanup } => {
                contains_partial_mutation(primary) || contains_partial_mutation(cleanup)
            }
            BlError::BuilderUninitializedFieldError(_)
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
            | BlError::ValueError(_) => false,
        }
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one embedded Python fixture drives every assignment failure case in sequence"
    )]
    fn direct_group_assignment_failure_matrix_is_truthful_and_restores_exact_state() -> Result<()> {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let module = PyModule::from_code(
                py,
                c"from types import SimpleNamespace

class FakeTree:
    def __init__(self, pointer, session_uid):
        self.pointer = pointer
        self.session_uid = session_uid
        self.bl_rna = SimpleNamespace(identifier='GeometryNodeTree')
        self.nodes = []
    def as_pointer(self):
        return self.pointer

class FakeGroup:
    def __init__(self, parent, old, wrong, mode):
        object.__setattr__(self, 'bl_rna', SimpleNamespace(identifier='GeometryNodeGroup'))
        object.__setattr__(self, 'id_data', parent)
        object.__setattr__(self, 'node_tree', old)
        object.__setattr__(self, '_old', old)
        object.__setattr__(self, '_wrong', wrong)
        object.__setattr__(self, '_mode', mode)
        object.__setattr__(self, '_readback_failures', 0)
        object.__setattr__(self, '_writes', 0)
    def __getattribute__(self, name):
        if name == 'node_tree':
            failures = object.__getattribute__(self, '_readback_failures')
            if failures:
                object.__setattr__(self, '_readback_failures', failures - 1)
                raise RuntimeError('injected node_tree readback failure')
        return object.__getattribute__(self, name)
    def __setattr__(self, name, value):
        if name == 'node_tree':
            mode = object.__getattribute__(self, '_mode')
            old = object.__getattribute__(self, '_old')
            if mode == 'before-write':
                raise RuntimeError('injected failure before write')
            if mode == 'committed-on-error':
                object.__setattr__(self, name, value)
                object.__setattr__(self, '_mode', 'normal')
                raise RuntimeError('injected failure after commit')
            if mode == 'no-op-mismatch':
                object.__setattr__(self, '_mode', 'normal')
                return
            if mode == 'wrong-mismatch':
                object.__setattr__(self, name, object.__getattribute__(self, '_wrong'))
                object.__setattr__(self, '_mode', 'normal')
                return
            if mode == 'readback-error':
                object.__setattr__(self, name, value)
                object.__setattr__(self, '_readback_failures', 1)
                object.__setattr__(self, '_mode', 'normal')
                return
            if mode == 'restore-failure':
                writes = object.__getattribute__(self, '_writes')
                object.__setattr__(self, '_writes', writes + 1)
                if writes:
                    raise RuntimeError('injected restore failure')
                object.__setattr__(self, name, value)
                object.__setattr__(self, '_readback_failures', 1)
                return
        object.__setattr__(self, name, value)

def make_case(mode, old_present=True):
    parent = FakeTree(1, 11)
    old = FakeTree(2, 22)
    requested = FakeTree(3, 33)
    wrong = FakeTree(4, 44)
    return FakeGroup(parent, old if old_present else None, wrong, mode), requested, old, wrong
",
                c"group_assignment_failure_matrix.py",
                c"group_assignment_failure_matrix",
            )?;

            for mode in [
                "normal",
                "before-write",
                "committed-on-error",
                "no-op-mismatch",
                "wrong-mismatch",
                "readback-error",
                "restore-failure",
            ] {
                let case = module.getattr(intern!(py, "make_case"))?.call1((mode,))?;
                let group = case.get_item(0)?;
                let requested = case.get_item(1)?;
                let old = case.get_item(2)?;
                let wrong = case.get_item(3)?;
                let forward_group = group.clone();
                let forward_requested = requested.clone();
                let result = assign_group_node_tree(
                    || Ok(()),
                    &group,
                    &requested,
                    "GeometryNodeGroup",
                    "GeometryNodeTree",
                    move || {
                        forward_group
                            .setattr(intern!(py, "node_tree"), &forward_requested)
                            .map_err(Into::into)
                    },
                );
                let actual = group.getattr(intern!(py, "node_tree"))?;
                let actual_pointer: i64 =
                    actual.call_method0(intern!(py, "as_pointer"))?.extract()?;
                let old_pointer: i64 = old.call_method0(intern!(py, "as_pointer"))?.extract()?;
                let wrong_pointer: i64 =
                    wrong.call_method0(intern!(py, "as_pointer"))?.extract()?;

                match mode {
                    "normal" => {
                        result?;
                        let requested_pointer: i64 = requested
                            .call_method0(intern!(py, "as_pointer"))?
                            .extract()?;
                        assert_eq!(actual_pointer, requested_pointer);
                    }
                    "before-write" => {
                        let error = result.expect_err("before-write failure must fail");
                        assert!(
                            matches!(error, BlError::PyError(_)),
                            "before-write failure returns a Python error"
                        );
                        assert_eq!(actual_pointer, old_pointer);
                        assert!(
                            !contains_partial_mutation(&error),
                            "before-write failure leaves assignment unchanged"
                        );
                    }
                    "committed-on-error" | "readback-error" | "no-op-mismatch" => {
                        let error = result.expect_err("post-dispatch fault must fail");
                        assert!(
                            contains_partial_mutation(&error),
                            "post-dispatch failure reports partial mutation"
                        );
                        assert_eq!(actual_pointer, old_pointer);
                    }
                    "wrong-mismatch" => {
                        let error = result.expect_err("mismatched assignment must fail");
                        assert!(
                            matches!(error, BlError::PrimaryAndCleanup { .. }),
                            "wrong assignment and rollback produce paired errors"
                        );
                        assert!(
                            contains_partial_mutation(&error),
                            "wrong assignment reports partial mutation"
                        );
                        assert_eq!(actual_pointer, wrong_pointer);
                    }
                    "restore-failure" => {
                        let error = result.expect_err("restore failure must fail");
                        assert!(
                            matches!(error, BlError::PrimaryAndCleanup { .. }),
                            "restore failure produces a paired error"
                        );
                        assert!(
                            contains_partial_mutation(&error),
                            "restore failure reports partial mutation"
                        );
                        let requested_pointer: i64 = requested
                            .call_method0(intern!(py, "as_pointer"))?
                            .extract()?;
                        assert_eq!(actual_pointer, requested_pointer);
                    }
                    _ => unreachable!(),
                }
            }

            let case = module
                .getattr(intern!(py, "make_case"))?
                .call1(("committed-on-error", false))?;
            let group = case.get_item(0)?;
            let requested = case.get_item(1)?;
            let forward_group = group.clone();
            let forward_requested = requested.clone();
            let error = assign_group_node_tree(
                || Ok(()),
                &group,
                &requested,
                "GeometryNodeGroup",
                "GeometryNodeTree",
                move || {
                    forward_group
                        .setattr(intern!(py, "node_tree"), &forward_requested)
                        .map_err(Into::into)
                },
            )
            .expect_err("committed-on-error from None must fail");
            assert!(
                contains_partial_mutation(&error),
                "assignment from no prior tree reports partial mutation"
            );
            assert!(
                group.getattr(intern!(py, "node_tree"))?.is_none(),
                "failed assignment from no prior tree restores none"
            );
            Ok(())
        })
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "the embedded Python fixture and its ordered traversal-log checks form one sequence"
    )]
    fn tree_reference_walk_is_iterative_lazy_and_ordered() {
        const CHILD: &str = "BLR_NODE_GROUP_REFERENCE_WALK_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::nodes::group::tests::tree_reference_walk_is_iterative_lazy_and_ordered",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let globals = PyDict::new(py);
            let source = CString::new(
                r"log = []
class Rna:
    identifier = 'GeometryNodeTree'
class Nodes:
    def __init__(self, pointer, nodes):
        self.pointer = pointer
        self.nodes = iter(nodes)
        self.index = 0
    def __iter__(self):
        return self
    def __next__(self):
        try:
            node = next(self.nodes)
        except StopIteration:
            log.append(('end', self.pointer))
            raise
        log.append(('next', self.pointer, self.index))
        self.index += 1
        return node
class Tree:
    bl_rna = Rna()
    def __init__(self, pointer, nodes=()):
        self.pointer = pointer
        self.session_uid = pointer
        self.children = list(nodes)
    def as_pointer(self):
        return self.pointer
    @property
    def nodes(self):
        log.append(('nodes', self.pointer))
        return Nodes(self.pointer, self.children)
class Group:
    def __init__(self, tree):
        self.node_tree = tree
class Plain:
    pass
class Broken:
    @property
    def node_tree(self):
        raise RuntimeError('broken node')

target = Tree(99)
inner = Tree(2, [Plain(), Group(None)])
ordered = Tree(1, [Group(inner), Group(target), Group(Tree(3))])
shared = Tree(4)
diamond = Tree(1, [Group(Tree(2, [Group(shared)])), Group(Tree(3, [Group(shared)]))])
broken = Tree(5, [Broken()])
deep = Tree(0)
for pointer in range(1, 100_000):
    deep = Tree(pointer, [Group(deep)])
",
            )
            .expect("fake node-group source has no interior NUL");
            py.run(source.as_c_str(), Some(&globals), None)?;
            let get = |name: &str| -> Result<Bound<'_, PyAny>> {
                globals.get_item(name)?.ok_or_else(|| {
                    BlError::ValueError(format!("fake node-group global {name} is missing"))
                })
            };
            let log = get("log")?;
            let entries = || -> Result<Vec<String>> {
                let entries = log
                    .try_iter()?
                    .map(|entry| Ok(entry?.str()?.to_string()))
                    .collect::<Result<Vec<_>>>()?;
                log.call_method0("clear")?;
                Ok(entries)
            };

            assert!(
                tree_references(&get("ordered")?, (99, 99))?,
                "ordered traversal finds the target tree"
            );
            assert_eq!(
                entries()?,
                [
                    "('nodes', 1)",
                    "('next', 1, 0)",
                    "('nodes', 2)",
                    "('next', 2, 0)",
                    "('next', 2, 1)",
                    "('end', 2)",
                    "('next', 1, 1)",
                ],
                "nested trees are entered in node order and the first match stops iteration"
            );

            assert!(
                !tree_references(&get("diamond")?, (99, 99))?,
                "diamond traversal does not find an absent target"
            );
            let entered = entries()?
                .into_iter()
                .filter(|entry| entry.starts_with("('nodes'"))
                .collect::<Vec<_>>();
            assert_eq!(
                entered,
                [
                    "('nodes', 1)",
                    "('nodes', 2)",
                    "('nodes', 4)",
                    "('nodes', 3)"
                ],
                "a shared tree is entered once"
            );

            let error = tree_references(&get("broken")?, (99, 99))
                .expect_err("node inspection errors must propagate");
            assert!(error.to_string().contains("broken node"), "{error}");
            entries()?;

            let deep = get("deep")?;
            assert!(
                tree_references(&deep, (0, 0))?,
                "deep traversal finds the root identity"
            );
            assert!(
                !tree_references(&deep, (u64::MAX, -1))?,
                "deep traversal does not find an absent identity"
            );
            assert_eq!(
                entries()?
                    .iter()
                    .filter(|entry| entry.starts_with("('nodes'"))
                    .count(),
                199_999,
                "both deep walks enter every nested tree"
            );
            Ok(())
        })
        .expect("node-group reference walk fixture");
    }
}
