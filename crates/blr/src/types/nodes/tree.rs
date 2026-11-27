//! Node-tree ergonomics shared by every tree type.
//!
//! This covers standalone group creation, typed node creation, socket linking and node lookup.
//! Factories prove exact RNA identity deltas and guard
//! cleanup before fallible validation, while virtual link endpoints are rejected before Blender
//! can create dynamic item state. Every dispatched node-tree mutation invalidates outstanding
//! evaluated-mesh reservations, including an uncertain Blender error; preflight failures do not.
use blr_sys::bpy::types::{
    Node, NodeLink, NodeMethods, NodeSocket, NodeSocketMethods, NodeTreeInterface,
    NodeTreeInterfaceSocket_in_out as SocketDirection, NodeTreeMethods,
};
use blr_sys::{PyObjectBase, PyTypeMarker};
use pyo3::intern;
use pyo3::prelude::{Bound, Py, PyAny, PyResult, Python};
use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods};
use std::cell::Cell;
use std::collections::HashMap;

use super::{group, items};
use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::types::nodes;
use crate::types::nodes::{NodeExt, NodeGroupInstance};
use crate::types::objects::mesh_geometry;
use crate::utils::transaction::DispatchOutcome;
use crate::utils::{python_helpers, transaction};
use blr_sys::bpy::types::{CompositorNodeTree, GeometryNodeTree, ShaderNodeTree, TextureNodeTree};

/// Converts one generated paired-node result to its expected concrete output type.
pub(super) fn downcast_paired_output<T: NodeMethods + PyTypeMarker>(
    paired: Option<Node>,
    py: Python<'_>,
    missing_message: &'static str,
) -> Result<T> {
    paired
        .ok_or_else(|| BlError::ValueError(missing_message.to_owned()))?
        .downcast::<T>(py)
        .map_err(Into::into)
}

/// Standalone node-group creation in `bpy.data.node_groups` for the concrete tree newtypes.
///
/// Implemented for the four concrete tree types (geometry, shader, compositor, texture) — the
/// base `NodeTree` is abstract in bpy and cannot be instantiated.
pub trait NodeTreeNewExt: Sized {
    /// Creates a new empty node group of this tree type (`bpy.data.node_groups.new`).
    ///
    /// # Errors
    ///
    /// Propagates Python exceptions from reading `bpy.data.node_groups`. Once `node_groups.new` is
    /// dispatched, a Python error, a result that is not the sole new node group, or a wrong RNA
    /// type is reported as [`BlError::PartialMutation`]. If the call returns a handle, later
    /// validation failures trigger an exact-identity removal attempt; a failed removal is reported
    /// alongside the error. If the call raises after mutating Blender without returning a handle,
    /// the created group cannot be identified safely and may remain.
    fn try_new(access: SessionAccess<'_, '_>, name: &str) -> Result<Self>;

    /// Former name of [`NodeTreeNewExt::try_new`], kept while downstream callers migrate.
    ///
    /// # Errors
    ///
    /// Same as [`NodeTreeNewExt::try_new`].
    #[deprecated(
        since = "0.2.0",
        note = "renamed to `try_new`, the style guide's name for a constructor that returns `Result`"
    )]
    fn new(access: SessionAccess<'_, '_>, name: &str) -> Result<Self> {
        Self::try_new(access, name)
    }
}

fn tree_storage_identity(tree: &Bound<'_, PyAny>) -> Result<(u64, i64)> {
    let py = tree.py();
    Ok((
        tree.call_method0(intern!(py, "as_pointer"))?.extract()?,
        tree.getattr(intern!(py, "session_uid"))?.extract()?,
    ))
}

fn tree_rna_identifier(tree: &Bound<'_, PyAny>) -> Result<String> {
    let py = tree.py();
    Ok(tree
        .getattr(intern!(py, "bl_rna"))?
        .getattr(intern!(py, "identifier"))?
        .extract()?)
}

fn tree_collection_identities(collection: &Bound<'_, PyAny>) -> Result<Vec<(u64, i64)>> {
    collection
        .try_iter()?
        .map(|tree| tree_storage_identity(&tree?))
        .collect()
}

fn tree_identity_counts(identities: &[(u64, i64)]) -> HashMap<(u64, i64), usize> {
    let mut counts = HashMap::new();
    for identity in identities {
        *counts.entry(*identity).or_insert(0) += 1;
    }
    counts
}

fn same_tree_identities(left: &[(u64, i64)], right: &[(u64, i64)]) -> bool {
    tree_identity_counts(left) == tree_identity_counts(right)
}

fn validate_tree_creation(
    node_groups: &Bound<'_, PyAny>,
    created: &Bound<'_, PyAny>,
    expected_identifier: &str,
    before: &[(u64, i64)],
) -> Result<()> {
    let created_identity = tree_storage_identity(created)?;
    if before.contains(&created_identity) {
        return Err(BlError::ValueError(format!(
            "node tree factory returned pre-existing identity {created_identity:?}"
        )));
    }
    let mut expected = before.to_vec();
    expected.push(created_identity);
    let after = tree_collection_identities(node_groups)?;
    if !same_tree_identities(&after, &expected) {
        return Err(BlError::ValueError(format!(
            "node tree factory changed node-group identity (expected {expected:?}, got {after:?})"
        )));
    }
    let actual_identifier = tree_rna_identifier(created)?;
    if actual_identifier != expected_identifier {
        return Err(BlError::TypeError(format!(
            "node tree factory returned RNA '{actual_identifier}', expected '{expected_identifier}'"
        )));
    }
    Ok(())
}

fn remove_created_tree(
    node_groups: &Bound<'_, PyAny>,
    created: &Py<PyAny>,
    expected: &[(u64, i64)],
) -> Result<()> {
    let py = node_groups.py();
    let created_identity = tree_storage_identity(created.bind(py))?;
    if expected.contains(&created_identity) {
        return Err(BlError::ValueError(
            "node tree rollback refused to remove a pre-existing node group".into(),
        ));
    }
    let before = tree_collection_identities(node_groups)?;
    let mut expected_before = expected.to_vec();
    expected_before.push(created_identity);
    if !same_tree_identities(&before, &expected_before) {
        return Err(BlError::ValueError(format!(
            "node tree rollback target identity {created_identity:?} was not the sole addition (expected {expected_before:?}, got {before:?})"
        )));
    }
    let result = mesh_geometry::fenced(|| {
        node_groups.call_method1(intern!(py, "remove"), (created.bind(py),))
    });
    result?;
    let after = tree_collection_identities(node_groups)?;
    if after.contains(&created_identity) {
        return Err(BlError::ValueError(format!(
            "node tree rollback target {created_identity:?} remained after removal"
        )));
    }
    if !same_tree_identities(&after, expected) {
        return Err(BlError::ValueError(format!(
            "node tree rollback changed unrelated node groups (expected {expected:?}, got {after:?})"
        )));
    }
    Ok(())
}

macro_rules! impl_node_tree_new {
    ($($tree:ty),+ $(,)?) => {$(
        impl NodeTreeNewExt for $tree {
            fn try_new(access: SessionAccess<'_, '_>, name: &str) -> Result<Self> {
                let py = access.checked_python()?;
                let node_groups = py
                    .import(intern!(py, "bpy"))?
                    .getattr(intern!(py, "data"))?
                    .getattr(intern!(py, "node_groups"))?;
                let expected_identifier = crate::types::nodes::bl_idname::<$tree>();
                let before = tree_collection_identities(&node_groups)?;
                transaction::run("create node tree", |runner| {
                    let created = runner.irreversible_dispatch(|| {
                        crate::types::objects::mesh_geometry::fenced_outcome(|| {
                            node_groups.call_method1(
                                intern!(py, "new"),
                                (name, expected_identifier),
                            )
                        })
                        .map_attempted(|result| {
                            let primary = result.map(|created| created.unbind()).map_err(Into::into);
                            python_helpers::finish_with_cleanup(primary, access.ensure_live())
                        })
                    })?;

                    // Register the guarded inverse before any pointer, collection, RNA, or
                    // generated-wrapper readback can fail. The rollback helper repeats the
                    // sole-addition proof and refuses uncertain removal.
                    let rollback_groups = &node_groups;
                    let rollback_created = created.clone_ref(py);
                    let rollback_expected = &before;
                    runner.register_rollback(move || {
                        remove_created_tree(rollback_groups, &rollback_created, rollback_expected)
                    });
                    // Prove the returned RNA is the sole collection addition before reading its
                    // type. Names are not identities: Blender can uniquify them, while this
                    // handle continues to identify only the datablock created by this call.
                    runner.non_restorable_step(|| {
                        validate_tree_creation(
                            &node_groups,
                            created.bind(py),
                            expected_identifier,
                            &before,
                        )
                    })?;
                    runner.non_restorable_step(|| Ok(created.bind(py).extract::<$tree>()?))
                })
            }
        }
    )+};
}
impl_node_tree_new!(
    GeometryNodeTree,
    ShaderNodeTree,
    CompositorNodeTree,
    TextureNodeTree,
);

/// Graph-building ergonomics for any node tree (blanket-implemented over the generated
/// `NodeTreeMethods`).
pub trait NodeTreeExt: NodeTreeMethods {
    /// Returns the tree's optional group interface through the session-checked hand layer.
    /// The `Option` is preserved when Blender reports no interface for this tree. The returned
    /// generated handle follows the same document-lifetime limits as other raw Blender handles.
    ///
    /// # Errors
    ///
    /// Propagates the Python exception if reading the tree's `interface` raises.
    fn group_interface(&self, access: SessionAccess<'_, '_>) -> Result<Option<NodeTreeInterface>> {
        Ok(self.interface(access.checked_python()?)?)
    }

    /// Adds a node of type `T` (`bl_idname` derived from `T::PY_CLASS`) and returns it typed.
    /// Unknown node types and wrong-family nodes error at the bpy layer with the bpy message.
    ///
    /// # Errors
    ///
    /// Propagates Python exceptions from the node-collection snapshot. Once `nodes.new` is
    /// dispatched, a Python error (including an unknown or wrong-family node type), a result that
    /// is not the sole new node, or a wrong RNA type is reported as [`BlError::PartialMutation`].
    /// If the call returns a node handle, later validation failures trigger exact-identity cleanup;
    /// a failed removal is reported alongside the error. If the call raises after mutating Blender
    /// without returning a handle, the node cannot be identified safely and may remain. As in
    /// [`remove_node`](Self::remove_node), item collections and keys issued for a returned node,
    /// for example by a Python callback during the call, are retired before its removal.
    ///
    /// ```compile_fail
    /// use blr::types::nodes::{NodeExt, NodeTreeExt};
    /// use blr::{GeometryNodeTree, Mesh, SessionAccess};
    ///
    /// fn reject_non_node(tree: &GeometryNodeTree, access: SessionAccess<'_, '_>) {
    ///     let _ = tree.add_node::<Mesh>(access);
    /// }
    /// ```
    fn add_node<T: NodeMethods + PyTypeMarker>(&self, access: SessionAccess<'_, '_>) -> Result<T> {
        let py = access.checked_python()?;
        let tree = self.__pyo3_obj().bind(py);
        let before = node_collection_pointers(tree)?;
        transaction::run("add node", |runner| {
            // Keep the raw return value before any generated-wrapper extraction. `nodes.new` can
            // have inserted a node even when converting that return value or downcasting it fails.
            let raw = runner.irreversible_dispatch(|| {
                add_node_raw(tree, nodes::bl_idname::<T>()).map_attempted(|primary| {
                    python_helpers::finish_with_cleanup(primary, access.ensure_live())
                })
            })?;
            // Register the guarded inverse before any pointer, collection, RNA, or wrapper
            // readback can fail. The cleanup helper repeats the exact sole-addition proof.
            let rollback_node = raw.clone_ref(py);
            let rollback_expected = &before;
            runner.register_rollback(move || {
                remove_node_raw(tree, &rollback_node, rollback_expected)
            });

            // Establish exact ownership from raw pointer/set delta before reading the RNA type.
            let returned_pointer: u64 = runner.non_restorable_step(|| {
                Ok(raw
                    .bind(py)
                    .call_method0(intern!(py, "as_pointer"))?
                    .extract()?)
            })?;
            let after = runner.non_restorable_step(|| node_collection_pointers(tree))?;
            runner.non_restorable_step(|| {
                validate_node_creation(&before, &after, returned_pointer)
            })?;
            runner
                .non_restorable_step(|| validate_node_rna(raw.bind(py), nodes::bl_idname::<T>()))?;

            let node = runner.non_restorable_step(|| Ok(raw.bind(py).extract::<Node>()?))?;
            runner.non_restorable_step(|| Ok(node.downcast::<T>(py)?))
        })
    }
    /// Dynamic escape hatch: adds a node by its `bl_idname` string, returning the base [`Node`].
    ///
    /// # Errors
    ///
    /// Propagates Python exceptions from the node-collection snapshot. Once `nodes.new` is
    /// dispatched, a Python error (including an unknown `bl_idname`), a result that is not the sole
    /// new node, or an RNA identifier other than `bl_idname` is reported as
    /// [`BlError::PartialMutation`]. If the call returns a node handle, later validation failures
    /// trigger exact-identity cleanup; a failed removal is reported alongside the error. If the
    /// call raises after mutating Blender without returning a handle, the node cannot be identified
    /// safely and may remain. Item collections and keys issued for a returned node are retired
    /// before its removal, as in [`remove_node`](Self::remove_node).
    fn add_node_by_name(&self, access: SessionAccess<'_, '_>, bl_idname: &str) -> Result<Node> {
        let py = access.checked_python()?;
        let tree = self.__pyo3_obj().bind(py);
        let before = node_collection_pointers(tree)?;
        transaction::run("add node", |runner| {
            // As in `add_node`, retain the exact raw object before extracting the generated Node
            // wrapper so an insertion followed by extraction failure cannot orphan a node.
            let raw = runner.irreversible_dispatch(|| {
                add_node_raw(tree, bl_idname).map_attempted(|primary| {
                    python_helpers::finish_with_cleanup(primary, access.ensure_live())
                })
            })?;
            // Register the guarded inverse before any pointer, collection, RNA, or wrapper
            // readback can fail. The cleanup helper repeats the exact sole-addition proof.
            let rollback_node = raw.clone_ref(py);
            let rollback_expected = &before;
            runner.register_rollback(move || {
                remove_node_raw(tree, &rollback_node, rollback_expected)
            });

            // Establish exact ownership from raw pointer/set delta before reading the RNA type.
            let returned_pointer: u64 = runner.non_restorable_step(|| {
                Ok(raw
                    .bind(py)
                    .call_method0(intern!(py, "as_pointer"))?
                    .extract()?)
            })?;
            let after = runner.non_restorable_step(|| node_collection_pointers(tree))?;
            runner.non_restorable_step(|| {
                validate_node_creation(&before, &after, returned_pointer)
            })?;
            runner.non_restorable_step(|| validate_node_rna(raw.bind(py), bl_idname))?;

            runner.non_restorable_step(|| Ok(raw.bind(py).extract::<Node>()?))
        })
    }
    /// Removes `node` from this tree (`tree.nodes.remove(node)`). The collection is duck-typed
    /// (`isinstance(nodes, bpy.types.Nodes)` is False in 5.2), so the call goes on the live handle.
    ///
    /// Every [`NodeItemCollection`](super::NodeItemCollection) and
    /// [`NodeItemKey`](super::NodeItemKey) issued for `node` is retired before Blender is called,
    /// and stays retired even if the removal fails: Blender reuses a removed node's address for
    /// the next node of the same type in this tree, so those handles must not re-acquire it.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is current and [`BlError::ValueError`] if
    /// `node` belongs to another tree or is not a member of this one, before anything is removed.
    /// Once `nodes.remove` is dispatched, a Python error or any node-set change other than the
    /// removal is reported as [`BlError::PartialMutation`].
    fn remove_node(&self, access: SessionAccess<'_, '_>, node: &Node) -> Result<()> {
        let py = access.checked_python()?;
        let tree = self.__pyo3_obj().bind(py);
        let node = node.bind(py);
        let identity = items::node_identity_for_tree(tree, node)?;
        let removed_pointer: u64 = node.call_method0(intern!(py, "as_pointer"))?.extract()?;
        let before = node_collection_pointers(tree)?;
        let nodes = tree.getattr(intern!(py, "nodes"))?;
        // Invalidate and retire every collection generation before Blender can free or reuse the
        // node's RNA storage. A failed Python removal remains conservatively retired.
        mesh_geometry::ensure_evaluated_mesh_registry_healthy()?;
        items::invalidate_node_generations(&identity)?;
        transaction::run("remove node", |runner| {
            runner.irreversible_dispatch(|| {
                mesh_geometry::fenced_outcome(|| nodes.call_method1(intern!(py, "remove"), (node,)))
                    .map_attempted(|result| {
                        python_helpers::finish_with_cleanup(result, access.ensure_live())
                    })
            })?;
            runner.non_restorable_step(|| {
                let after = node_collection_pointers(tree)?;
                validate_node_removal(&before, &after, removed_pointer)
            })
        })
    }
    /// Links `from`'s output socket named `output` to `to`'s input socket named `input` (first
    /// name match on both sides; use [`NodeExt::output_at`]/[`NodeExt::input_at`] +
    /// [`NodeTreeExt::link_sockets`] for duplicate socket names).
    ///
    /// # Errors
    ///
    /// Returns the [`NodeExt::output`] and [`NodeExt::input`] lookup errors when either socket name
    /// is absent, and otherwise the [`link_sockets`](Self::link_sockets) errors.
    fn link<A: NodeMethods, B: NodeMethods>(
        &self,
        access: SessionAccess<'_, '_>,
        from: &A,
        output: &str,
        to: &B,
        input: &str,
    ) -> Result<NodeLink> {
        let _py = access.checked_python()?;
        self.link_sockets(
            access,
            &from.output(access, output)?,
            &to.input(access, input)?,
        )
    }
    /// Raw socket-level link: `from` must be an output socket and `to` an input socket (checked
    /// here, since bpy's argument naming is inverted and easy to get wrong). Virtual endpoints
    /// are rejected for item-backed dynamic nodes because Blender may mutate their item
    /// collections while creating a link. The bake node is the one supported exception: its
    /// `NodeSocketVirtual` extension endpoint is the public way to create a bake geometry socket.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before dispatch if an endpoint is an unsupported virtual
    /// socket, has the wrong direction, does not belong to a node of this tree, or would exceed a
    /// socket link limit; Python exceptions from these readbacks are propagated. An already-present
    /// link is returned unchanged. Once `links.new` is dispatched, a Python error or any unexpected
    /// link-set change is reported as [`BlError::PartialMutation`]. Cleanup removes a new link only
    /// when its exact returned identity is available and proven to be the sole addition, then
    /// restores changed link metadata. If the call raises after adding a link without returning its
    /// handle, cleanup refuses uncertain removal and reports that failure alongside the error.
    fn link_sockets(
        &self,
        access: SessionAccess<'_, '_>,
        from: &NodeSocket,
        to: &NodeSocket,
    ) -> Result<NodeLink> {
        let py = access.checked_python()?;
        let tree = self.__pyo3_obj().bind(py);
        reject_virtual_socket(from.bind(py), "source")?;
        reject_virtual_socket(to.bind(py), "target")?;
        validate_socket_endpoint(tree, from, SocketDirection::Output)?;
        validate_socket_endpoint(tree, to, SocketDirection::Input)?;

        let requested = LinkEndpoint {
            from: socket_pointer(from.bind(py))?,
            to: socket_pointer(to.bind(py))?,
        };
        let links_handle = self.links(py)?;
        let links = links_handle.bind(py);
        let (before, snapshots) = snapshot_links(links)?;
        let already_present = before.contains(&requested);
        if already_present {
            for link in links.try_iter()? {
                let link = link?;
                if link_endpoint(&link)? == requested {
                    return Ok(link.extract::<NodeLink>()?);
                }
            }
            return Err(BlError::ValueError(
                "node link endpoint snapshot could not be reacquired".into(),
            ));
        }
        let is_multi_input = to.is_multi_input(py)?;
        let source_link_limit = from.link_limit(py)?;
        let target_link_limit = to.link_limit(py)?;
        // `verify_limits=false` is intentional: Blender otherwise replaces an existing link.
        // Preflight both endpoint limits so that disabling that replacement policy cannot allow
        // an output or input-side collateral mutation. Zero means unlimited in Blender's RNA
        // contract.
        validate_link_limits(
            &before,
            requested,
            source_link_limit,
            target_link_limit,
            is_multi_input,
        )?;
        // Blender 5.2 made `verify_limits` / `handle_dynamic_sockets` keyword-only on
        // `NodeLinks.new(input, output, ...)`, so they must be passed as kwargs (the
        // collection itself is duck-typed — `isinstance(links, bpy.types.NodeLinks)` is False).
        let rollback_pointer = Cell::new(None);
        transaction::run("link node sockets", |runner| {
            let rollback_snapshots = &snapshots;
            let rollback_pointer_for_cleanup = &rollback_pointer;

            let kwargs = PyDict::new(py);
            kwargs.set_item(intern!(py, "verify_limits"), false)?;
            kwargs.set_item(intern!(py, "handle_dynamic_sockets"), true)?;
            // Blender's API is `new(input, output, ...)`, despite the hand-layer names `from`
            // and `to`; passing the sockets in this order is part of the postcondition below.
            let link = runner.non_restorable_dispatch_with_rollback(
                || {
                    // Link insertion can retag existing links before returning an error. Fence the
                    // dispatch boundary against evaluated meshes, including uncertain failures.
                    mesh_geometry::fenced_outcome(|| {
                        links.call_method(
                            intern!(py, "new"),
                            (to.bind(py), from.bind(py)),
                            Some(&kwargs),
                        )
                    })
                    .map_attempted(|result| {
                        python_helpers::finish_with_cleanup(result, access.ensure_live())
                    })
                },
                move || {
                    remove_new_links(
                        links,
                        rollback_snapshots,
                        rollback_pointer_for_cleanup.get(),
                    )
                },
            )?;
            let (returned_pointer, actual) =
                runner.non_restorable_step(|| capture_returned_link(&link, &rollback_pointer))?;
            if !link_endpoints_match_request(&link, from.bind(py), to.bind(py), requested, actual)?
            {
                return Err(BlError::ValueError(format!(
                    "node link postcondition has endpoints {actual:?}, requested {requested:?}"
                )));
            }
            let (_after, after_snapshots) = runner.non_restorable_step(|| snapshot_links(links))?;
            runner.non_restorable_step(|| {
                // Dynamic bake endpoints are replaced by concrete sockets during `new`; use the
                // observed endpoint identity for the complete-link-set postcondition after the
                // node/endpoint ownership check above has tied it to the requested virtual one.
                validate_link_creation(&snapshots, &after_snapshots, actual, returned_pointer)
            })?;
            runner.non_restorable_step(|| link.extract::<NodeLink>().map_err(Into::into))
        })
    }
    /// Returns the node named `name`, or `None` when the tree has no such node.
    ///
    /// Only a missing collection key is treated as absence. Python access failures and
    /// extraction errors are returned unchanged.
    ///
    /// # Errors
    ///
    /// Propagates Python exceptions from reading `nodes` or from the key lookup, and extraction
    /// errors if the found value is not a node.
    ///
    /// Use it to make name-based graph edits repeatable:
    ///
    /// ```no_run
    /// use blr::{GeometryNodeTree, Node};
    /// use blr::blr_sys::bpy::types::NodeMethods;
    /// use blr::result::BlResult;
    /// use blr::runtime::SessionAccess;
    /// use blr::types::nodes::NodeTreeExt;
    ///
    /// fn reuse_or_add_output(
    ///     tree: &GeometryNodeTree,
    ///     access: SessionAccess<'_, '_>,
    /// ) -> BlResult<Node> {
    ///     match tree.try_find_node(access, "Output")? {
    ///         Some(node) => Ok(node),
    ///         None => {
    ///             let node = tree.add_node_by_name(access, "NodeGroupOutput")?;
    ///             node.set_name(access.raw_python(), "Output")?;
    ///             Ok(node)
    ///         }
    ///     }
    /// }
    /// ```
    fn try_find_node(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<Option<Node>> {
        let py = access.checked_python()?;
        let nodes = self.nodes(py)?;
        Ok(nodes.get_by_key(py, name)?)
    }
    /// Returns the node named `name`, or a `ValueError` listing the tree's node names.
    ///
    /// This is the required form of [`NodeTreeExt::try_find_node`].
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] listing the available node names if no node is named `name`,
    /// and propagates [`try_find_node`](Self::try_find_node) errors and Python exceptions from
    /// reading node names.
    fn find_node(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<Node> {
        if let Some(node) = self.try_find_node(access, name)? {
            return Ok(node);
        }
        let py = access.checked_python()?;
        let nodes = self.nodes(py)?;
        let mut available = Vec::new();
        for node in nodes.iter(py)? {
            available.push(node.name(py)?);
        }
        Err(BlError::ValueError(format!(
            "node tree has no node named {name:?} (available: {available:?})"
        )))
    }
    /// Returns the first node in this tree that is an instance of `T`, or `None` if none match.
    /// Python access and downcast errors propagate.
    ///
    /// # Errors
    ///
    /// Propagates Python exceptions from iterating `nodes` and errors from probing each node's
    /// type.
    ///
    /// This supports idempotent graph construction by node kind:
    ///
    /// ```no_run
    /// use blr::blr_sys::bpy::types::ShaderNodeMath;
    /// use blr::result::BlResult;
    /// use blr::GeometryNodeTree;
    /// use blr::types::nodes::NodeTreeExt;
    /// use blr::runtime::SessionAccess;
    ///
    /// fn reuse_or_add_math(
    ///     tree: &GeometryNodeTree,
    ///     access: SessionAccess<'_, '_>,
    /// ) -> BlResult<ShaderNodeMath> {
    ///     match tree.try_find_node_of::<ShaderNodeMath>(access)? {
    ///         Some(node) => Ok(node),
    ///         None => tree.add_node::<ShaderNodeMath>(access),
    ///     }
    /// }
    /// ```
    ///
    /// Non-node RNA types cannot be queried as nodes:
    ///
    /// ```compile_fail
    /// use blr::blr_sys::bpy::types::ShaderNodeMath;
    /// use blr::types::nodes::NodeTreeExt;
    /// use blr::{GeometryNodeTree, Mesh, SessionAccess};
    ///
    /// fn reject_non_node(tree: &GeometryNodeTree, access: SessionAccess<'_, '_>) {
    ///     let _ = tree.try_find_node_of::<Mesh>(access);
    /// }
    /// ```
    fn try_find_node_of<T: NodeMethods + PyTypeMarker>(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<Option<T>> {
        let py = access.checked_python()?;
        for node in self.nodes(py)?.iter(py)? {
            if let Some(found) = node.try_downcast::<T>(py)? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }
    /// Returns the first node in this tree that is an instance of the concrete node newtype `T`
    /// (e.g. `ShaderNodeBsdfPrincipled`), typed. Errors with a `ValueError` listing the tree's
    /// present node `type` identifiers (Blender's `Node.type` enum, e.g. `"MATH"`, not the RNA
    /// class name) if no node matches. Use this to locate a well-known node by kind rather than
    /// by (renameable) name.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] listing the present node `type` identifiers if no node
    /// matches, and propagates [`try_find_node_of`](Self::try_find_node_of) errors and Python
    /// exceptions from reading node types.
    fn find_node_of<T: NodeMethods + PyTypeMarker>(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<T> {
        if let Some(found) = self.try_find_node_of::<T>(access)? {
            return Ok(found);
        }
        let py = access.checked_python()?;
        let mut present = Vec::new();
        for node in self.nodes(py)?.iter(py)? {
            present.push(
                node.bind(py)
                    .getattr(intern!(py, "type"))?
                    .extract::<String>()?,
            );
        }
        Err(BlError::ValueError(format!(
            "node tree has no node of the requested type (present node types: {present:?})"
        )))
    }
    /// Adds a group-instance node of type `G` and assigns `sub` as its sub-group, returning the
    /// typed instance. After this the instance exposes `sub`'s interface sockets (drive them with
    /// [`NodeExt`]/[`NodeTreeExt::link`]). `sub`'s tree family is enforced at compile time by
    /// `G::Tree`, so a wrong-family sub-group is a type error rather than a silently-empty group.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::TypeError`] if either tree's RNA type is not `G::Tree`, and
    /// [`BlError::ValueError`] if `sub` is this tree or references it, before anything is created.
    /// Failures of the [`add_node`](Self::add_node) step, the sub-tree assignment or its
    /// verification are reported as [`BlError::PartialMutation`] after the new group node is
    /// removed again, with its item collections and keys retired first as in
    /// [`remove_node`](Self::remove_node); a failed removal is reported alongside the error.
    ///
    /// ```compile_fail
    /// use blr::prelude::*;
    /// use blr::{GeometryNodeTree, ShaderNodeTree};
    /// use blr::blr_sys::bpy::types::GeometryNodeGroup;
    ///
    /// fn main() -> Result<(), Box<dyn std::error::Error>> {
    ///     let session = BlenderSession::initialize()?;
    ///     let _blend = BlendProject::empty(&session)?;
    ///     session.with_python(|access| {
    ///         let shader = ShaderNodeTree::try_new(access, "shader")?;
    ///         let main = GeometryNodeTree::try_new(access, "main")?;
    ///         // A GeometryNodeGroup requires a &GeometryNodeTree sub-group — passing a
    ///         // &ShaderNodeTree is a compile error.
    ///         let _ = main.add_group::<GeometryNodeGroup>(access, &shader)?;
    ///         Ok(())
    ///     })?;
    ///     Ok(())
    /// }
    /// ```
    ///
    /// ```no_run
    /// use blr::prelude::*;
    /// use blr::{CompositorNodeTree, GeometryNodeTree, ShaderNodeTree};
    /// use blr::blr_sys::bpy::types::{CompositorNodeGroup, GeometryNodeGroup, ShaderNodeGroup};
    ///
    /// fn main() -> Result<(), Box<dyn std::error::Error>> {
    ///     let session = BlenderSession::initialize()?;
    ///     let _blend = BlendProject::empty(&session)?;
    ///     session.with_python(|access| {
    ///         let geo = GeometryNodeTree::try_new(access, "geo")?;
    ///         let geo_sub = GeometryNodeTree::try_new(access, "geo_sub")?;
    ///         let _ = geo.add_group::<GeometryNodeGroup>(access, &geo_sub)?;
    ///
    ///         let shader = ShaderNodeTree::try_new(access, "shader")?;
    ///         let shader_sub = ShaderNodeTree::try_new(access, "shader_sub")?;
    ///         let _ = shader.add_group::<ShaderNodeGroup>(access, &shader_sub)?;
    ///
    ///         let comp = CompositorNodeTree::try_new(access, "comp")?;
    ///         let comp_sub = CompositorNodeTree::try_new(access, "comp_sub")?;
    ///         let _ = comp.add_group::<CompositorNodeGroup>(access, &comp_sub)?;
    ///         Ok(())
    ///     })?;
    ///     Ok(())
    /// }
    /// ```
    fn add_group<G: NodeGroupInstance + NodeMethods>(
        &self,
        access: SessionAccess<'_, '_>,
        sub: &G::Tree,
    ) -> Result<G> {
        let py = access.checked_python()?;
        let parent_tree = self.__pyo3_obj().bind(py);
        let sub_tree = sub.as_ref().__pyo3_obj().bind(py);
        validate_group_tree_family::<G>(parent_tree, sub_tree)?;
        // Reject direct and transitive cycles before creating anything. A failed Blender setter
        // is still allowed to have created an orphan node, so the success path below also keeps
        // an exact RNA handle for rollback and verifies the assignment by tree identity.
        group::reject_recursive_assignment(parent_tree, sub_tree)?;
        let before = node_collection_pointers(parent_tree)?;

        transaction::run("add node group", |runner| {
            // Reuse the checked raw-node creation path so group nodes get the same exact
            // before/after identity proof as ordinary nodes.
            let group = runner.non_restorable_step(|| self.add_node::<G>(access))?;

            // Register the inverse before assigning the sub-tree. The exact wrapper identity is
            // retained, and cleanup verifies that only this node disappeared.
            let rollback_node = group.__pyo3_obj().clone_ref(py);
            let rollback_expected = &before;
            runner.register_rollback(move || {
                remove_node_raw(parent_tree, &rollback_node, rollback_expected)
            });

            runner.non_restorable_step(|| group.assign_node_tree(access, sub))?;
            runner.non_restorable_step(|| group::verify_group_assignment(&group, sub, py))?;
            Ok(group)
        })
    }
}

fn validate_group_tree_family<G: NodeGroupInstance>(
    parent_tree: &Bound<'_, PyAny>,
    sub_tree: &Bound<'_, PyAny>,
) -> Result<()> {
    let expected_identifier = nodes::bl_idname::<G::Tree>();
    for (role, tree) in [("parent", parent_tree), ("sub", sub_tree)] {
        let actual_identifier = tree
            .getattr(intern!(tree.py(), "bl_rna"))?
            .getattr(intern!(tree.py(), "identifier"))?
            .extract::<String>()?;
        if actual_identifier != expected_identifier {
            return Err(BlError::TypeError(format!(
                "group {role} tree has RNA '{actual_identifier}', expected '{expected_identifier}'"
            )));
        }
    }
    Ok(())
}

/// Calls the live node collection while retaining the exact raw return object. The caller must
/// register its inverse before attempting any generated-wrapper extraction or downcast.
fn add_node_raw(tree: &Bound<'_, PyAny>, bl_idname: &str) -> DispatchOutcome<Py<PyAny>> {
    let py = tree.py();
    let nodes = match tree.getattr(intern!(py, "nodes")) {
        Ok(nodes) => nodes,
        Err(error) => {
            return DispatchOutcome::Blocked(error.into());
        }
    };
    mesh_geometry::fenced_outcome(|| nodes.call_method1(intern!(py, "new"), (bl_idname,)))
        .map_attempted(|result| result.map(Bound::unbind))
}

/// Removes one exact raw node returned by [`add_node_raw`]. This deliberately avoids generated
/// wrapper extraction: cleanup must still work when conversion of the newly-created node failed.
///
/// Like [`NodeTreeExt::remove_node`], it retires every item-collection generation issued for the
/// node before Blender can free its storage. A Python callback during the failed operation
/// may have captured such a collection, and Blender reuses the freed address for the next node of
/// the same type in this tree. If the identity cannot be captured, the node is not removed.
fn remove_node_raw(
    tree: &Bound<'_, PyAny>,
    node: &Py<PyAny>,
    expected_remaining: &[u64],
) -> Result<()> {
    let py = tree.py();
    let pointer: u64 = node
        .bind(py)
        .call_method0(intern!(py, "as_pointer"))?
        .extract()?;
    if expected_remaining.contains(&pointer) {
        return Err(BlError::ValueError(format!(
            "node rollback refused to remove pre-existing identity {pointer}"
        )));
    }
    let before = node_collection_pointers(tree)?;
    let mut expected_before = expected_remaining.to_vec();
    expected_before.push(pointer);
    if !same_node_identities(&before, &expected_before) {
        return Err(BlError::ValueError(format!(
            "node rollback target identity {pointer} was not the sole addition (expected {expected_before:?}, got {before:?})"
        )));
    }
    // Retire only after the sole-addition proof, so a refused rollback never retires handles of a
    // node it leaves in place. A failed Python removal remains conservatively retired.
    let identity = items::node_identity_for_tree(tree, node.bind(py))?;
    let nodes = tree.getattr(intern!(py, "nodes"))?;
    items::invalidate_node_generations(&identity)?;
    let result =
        mesh_geometry::fenced(|| nodes.call_method1(intern!(py, "remove"), (node.bind(py),)));
    result?;
    let after = node_collection_pointers(tree)?;
    if after.contains(&pointer) {
        return Err(BlError::ValueError(format!(
            "node rollback target {pointer} remained after removal"
        )));
    }
    if !same_node_identities(&after, expected_remaining) {
        return Err(BlError::ValueError(format!(
            "node rollback changed unrelated identity (expected {expected_remaining:?}, got {after:?})"
        )));
    }
    Ok(())
}

fn node_collection_pointers(tree: &Bound<'_, PyAny>) -> Result<Vec<u64>> {
    let py = tree.py();
    tree.getattr(intern!(py, "nodes"))?
        .try_iter()?
        .map(|node| {
            let node = node?;
            let pointer: u64 = node.call_method0(intern!(py, "as_pointer"))?.extract()?;
            Ok(pointer)
        })
        .collect()
}

fn node_identity_counts(pointers: &[u64]) -> HashMap<u64, usize> {
    let mut counts = HashMap::new();
    for pointer in pointers {
        *counts.entry(*pointer).or_insert(0) += 1;
    }
    counts
}

fn same_node_identities(left: &[u64], right: &[u64]) -> bool {
    node_identity_counts(left) == node_identity_counts(right)
}

fn validate_node_creation(before: &[u64], after: &[u64], returned_pointer: u64) -> Result<()> {
    if before.contains(&returned_pointer) {
        return Err(BlError::ValueError(format!(
            "node factory returned pre-existing identity {returned_pointer}"
        )));
    }

    let mut remaining_counts = node_identity_counts(before);
    let mut added = Vec::new();
    for pointer in after {
        match remaining_counts.get_mut(pointer) {
            Some(count) if *count > 0 => *count -= 1,
            _ => added.push(*pointer),
        }
    }
    let mut remaining = Vec::new();
    // Greedy subtraction consumes the earliest copy of each identity, so leftovers are latest.
    for pointer in before.iter().rev() {
        match remaining_counts.get_mut(pointer) {
            Some(count) if *count > 0 => {
                *count -= 1;
                remaining.push(*pointer);
            }
            Some(_) | None => {}
        }
    }
    remaining.reverse();
    if !remaining.is_empty() {
        return Err(BlError::ValueError(format!(
            "node factory removed pre-existing identities {remaining:?}"
        )));
    }
    if added.len() != 1 || added[0] != returned_pointer {
        return Err(BlError::ValueError(format!(
            "node factory identity mismatch (expected sole addition {returned_pointer}, got {added:?})"
        )));
    }
    Ok(())
}

fn validate_node_rna(node: &Bound<'_, PyAny>, expected_identifier: &str) -> Result<()> {
    let py = node.py();
    let actual_identifier: String = node
        .getattr(intern!(py, "bl_rna"))?
        .getattr(intern!(py, "identifier"))?
        .extract()?;
    if actual_identifier != expected_identifier {
        return Err(BlError::TypeError(format!(
            "node factory returned RNA '{actual_identifier}', expected '{expected_identifier}'"
        )));
    }
    Ok(())
}

fn validate_node_removal(before: &[u64], after: &[u64], removed_pointer: u64) -> Result<()> {
    let Some(removed_index) = before
        .iter()
        .position(|pointer| *pointer == removed_pointer)
    else {
        return Err(BlError::ValueError(
            "node removal target was absent from the preflight snapshot".into(),
        ));
    };
    let mut expected = before.to_vec();
    expected.remove(removed_index);
    if after.contains(&removed_pointer) {
        return Err(BlError::ValueError(format!(
            "node removal target {removed_pointer} remained after removal"
        )));
    }
    if !same_node_identities(after, &expected) {
        return Err(BlError::ValueError(format!(
            "node removal changed an unexpected node identity (expected {expected:?}, got {after:?})"
        )));
    }
    Ok(())
}

impl<T: NodeTreeMethods> NodeTreeExt for T {}

/// Adds a zone's input and output nodes, then pairs them, as one mutation plan.
///
/// The repeat, closure and simulation zone builders share this transaction. Each created node is
/// removed in LIFO order when a later step fails. A failure while adding a node or dispatching
/// `pair` is a [`BlError::PartialMutation`]; a declined pairing (`pair` returning `false`) is a
/// [`BlError::ValueError`] with the `declined` message, returned after both nodes are rolled back.
/// The pairing dispatch is fenced like every other node-tree mutation.
pub(super) fn add_paired_zone<'py, Tree, Input, Output>(
    tree: &Tree,
    access: SessionAccess<'_, 'py>,
    operation: &'static str,
    declined: &'static str,
    pair: impl FnOnce(Python<'py>, &Input, &Output) -> PyResult<bool>,
) -> Result<(Input, Output)>
where
    Tree: NodeTreeMethods,
    Input: NodeMethods + PyTypeMarker + AsRef<Node>,
    Output: NodeMethods + PyTypeMarker + AsRef<Node>,
{
    let py = access.checked_python()?;
    transaction::run(operation, |runner| {
        let input: Input = runner.non_restorable_step(|| tree.add_node(access))?;
        let rollback_input = input.clone_ref(py);
        runner.register_rollback(move || tree.remove_node(access, rollback_input.as_ref()));

        let output: Output = runner.non_restorable_step(|| tree.add_node(access))?;
        let rollback_output = output.clone_ref(py);
        runner.register_rollback(move || tree.remove_node(access, rollback_output.as_ref()));

        let paired =
            runner.non_restorable_step(|| mesh_geometry::fenced(|| pair(py, &input, &output)))?;
        if !paired {
            return Err(BlError::ValueError(declined.to_owned()));
        }
        Ok((input, output))
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct LinkEndpoint {
    from: u64,
    to: u64,
}

/// Checks the complete link collection after `NodeLinks.new`.
///
/// With `verify_limits=false`, Blender must leave every previous link in place. Comparing a
/// multiset (rather than merely checking the new link) catches unrelated collateral mutations.
fn validate_link_set(
    before: &[LinkEndpoint],
    after: &[LinkEndpoint],
    requested: LinkEndpoint,
) -> Result<()> {
    // Blender treats an already-present link as idempotent: `links.new` returns a link handle
    // without adding a duplicate. Model that stable no-op before applying the limit rule.
    let expected = if before.contains(&requested) {
        before.to_vec()
    } else {
        let mut expected = before.to_vec();
        expected.push(requested);
        expected
    };

    let mut expected_counts = HashMap::new();
    for link in expected {
        *expected_counts.entry(link).or_insert(0_usize) += 1;
    }
    let mut actual_counts = HashMap::new();
    for link in after {
        *actual_counts.entry(*link).or_insert(0_usize) += 1;
    }
    if expected_counts != actual_counts {
        return Err(BlError::ValueError(format!(
            "node link postcondition changed unrelated links (expected {expected_counts:?}, got {actual_counts:?})"
        )));
    }
    Ok(())
}

fn validate_link_limits(
    before: &[LinkEndpoint],
    requested: LinkEndpoint,
    source_limit: i64,
    target_limit: i64,
    is_multi_input: bool,
) -> Result<()> {
    if source_limit < 0 {
        return Err(BlError::ValueError(format!(
            "output socket reported invalid negative link limit {source_limit}"
        )));
    }
    if target_limit < 0 {
        return Err(BlError::ValueError(format!(
            "input socket reported invalid negative link limit {target_limit}"
        )));
    }

    let source_link_count = before
        .iter()
        .filter(|link| link.from == requested.from)
        .count();
    let target_link_count = before.iter().filter(|link| link.to == requested.to).count();
    let source_link_count = i64::try_from(source_link_count)
        .map_err(|_| BlError::ValueError("source link count exceeds i64".into()))?;
    let target_link_count = i64::try_from(target_link_count)
        .map_err(|_| BlError::ValueError("target link count exceeds i64".into()))?;

    if source_limit > 0 && source_link_count >= source_limit {
        return Err(BlError::ValueError(format!(
            "output socket link limit {source_limit} is full ({source_link_count} link(s))"
        )));
    }
    if target_limit > 0 && target_link_count >= target_limit {
        return Err(BlError::ValueError(format!(
            "input socket link limit {target_limit} is full ({target_link_count} link(s), multi-input: {is_multi_input})"
        )));
    }
    Ok(())
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct LinkMetadata {
    /// Writable RNA metadata. Blender 5.2 can alter these fields on an unrelated existing link
    /// while another link is inserted, so rollback must restore and read them back explicitly.
    is_valid: bool,
    is_muted: bool,
    /// Read-only/computed metadata. These values still belong to the exact link state; a mismatch
    /// means rollback cannot claim success unless Blender itself restored them.
    is_hidden: bool,
    multi_input_sort_id: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LinkSnapshot {
    pointer: u64,
    endpoint: LinkEndpoint,
    metadata: LinkMetadata,
}

fn link_metadata(link: &Bound<'_, PyAny>) -> Result<LinkMetadata> {
    let py = link.py();
    Ok(LinkMetadata {
        is_valid: link.getattr(intern!(py, "is_valid"))?.extract()?,
        is_muted: link.getattr(intern!(py, "is_muted"))?.extract()?,
        is_hidden: link.getattr(intern!(py, "is_hidden"))?.extract()?,
        multi_input_sort_id: link
            .getattr(intern!(py, "multi_input_sort_id"))?
            .extract()?,
    })
}

fn validate_existing_links(before: &[LinkSnapshot], after: &[LinkSnapshot]) -> Result<()> {
    for expected in before {
        if !after.iter().any(|actual| {
            actual.pointer == expected.pointer
                && actual.endpoint == expected.endpoint
                && actual.metadata == expected.metadata
        }) {
            return Err(BlError::ValueError(format!(
                "node link postcondition changed pre-existing link {} metadata or endpoint (expected {:?}, got {:?})",
                expected.pointer,
                expected,
                after
                    .iter()
                    .find(|actual| actual.pointer == expected.pointer)
            )));
        }
    }
    Ok(())
}

fn validate_link_creation(
    before: &[LinkSnapshot],
    after: &[LinkSnapshot],
    requested: LinkEndpoint,
    returned_pointer: u64,
) -> Result<()> {
    if before
        .iter()
        .any(|snapshot| snapshot.pointer == returned_pointer)
    {
        return Err(BlError::ValueError(format!(
            "node link factory returned pre-existing identity {returned_pointer}"
        )));
    }

    validate_existing_links(before, after)?;
    let added: Vec<&LinkSnapshot> = after
        .iter()
        .filter(|snapshot| !before.iter().any(|old| old.pointer == snapshot.pointer))
        .collect();
    if added.len() != 1 || added[0].pointer != returned_pointer || added[0].endpoint != requested {
        return Err(BlError::ValueError(format!(
            "node link factory identity mismatch (expected sole addition {returned_pointer} at {requested:?}, got {added:?})"
        )));
    }
    validate_link_set(
        &before
            .iter()
            .map(|snapshot| snapshot.endpoint)
            .collect::<Vec<_>>(),
        &after
            .iter()
            .map(|snapshot| snapshot.endpoint)
            .collect::<Vec<_>>(),
        requested,
    )
}

fn link_pointer(link: &Bound<'_, PyAny>) -> Result<u64> {
    let pointer: u64 = link
        .call_method0(intern!(link.py(), "as_pointer"))?
        .extract()?;
    Ok(pointer)
}

/// Records the exact object returned by `NodeLinks.new` before reading either fallible endpoint.
/// The rollback action is already armed at this point, so a bad endpoint readback can still remove
/// only the newly-returned link.
fn capture_returned_link(
    link: &Bound<'_, PyAny>,
    rollback_pointer: &Cell<Option<u64>>,
) -> Result<(u64, LinkEndpoint)> {
    let pointer = link_pointer(link)?;
    rollback_pointer.set(Some(pointer));
    let endpoint = link_endpoint(link)?;
    Ok((pointer, endpoint))
}

fn socket_pointer(socket: &Bound<'_, PyAny>) -> Result<u64> {
    Ok(socket
        .call_method0(intern!(socket.py(), "as_pointer"))?
        .extract()?)
}

fn link_endpoint(link: &Bound<'_, PyAny>) -> Result<LinkEndpoint> {
    let py = link.py();
    let from = link.getattr(intern!(py, "from_socket"))?;
    let to = link.getattr(intern!(py, "to_socket"))?;
    if from.is_none() || to.is_none() {
        return Err(BlError::ValueError(
            "node link has no live endpoint".to_string(),
        ));
    }
    Ok(LinkEndpoint {
        from: socket_pointer(&from)?,
        to: socket_pointer(&to)?,
    })
}

fn snapshot_links(links: &Bound<'_, PyAny>) -> Result<(Vec<LinkEndpoint>, Vec<LinkSnapshot>)> {
    let mut endpoints = Vec::new();
    let mut snapshots = Vec::new();
    for link in links.try_iter()? {
        let link = link?;
        let pointer = link_pointer(&link)?;
        let from = link.getattr(intern!(links.py(), "from_socket"))?;
        let to = link.getattr(intern!(links.py(), "to_socket"))?;
        if from.is_none() || to.is_none() {
            return Err(BlError::ValueError(
                "node link has no live endpoint".to_string(),
            ));
        }
        let endpoint = LinkEndpoint {
            from: socket_pointer(&from)?,
            to: socket_pointer(&to)?,
        };
        endpoints.push(endpoint);
        snapshots.push(LinkSnapshot {
            pointer,
            endpoint,
            metadata: link_metadata(&link)?,
        });
    }
    Ok((endpoints, snapshots))
}

fn link_rollback_partial(message: impl Into<String>) -> BlError {
    BlError::PartialMutation {
        operation: "link node sockets",
        completed_steps: 1,
        source: Box::new(BlError::ValueError(message.into())),
    }
}

fn find_link_by_pointer<'py>(
    links: &Bound<'py, PyAny>,
    expected_pointer: u64,
) -> Result<Option<Bound<'py, PyAny>>> {
    for link in links.try_iter()? {
        let link = link?;
        if link_pointer(&link)? == expected_pointer {
            return Ok(Some(link));
        }
    }
    Ok(None)
}

/// Restores every writable metadata field on each pre-existing link and verifies the computed
/// fields too. Blender 5.2 exposes `is_hidden` and `multi_input_sort_id` as read-only/computed;
/// if either changed while inserting another link, rollback must report structural partial state
/// instead of claiming that matching pointers/endpoints were enough.
fn restore_link_metadata(links: &Bound<'_, PyAny>, snapshots: &[LinkSnapshot]) -> Result<()> {
    let py = links.py();
    for expected in snapshots {
        let Some(link) = find_link_by_pointer(links, expected.pointer).map_err(|error| {
            link_rollback_partial(format!(
                "node link rollback could not reacquire link {}: {error}",
                expected.pointer
            ))
        })?
        else {
            return Err(link_rollback_partial(format!(
                "node link rollback lost pre-existing link {}",
                expected.pointer
            )));
        };
        let actual_endpoint = link_endpoint(&link).map_err(|error| {
            link_rollback_partial(format!(
                "node link rollback could not read endpoint for link {}: {error}",
                expected.pointer
            ))
        })?;
        if actual_endpoint != expected.endpoint {
            return Err(link_rollback_partial(format!(
                "node link rollback cannot restore endpoint for link {} (expected {:?}, got {:?})",
                expected.pointer, expected.endpoint, actual_endpoint
            )));
        }

        let actual = link_metadata(&link).map_err(|error| {
            link_rollback_partial(format!(
                "node link rollback could not read metadata for link {}: {error}",
                expected.pointer
            ))
        })?;

        if actual.is_valid != expected.metadata.is_valid {
            link.setattr(intern!(py, "is_valid"), expected.metadata.is_valid)
                .map_err(|error| {
                    link_rollback_partial(format!(
                        "node link rollback could not restore writable is_valid on link {}: {error}",
                        expected.pointer
                    ))
                })?;
        }
        if actual.is_muted != expected.metadata.is_muted {
            link.setattr(intern!(py, "is_muted"), expected.metadata.is_muted)
                .map_err(|error| {
                    link_rollback_partial(format!(
                        "node link rollback could not restore writable is_muted on link {}: {error}",
                        expected.pointer
                    ))
                })?;
        }

        let restored = link_metadata(&link).map_err(|error| {
            link_rollback_partial(format!(
                "node link rollback could not verify metadata for link {}: {error}",
                expected.pointer
            ))
        })?;
        if restored.is_hidden != expected.metadata.is_hidden {
            return Err(link_rollback_partial(format!(
                "node link rollback cannot restore read-only is_hidden on link {} (expected {}, got {})",
                expected.pointer, expected.metadata.is_hidden, restored.is_hidden
            )));
        }
        if restored.multi_input_sort_id != expected.metadata.multi_input_sort_id {
            return Err(link_rollback_partial(format!(
                "node link rollback cannot restore read-only multi_input_sort_id on link {} (expected {}, got {})",
                expected.pointer,
                expected.metadata.multi_input_sort_id,
                restored.multi_input_sort_id
            )));
        }
        if restored.is_valid != expected.metadata.is_valid
            || restored.is_muted != expected.metadata.is_muted
        {
            return Err(link_rollback_partial(format!(
                "node link rollback writable metadata readback mismatch for link {} (expected {:?}, got {:?})",
                expected.pointer, expected.metadata, restored
            )));
        }
    }
    Ok(())
}

/// Removes exactly the link proven to have been returned by `NodeLinks.new`. Existing link objects
/// are retained so their RNA identities survive, then all metadata is restored and compared to
/// the pre-mutation snapshot. If Blender added a collateral link or the returned identity is
/// unavailable, cleanup refuses every destructive removal and returns structural partial evidence.
fn remove_new_links(
    links: &Bound<'_, PyAny>,
    snapshots: &[LinkSnapshot],
    returned_pointer: Option<u64>,
) -> Result<()> {
    let py = links.py();
    let Some(returned_pointer) = returned_pointer else {
        return Err(link_rollback_partial(
            "node link rollback has no returned link identity; refusing uncertain removal",
        ));
    };

    verify_sole_link_addition(links, snapshots, returned_pointer)?;
    let _created = remove_returned_link(py, links, returned_pointer)?;
    restore_link_metadata(links, snapshots)?;
    verify_restored_links(links, snapshots)
}

/// Proves that only the returned link was added and that old link endpoints are intact.
fn verify_sole_link_addition(
    links: &Bound<'_, PyAny>,
    snapshots: &[LinkSnapshot],
    returned_pointer: u64,
) -> Result<()> {
    let (_, current) = snapshot_links(links).map_err(|error| {
        link_rollback_partial(format!(
            "node link rollback could not snapshot current links: {error}"
        ))
    })?;
    let existing_pointers: Vec<u64> = snapshots.iter().map(|snapshot| snapshot.pointer).collect();
    let added: Vec<&LinkSnapshot> = current
        .iter()
        .filter(|snapshot| !existing_pointers.contains(&snapshot.pointer))
        .collect();
    if added.len() != 1 || added[0].pointer != returned_pointer {
        return Err(link_rollback_partial(format!(
            "node link rollback refused uncertain/collateral removal (expected sole addition {returned_pointer}, got {added:?})"
        )));
    }
    verify_preexisting_link_endpoints(snapshots, &current)
}

/// Verifies that every pre-existing link still has its original endpoints.
fn verify_preexisting_link_endpoints(
    snapshots: &[LinkSnapshot],
    current: &[LinkSnapshot],
) -> Result<()> {
    for expected in snapshots {
        let Some(actual) = current
            .iter()
            .find(|snapshot| snapshot.pointer == expected.pointer)
        else {
            return Err(link_rollback_partial(format!(
                "node link rollback lost pre-existing link {} before removal",
                expected.pointer
            )));
        };
        if actual.endpoint != expected.endpoint {
            return Err(link_rollback_partial(format!(
                "node link rollback found changed endpoint for pre-existing link {} (expected {:?}, got {:?})",
                expected.pointer, expected.endpoint, actual.endpoint
            )));
        }
    }
    Ok(())
}

/// Reacquires and removes the link, retaining its handle through the rest of rollback.
fn remove_returned_link<'py>(
    py: Python<'py>,
    links: &Bound<'py, PyAny>,
    returned_pointer: u64,
) -> Result<Bound<'py, PyAny>> {
    let Some(created) = find_link_by_pointer(links, returned_pointer).map_err(|error| {
        link_rollback_partial(format!(
            "node link rollback could not reacquire returned link {returned_pointer}: {error}"
        ))
    })?
    else {
        return Err(link_rollback_partial(format!(
            "node link rollback could not find returned link {returned_pointer}"
        )));
    };
    let result = mesh_geometry::fenced(|| links.call_method1(intern!(py, "remove"), (&created,)));
    result.map_err(|error| {
        link_rollback_partial(format!(
            "node link rollback could not remove returned link {returned_pointer}: {error}"
        ))
    })?;
    Ok(created)
}

/// Confirms that the final link identities, endpoints, and metadata match the snapshot exactly.
fn verify_restored_links(links: &Bound<'_, PyAny>, snapshots: &[LinkSnapshot]) -> Result<()> {
    let (_, remaining) = snapshot_links(links).map_err(|error| {
        link_rollback_partial(format!(
            "node link rollback could not verify final link state: {error}"
        ))
    })?;
    if remaining != snapshots {
        return Err(link_rollback_partial(format!(
            "node link rollback did not restore exact link state (expected {snapshots:?}, got {remaining:?})"
        )));
    }
    Ok(())
}

/// Returns the raw RNA pointer of a Python Blender object via `as_pointer()`.
fn rna_as_pointer(value: &Bound<'_, PyAny>) -> Result<u64> {
    let py = value.py();
    Ok(value.call_method0(intern!(py, "as_pointer"))?.extract()?)
}

/// Checks that `socket` matches `direction` and returns its node socket collection name.
fn validate_socket_direction(
    py: Python<'_>,
    socket: &Bound<'_, PyAny>,
    direction: SocketDirection,
) -> Result<&'static str> {
    let (expect_output, expected, collection_name) = match direction {
        SocketDirection::Input => (false, "input", "inputs"),
        SocketDirection::Output => (true, "output", "outputs"),
    };
    let is_output: bool = socket.getattr(intern!(py, "is_output"))?.extract()?;
    if is_output != expect_output {
        return Err(BlError::ValueError(format!(
            "link endpoint has wrong direction (expected {expected})"
        )));
    }
    Ok(collection_name)
}

/// Resolves the owning node of `socket`, rejecting unowned endpoints.
fn require_socket_node<'py>(
    py: Python<'py>,
    socket: &Bound<'py, PyAny>,
) -> Result<Bound<'py, PyAny>> {
    let node = socket.getattr(intern!(py, "node"))?;
    if node.is_none() {
        return Err(BlError::ValueError(
            "link endpoint has no owning node".to_string(),
        ));
    }
    Ok(node)
}

/// Checks that `node`'s `id_data` session UID matches `tree`.
fn verify_node_belongs_to_tree(
    py: Python<'_>,
    tree: &Bound<'_, PyAny>,
    node: &Bound<'_, PyAny>,
) -> Result<()> {
    let tree_uid: i64 = tree.getattr(intern!(py, "session_uid"))?.extract()?;
    let owner_uid: i64 = node
        .getattr(intern!(py, "id_data"))?
        .getattr(intern!(py, "session_uid"))?
        .extract()?;
    if owner_uid != tree_uid {
        return Err(BlError::ValueError(
            "link endpoint belongs to a different node tree".to_string(),
        ));
    }
    Ok(())
}

/// Checks that `node` is present in `tree.nodes`.
fn verify_node_in_tree(
    py: Python<'_>,
    tree: &Bound<'_, PyAny>,
    node: &Bound<'_, PyAny>,
) -> Result<()> {
    let node_pointer = rna_as_pointer(node)?;
    let nodes = tree.getattr(intern!(py, "nodes"))?;
    for candidate in nodes.try_iter()? {
        if rna_as_pointer(&candidate?)? == node_pointer {
            return Ok(());
        }
    }
    Err(BlError::ValueError(
        "link endpoint node is not a member of this node tree".to_string(),
    ))
}

/// Checks that `socket` belongs to `node.<collection_name>`.
fn verify_socket_in_node(
    socket: &Bound<'_, PyAny>,
    node: &Bound<'_, PyAny>,
    collection_name: &str,
) -> Result<()> {
    let endpoint_pointer = socket_pointer(socket)?;
    let sockets = node.getattr(collection_name)?;
    for candidate in sockets.try_iter()? {
        if socket_pointer(&candidate?)? == endpoint_pointer {
            return Ok(());
        }
    }
    Err(BlError::ValueError(
        "link endpoint is not a socket of its owning node".to_string(),
    ))
}

fn validate_socket_endpoint(
    tree: &Bound<'_, PyAny>,
    socket: &NodeSocket,
    direction: SocketDirection,
) -> Result<()> {
    let py = tree.py();
    let socket = socket.bind(py);
    let collection_name = validate_socket_direction(py, socket, direction)?;
    let node = require_socket_node(py, socket)?;
    verify_node_belongs_to_tree(py, tree, &node)?;
    verify_node_in_tree(py, tree, &node)?;
    verify_socket_in_node(socket, &node, collection_name)
}

fn socket_rna_identifier(socket: &Bound<'_, PyAny>) -> Result<String> {
    let py = socket.py();
    Ok(socket
        .getattr(intern!(py, "bl_rna"))?
        .getattr(intern!(py, "identifier"))?
        .extract()?)
}

fn socket_node_pointer(socket: &Bound<'_, PyAny>) -> Result<u64> {
    let py = socket.py();
    let node = socket.getattr(intern!(py, "node"))?;
    if node.is_none() {
        return Err(BlError::ValueError(
            "link endpoint has no owning node".to_string(),
        ));
    }
    Ok(node.call_method0(intern!(py, "as_pointer"))?.extract()?)
}

/// Checks a link's resolved endpoints against the sockets requested by the caller.
///
/// Ordinary endpoints must retain their exact RNA pointers. A bake node's virtual extension
/// endpoint is replaced by a concrete socket as part of `NodeLinks.new`; in that case the
/// resolved endpoint must belong to the same node, have the requested direction, and no longer be
/// virtual. Item-backed dynamic nodes never reach this path because `reject_virtual_socket`
/// rejects their virtual endpoints before dispatch.
fn link_endpoints_match_request(
    link: &Bound<'_, PyAny>,
    requested_from: &Bound<'_, PyAny>,
    requested_to: &Bound<'_, PyAny>,
    requested: LinkEndpoint,
    actual: LinkEndpoint,
) -> Result<bool> {
    let py = link.py();
    let actual_from = link.getattr(intern!(py, "from_socket"))?;
    let actual_to = link.getattr(intern!(py, "to_socket"))?;
    if actual_from.is_none() || actual_to.is_none() {
        return Ok(false);
    }

    let matches_endpoint = |requested_socket: &Bound<'_, PyAny>,
                            actual_socket: &Bound<'_, PyAny>,
                            requested_pointer: u64,
                            actual_pointer: u64,
                            expect_output: bool|
     -> Result<bool> {
        let requested_identifier = socket_rna_identifier(requested_socket)?;
        if requested_identifier != "NodeSocketVirtual" {
            return Ok(requested_pointer == actual_pointer);
        }

        let actual_identifier = socket_rna_identifier(actual_socket)?;
        if actual_identifier == "NodeSocketVirtual" {
            return Ok(false);
        }
        let actual_is_output: bool = actual_socket.getattr(intern!(py, "is_output"))?.extract()?;
        if actual_is_output != expect_output {
            return Ok(false);
        }
        Ok(socket_node_pointer(requested_socket)? == socket_node_pointer(actual_socket)?)
    };

    Ok(matches_endpoint(
        requested_from,
        &actual_from,
        requested.from,
        actual.from,
        true,
    )? && matches_endpoint(requested_to, &actual_to, requested.to, actual.to, false)?)
}

fn reject_virtual_socket(socket: &Bound<'_, PyAny>, role: &str) -> Result<()> {
    let py = socket.py();
    let identifier = socket_rna_identifier(socket)?;
    if identifier == "NodeSocketVirtual" {
        // GeometryNodeBake exposes only a virtual extension socket before its first link. Blender
        // resolves that endpoint to a concrete geometry socket when `handle_dynamic_sockets=true`.
        // Every other virtual endpoint belongs to an item-backed or otherwise unsupported dynamic
        // family; reject it before a call that could mutate hidden graph state. A socket without an
        // owning node is not a bake endpoint, but a Python error while inspecting the owner is
        // propagated rather than reported as an unsupported socket.
        let node = socket.getattr(intern!(py, "node"))?;
        let allows_dynamic_bake = !node.is_none()
            && node
                .getattr(intern!(py, "bl_rna"))?
                .getattr(intern!(py, "identifier"))?
                .extract::<String>()?
                == "GeometryNodeBake";
        if !allows_dynamic_bake {
            return Err(BlError::ValueError(format!(
                "node link {role} endpoint is a virtual socket; dynamic socket creation is not supported"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::BlenderSession;
    use crate::utils::{test_child, test_tracing};
    use pyo3::exceptions::PyRuntimeError;
    use pyo3::types::PyTupleMethods;
    use std::cell::RefCell;
    use std::result;

    #[test]
    fn link_set_oracle_rejects_unrelated_collateral() {
        let before = [
            LinkEndpoint { from: 1, to: 10 },
            LinkEndpoint { from: 2, to: 20 },
        ];
        let requested = LinkEndpoint { from: 3, to: 30 };
        let after = [LinkEndpoint { from: 1, to: 10 }, requested];
        assert!(
            validate_link_set(&before, &after, requested).is_err(),
            "link set rejects a competing target link"
        );
    }

    #[test]
    fn link_set_oracle_rejects_limit_replacement() {
        let before = [
            LinkEndpoint { from: 1, to: 10 },
            LinkEndpoint { from: 2, to: 20 },
        ];
        let requested = LinkEndpoint { from: 3, to: 20 };
        let after = [LinkEndpoint { from: 1, to: 10 }, requested];
        assert!(
            validate_link_set(&before, &after, requested).is_err(),
            "link set rejects replacement of a full target link"
        );
    }

    #[test]
    fn link_set_oracle_accepts_idempotent_existing_link() {
        let requested = LinkEndpoint { from: 3, to: 30 };
        let before = [LinkEndpoint { from: 1, to: 10 }, requested];
        validate_link_set(&before, &before, requested)
            .expect("Blender does not duplicate an existing link");
    }

    #[test]
    fn link_creation_oracle_requires_one_returned_identity_and_no_collateral() {
        let existing = LinkSnapshot {
            pointer: 11,
            endpoint: LinkEndpoint { from: 1, to: 10 },
            metadata: LinkMetadata::default(),
        };
        let requested = LinkEndpoint { from: 3, to: 30 };
        let created = LinkSnapshot {
            pointer: 33,
            endpoint: requested,
            metadata: LinkMetadata::default(),
        };
        let before = [existing.clone()];
        let after = [existing.clone(), created.clone()];
        validate_link_creation(&before, &after, requested, created.pointer)
            .expect("the returned link is the sole addition");

        // A substituted pre-existing return, an extra link, and a removed old link are all
        // ownership/postcondition failures.
        assert!(
            validate_link_creation(&before, &after, requested, existing.pointer).is_err(),
            "link creation rejects a pre-existing returned identity"
        );
        let collateral = LinkSnapshot {
            pointer: 44,
            endpoint: LinkEndpoint { from: 4, to: 40 },
            metadata: LinkMetadata::default(),
        };
        assert!(
            validate_link_creation(
                &before,
                &[existing.clone(), created.clone(), collateral],
                requested,
                created.pointer
            )
            .is_err(),
            "link creation rejects a collateral addition"
        );
        assert!(
            validate_link_creation(&before, &[created], requested, 33).is_err(),
            "link creation rejects removal of an existing link"
        );
    }

    #[test]
    fn failed_endpoint_readback_removes_the_exact_returned_link() -> Result<()> {
        use pyo3::types::PyDict;
        use std::ffi::CString;

        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let globals = PyDict::new(py);
            let code = CString::new(
                r"class FakeSocket:
    def __init__(self, pointer):
        self.pointer = pointer
    def as_pointer(self):
        return self.pointer

class FakeLink:
    def __init__(self, pointer, source, target, fail_source_once=False):
        self.pointer = pointer
        self.source = source
        self.target = target
        self.fail_source_once = fail_source_once
        self.is_valid = True
        self.is_muted = False
        self.is_hidden = False
        self.multi_input_sort_id = 0
    @property
    def from_socket(self):
        if self.fail_source_once:
            self.fail_source_once = False
            raise RuntimeError('injected endpoint readback failure')
        return self.source
    @property
    def to_socket(self):
        return self.target
    def as_pointer(self):
        return self.pointer

class FakeLinks(list):
    def new(self):
        self.created = FakeLink(33, FakeSocket(3), FakeSocket(30), True)
        self.append(self.created)
        return self.created
    def remove(self, link):
        super().remove(link)

links = FakeLinks([FakeLink(11, FakeSocket(1), FakeSocket(10))])
",
            )
            .expect("fake link source has no interior NUL");
            py.run(code.as_c_str(), Some(&globals), None)?;
            let links = globals
                .get_item("links")?
                .ok_or_else(|| BlError::ValueError("fake links were not created".into()))?;
            let (before, snapshots) = snapshot_links(&links)?;
            assert_eq!(before.len(), 1);

            let rollback_links = links.clone();
            let rollback_snapshots = snapshots.clone();
            let rollback_pointer = Cell::new(None);
            let result = transaction::run("link node sockets", |runner| {
                let rollback_pointer_for_cleanup = &rollback_pointer;
                runner.register_rollback(move || {
                    remove_new_links(
                        &rollback_links,
                        &rollback_snapshots,
                        rollback_pointer_for_cleanup.get(),
                    )
                });
                let link = runner
                    .irreversible_step(|| Ok(links.call_method0(intern!(py, "new"))?.unbind()))?;
                runner.non_restorable_step(|| {
                    capture_returned_link(link.bind(py), &rollback_pointer)
                })?;
                Ok(())
            });

            assert!(
                matches!(
                    result,
                    Err(BlError::PartialMutation {
                        operation: "link node sockets",
                        completed_steps: 1,
                        ..
                    })
                ),
                "endpoint readback failure reports partial mutation"
            );
            assert_eq!(links.len()?, 1, "only the pre-existing link remains");
            let (_, remaining) = snapshot_links(&links)?;
            assert_eq!(remaining, snapshots);
            Ok(())
        })
    }

    #[test]
    fn link_creation_oracle_rejects_preexisting_metadata_changes() {
        let before = [LinkSnapshot {
            pointer: 11,
            endpoint: LinkEndpoint { from: 1, to: 10 },
            metadata: LinkMetadata {
                is_valid: false,
                is_muted: true,
                is_hidden: false,
                multi_input_sort_id: 7,
            },
        }];
        let created = LinkSnapshot {
            pointer: 33,
            endpoint: LinkEndpoint { from: 3, to: 30 },
            metadata: LinkMetadata::default(),
        };
        let mut changed = before[0].clone();
        changed.metadata.is_valid = true;
        changed.metadata.is_muted = false;
        assert!(
            validate_link_creation(
                &before,
                &[changed, created],
                LinkEndpoint { from: 3, to: 30 },
                33
            )
            .is_err(),
            "link creation rejects metadata changes to existing links"
        );
    }

    #[test]
    fn node_creation_oracle_requires_one_returned_addition_and_no_removals() {
        validate_node_creation(&[1, 2], &[1, 2, 3], 3).expect("one returned node was added");
        // A factory that returns an existing node while adding a different one is substitution,
        // not ownership of the new node.
        assert!(
            validate_node_creation(&[1, 2], &[1, 2, 3], 1).is_err(),
            "node creation rejects a pre-existing returned identity"
        );
        // A collateral addition must not be hidden by the requested node's presence.
        assert!(
            validate_node_creation(&[1, 2], &[1, 2, 3, 4], 3).is_err(),
            "node creation rejects a collateral addition"
        );
        // A collateral removal must be rejected even when the returned node is present.
        assert!(
            validate_node_creation(&[1, 2], &[1, 3], 3).is_err(),
            "node creation rejects removal of an existing identity"
        );
        assert!(
            validate_node_creation(&[1, 2], &[1, 2, 4], 3).is_err(),
            "node creation rejects a missing returned identity"
        );
        assert!(
            validate_node_creation(&[1, 2], &[1, 2], 2).is_err(),
            "node creation rejects a returned identity absent from the collection"
        );
    }

    #[test]
    fn node_creation_delta_matches_greedy_reference_for_duplicate_lists() {
        fn reference(
            before: &[u64],
            after: &[u64],
            returned_pointer: u64,
        ) -> result::Result<(), String> {
            if before.contains(&returned_pointer) {
                return Err(format!(
                    "node factory returned pre-existing identity {returned_pointer}"
                ));
            }

            let mut remaining = before.to_vec();
            let mut added = Vec::new();
            for pointer in after {
                if let Some(index) = remaining.iter().position(|candidate| candidate == pointer) {
                    remaining.remove(index);
                } else {
                    added.push(*pointer);
                }
            }
            if !remaining.is_empty() {
                return Err(format!(
                    "node factory removed pre-existing identities {remaining:?}"
                ));
            }
            if added.len() != 1 || added[0] != returned_pointer {
                return Err(format!(
                    "node factory identity mismatch (expected sole addition {returned_pointer}, got {added:?})"
                ));
            }
            Ok(())
        }

        fn lists(max_len: usize) -> Vec<Vec<u64>> {
            let mut result = vec![Vec::new()];
            let mut frontier = vec![Vec::new()];
            for _ in 0..max_len {
                let mut next_frontier = Vec::new();
                for list in frontier {
                    for pointer in 1..=3 {
                        let mut next = list.clone();
                        next.push(pointer);
                        result.push(next.clone());
                        next_frontier.push(next);
                    }
                }
                frontier = next_frontier;
            }
            result
        }

        let lists = lists(4);
        for before in &lists {
            for after in &lists {
                for returned_pointer in 1..=4 {
                    let expected = reference(before, after, returned_pointer);
                    let actual =
                        validate_node_creation(before, after, returned_pointer).map_err(|error| {
                            match error {
                                BlError::ValueError(message) => message,
                                other => panic!("unexpected validation error: {other:?}"),
                            }
                        });
                    assert_eq!(
                        actual, expected,
                        "before={before:?}, after={after:?}, returned={returned_pointer}"
                    );
                }
            }
        }

        assert_eq!(
            reference(&[1, 2, 1], &[1], 3),
            Err("node factory removed pre-existing identities [2, 1]".into())
        );
    }

    #[test]
    fn tree_identity_oracle_is_set_exact_not_name_or_order_based() {
        let before = [(1, 10), (2, 20)];
        assert!(
            same_tree_identities(&before, &[(2, 20), (1, 10)]),
            "tree identity comparison ignores collection order"
        );
        assert!(
            !same_tree_identities(&before, &[(1, 10), (3, 30)]),
            "tree identity comparison detects a replaced identity"
        );
        assert!(
            !same_tree_identities(&before, &[(1, 10), (2, 20), (4, 40)]),
            "tree identity comparison detects an added identity"
        );
    }

    #[test]
    fn tree_creation_oracle_requires_one_returned_identity_and_no_removals() -> Result<()> {
        use pyo3::types::PyDict;
        use std::ffi::CString;

        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let globals = PyDict::new(py);
            let code = CString::new(
                r"from types import SimpleNamespace
class FakeTree:
    def __init__(self, pointer, session_uid, identifier):
        self.pointer = pointer
        self.session_uid = session_uid
        self.bl_rna = SimpleNamespace(identifier=identifier)
    def as_pointer(self):
        return self.pointer
existing = FakeTree(1, 10, 'GeometryNodeTree')
created = FakeTree(2, 20, 'GeometryNodeTree')
extra = FakeTree(3, 30, 'GeometryNodeTree')
wrong = FakeTree(4, 40, 'ShaderNodeTree')
valid = [existing, created]
substitution = [existing, created]
addition = [existing, created, extra]
removal = [created]
",
            )
            .expect("fake tree source has no interior NUL");
            py.run(code.as_c_str(), Some(&globals), None)?;

            let existing = globals
                .get_item("existing")?
                .ok_or_else(|| BlError::ValueError("existing tree was not created".into()))?;
            let created = globals
                .get_item("created")?
                .ok_or_else(|| BlError::ValueError("created tree was not created".into()))?;
            let wrong = globals
                .get_item("wrong")?
                .ok_or_else(|| BlError::ValueError("wrong tree was not created".into()))?;
            let valid = globals
                .get_item("valid")?
                .ok_or_else(|| BlError::ValueError("valid tree list was not created".into()))?;
            let substitution = globals
                .get_item("substitution")?
                .ok_or_else(|| BlError::ValueError("substitution list was not created".into()))?;
            let addition = globals
                .get_item("addition")?
                .ok_or_else(|| BlError::ValueError("addition list was not created".into()))?;
            let removal = globals
                .get_item("removal")?
                .ok_or_else(|| BlError::ValueError("removal list was not created".into()))?;

            validate_tree_creation(&valid, &created, "GeometryNodeTree", &[(1, 10)])
                .expect("the returned tree is the sole collection addition");
            assert!(
                validate_tree_creation(&substitution, &existing, "GeometryNodeTree", &[(1, 10)])
                    .is_err(),
                "tree creation rejects a pre-existing returned identity"
            );
            assert!(
                validate_tree_creation(&addition, &created, "GeometryNodeTree", &[(1, 10)])
                    .is_err(),
                "tree creation rejects a collateral addition"
            );
            assert!(
                validate_tree_creation(&removal, &created, "GeometryNodeTree", &[(1, 10)]).is_err(),
                "tree creation rejects removal of an existing identity"
            );
            assert!(
                validate_tree_creation(&valid, &wrong, "GeometryNodeTree", &[(1, 10)]).is_err(),
                "tree creation rejects a returned tree with the wrong RNA type"
            );

            let created_owned = created.clone().unbind();
            assert!(
                remove_created_tree(&addition, &created_owned, &[(1, 10)]).is_err(),
                "tree cleanup refuses uncertain collateral"
            );
            assert_eq!(
                addition.len()?,
                3,
                "uncertain collateral must not be guessed away"
            );
            remove_created_tree(&valid, &created_owned, &[(1, 10)])?;
            assert_eq!(valid.len()?, 1, "proven-owned tree is removed exactly once");
            Ok(())
        })
    }

    #[test]
    fn tree_rna_validation_failure_removes_the_proven_new_tree() -> Result<()> {
        use pyo3::types::PyDict;
        use std::ffi::CString;

        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let globals = PyDict::new(py);
            let code = CString::new(
                r"from types import SimpleNamespace

class FakeTree:
    def __init__(self, pointer, session_uid, identifier):
        self.pointer = pointer
        self.session_uid = session_uid
        self.bl_rna = SimpleNamespace(identifier=identifier)
    def as_pointer(self):
        return self.pointer

class FakeGroups:
    def __init__(self):
        self.items = [FakeTree(1, 10, 'GeometryNodeTree')]
    def __iter__(self):
        return iter(self.items)
    def __len__(self):
        return len(self.items)
    def new(self, name, identifier):
        created = FakeTree(2, 20, 'WrongNodeTree')
        self.items.append(created)
        return created
    def remove(self, tree):
        self.items.remove(tree)

groups = FakeGroups()
",
            )
            .expect("fake node-group source has no interior NUL");
            py.run(code.as_c_str(), Some(&globals), None)?;
            let groups = globals
                .get_item("groups")?
                .ok_or_else(|| BlError::ValueError("fake groups were not created".into()))?;
            let before = tree_collection_identities(&groups)?;
            let result = transaction::run("create node tree", |runner| {
                let created = runner.irreversible_step(|| {
                    Ok(groups
                        .call_method1(intern!(py, "new"), ("new-group", "GeometryNodeTree"))?
                        .unbind())
                })?;
                // The raw identity is already in the collection; arm exact cleanup before the
                // deliberately failing RNA witness check.
                let rollback_groups = groups.clone();
                let rollback_created = created.clone_ref(py);
                let rollback_expected = before.clone();
                runner.register_rollback(move || {
                    remove_created_tree(&rollback_groups, &rollback_created, &rollback_expected)
                });
                runner.non_restorable_step(|| {
                    validate_tree_creation(&groups, created.bind(py), "GeometryNodeTree", &before)
                })?;
                Ok(())
            });
            assert!(
                matches!(
                    result,
                    Err(BlError::PartialMutation {
                        operation: "create node tree",
                        completed_steps: 1,
                        source,
                    }) if matches!(&*source, BlError::TypeError(message)
                        if message.contains("WrongNodeTree"))
                ),
                "tree RNA validation failure reports partial mutation"
            );
            assert_eq!(
                groups.len()?,
                1,
                "RNA validation failure must remove the new tree"
            );
            Ok(())
        })
    }

    #[test]
    fn link_limit_preflight_covers_source_and_target() {
        let requested = LinkEndpoint { from: 3, to: 30 };
        let before = [
            LinkEndpoint { from: 3, to: 10 },
            LinkEndpoint { from: 1, to: 30 },
        ];

        let source_error = validate_link_limits(&before, requested, 1, 0, false)
            .expect_err("a full output limit must reject before links.new");
        assert!(
            source_error
                .to_string()
                .contains("output socket link limit"),
            "full output limit reports the source socket"
        );

        let target_error = validate_link_limits(&before, requested, 0, 1, false)
            .expect_err("a full input limit must reject before links.new");
        assert!(
            target_error.to_string().contains("input socket link limit"),
            "full input limit reports the target socket"
        );

        validate_link_limits(&before, requested, 0, 0, true)
            .expect("zero means unlimited on both endpoints");
    }

    #[test]
    fn virtual_socket_endpoint_is_rejected_before_link_mutation() -> Result<()> {
        use pyo3::types::PyDict;
        use std::ffi::CString;

        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let globals = PyDict::new(py);
            let code = CString::new(
                "from types import SimpleNamespace\n\
                 def socket(identifier, node):\n    return SimpleNamespace(bl_rna=SimpleNamespace(identifier=identifier), node=node)\n\
                 def node(identifier):\n    return SimpleNamespace(bl_rna=SimpleNamespace(identifier=identifier))\n\
                 class BrokenNode:\n    @property\n    def bl_rna(self):\n        raise RuntimeError('blr-b134-node-inspection-failed')\n\
                 virtual = socket('NodeSocketVirtual', node('GeometryNodeRepeatInput'))\n\
                 orphan = socket('NodeSocketVirtual', None)\n\
                 bake = socket('NodeSocketVirtual', node('GeometryNodeBake'))\n\
                 broken = socket('NodeSocketVirtual', BrokenNode())\n\
                 ordinary = SimpleNamespace(bl_rna=SimpleNamespace(identifier='NodeSocketFloat'))\n",
            )
            .expect("fake socket source has no interior NUL");
            py.run(code.as_c_str(), Some(&globals), None)?;
            let fake = |name: &str| {
                globals
                    .get_item(name)?
                    .ok_or_else(|| BlError::ValueError(format!("{name} socket was not created")))
            };
            for name in ["virtual", "orphan"] {
                assert!(
                    matches!(
                        reject_virtual_socket(&fake(name)?, "source"),
                        Err(BlError::ValueError(message)) if message.contains("virtual socket")
                    ),
                    "{name} virtual endpoint must be rejected as unsupported"
                );
            }
            reject_virtual_socket(&fake("bake")?, "source")?;
            reject_virtual_socket(&fake("ordinary")?, "source")?;
            assert!(
                matches!(
                    reject_virtual_socket(&fake("broken")?, "source"),
                    Err(BlError::PyError(error))
                        if error.to_string().contains("blr-b134-node-inspection-failed")
                ),
                "a Python error while inspecting the owning node must propagate"
            );
            Ok(())
        })
    }

    #[test]
    fn node_removal_oracle_requires_target_absence_and_preserves_other_identities() {
        validate_node_removal(&[1, 2, 3], &[1, 3], 2).expect("only the target was removed");
        assert!(
            validate_node_removal(&[1, 2, 3], &[1, 2, 3], 2).is_err(),
            "node removal rejects a target that remains present"
        );
        assert!(
            validate_node_removal(&[1, 2, 3], &[1], 2).is_err(),
            "node removal rejects collateral identity loss"
        );
    }

    #[derive(Debug, Default, PartialEq, Eq)]
    struct FakeLinks {
        links: Vec<LinkEndpoint>,
        step: usize,
        fail_at: usize,
    }

    fn fake_link_step(state: &mut FakeLinks, endpoint: Option<LinkEndpoint>) -> Result<()> {
        let step = state.step;
        state.step += 1;
        if let Some(endpoint) = endpoint {
            state.links.push(endpoint);
        }
        if step == state.fail_at {
            Err(BlError::ValueError(format!("fake link step {step} failed")))
        } else {
            Ok(())
        }
    }

    #[test]
    fn link_transaction_failure_at_each_step_is_partial_or_exactly_restored() {
        let requested = LinkEndpoint { from: 3, to: 30 };
        for fail_at in 0..2 {
            let state = RefCell::new(FakeLinks {
                links: vec![LinkEndpoint { from: 1, to: 10 }],
                fail_at,
                ..FakeLinks::default()
            });
            let before = state.borrow().links.clone();
            let result = transaction::run("fake node links", |runner| {
                runner.irreversible_step(|| {
                    fake_link_step(&mut state.borrow_mut(), Some(requested))
                })?;
                let rollback_links = before.clone();
                runner.register_rollback(|| {
                    state.borrow_mut().links = rollback_links;
                    Ok(())
                });
                runner.non_restorable_step(|| fake_link_step(&mut state.borrow_mut(), None))?;
                Ok(())
            });

            let error = result.expect_err("failure must fail");
            assert!(
                matches!(error, BlError::PartialMutation { .. }),
                "link transaction failure reports partial mutation"
            );
            if fail_at == 1 {
                assert_eq!(state.borrow().links, before);
            } else {
                assert_eq!(state.borrow().links, [before[0], requested]);
            }
        }
    }

    #[test]
    fn link_rollback_requires_exact_returned_identity_and_restores_metadata() -> Result<()> {
        use pyo3::types::PyDict;
        use std::ffi::CString;

        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let globals = PyDict::new(py);
            let source = CString::new(
                r"class FakeSocket:
    def __init__(self, pointer): self.pointer = pointer
    def as_pointer(self): return self.pointer

class FakeLink:
    def __init__(self, pointer, from_pointer, to_pointer):
        self.pointer = pointer
        self.from_socket = FakeSocket(from_pointer)
        self.to_socket = FakeSocket(to_pointer)
        self.is_valid = False
        self.is_muted = True
        self.is_hidden = False
        self.multi_input_sort_id = 7
    def as_pointer(self): return self.pointer

class FakeLinks:
    def __init__(self, items): self.items = items
    def __iter__(self): return iter(self.items)
    def remove(self, link): self.items.remove(link)

existing = FakeLink(11, 1, 10)
returned = FakeLink(33, 3, 30)
collateral = FakeLink(44, 4, 40)
links = FakeLinks([existing, returned, collateral])
",
            )
            .expect("fake link source has no interior NUL");
            py.run(source.as_c_str(), Some(&globals), None)?;
            let links = globals
                .get_item("links")?
                .ok_or_else(|| BlError::ValueError("fake links were not created".into()))?;
            let before = [LinkSnapshot {
                pointer: 11,
                endpoint: LinkEndpoint { from: 1, to: 10 },
                metadata: LinkMetadata {
                    is_valid: false,
                    is_muted: true,
                    is_hidden: false,
                    multi_input_sort_id: 7,
                },
            }];

            // A failed postcondition must not delete an unowned collateral link merely because it
            // is absent from the pre-snapshot. Exact cleanup refuses every removal instead.
            let collateral_result = remove_new_links(&links, &before, Some(33));
            assert!(
                matches!(
                    collateral_result,
                    Err(BlError::PartialMutation {
                        operation: "link node sockets",
                        source,
                        ..
                    }) if matches!(&*source, BlError::ValueError(message)
                        if message.contains("collateral"))
                ),
                "link rollback refuses to remove links with collateral changes"
            );
            assert_eq!(links.getattr(intern!(py, "items"))?.len()?, 3);

            // Once the collateral object is removed by the test fixture, rollback removes only
            // the exact returned link and restores writable metadata on the pre-existing link.
            links
                .getattr(intern!(py, "items"))?
                .call_method0(intern!(py, "pop"))?;
            let existing = links.getattr(intern!(py, "items"))?.get_item(0)?;
            existing.setattr(intern!(py, "is_valid"), true)?;
            existing.setattr(intern!(py, "is_muted"), false)?;
            let restored = remove_new_links(&links, &before, Some(33));
            restored.expect("exact link rollback should restore writable metadata");
            assert_eq!(links.getattr(intern!(py, "items"))?.len()?, 1);
            let existing = links.getattr(intern!(py, "items"))?.get_item(0)?;
            assert!(
                !existing
                    .getattr(intern!(py, "is_valid"))?
                    .extract::<bool>()?,
                "link rollback restores the existing validity flag"
            );
            assert!(
                existing
                    .getattr(intern!(py, "is_muted"))?
                    .extract::<bool>()?,
                "link rollback restores the existing muted flag"
            );
            Ok(())
        })
    }

    #[test]
    fn node_membership_matches_by_identity_anywhere_in_the_tree() -> Result<()> {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| {
            let globals = PyDict::new(py);
            py.run(
                c"class Node:
    def __init__(self, pointer):
        self.pointer = pointer
    def as_pointer(self):
        return self.pointer
class Tree:
    def __init__(self, nodes):
        self.nodes = nodes
",
                Some(&globals),
                None,
            )?;
            let node_class = globals
                .get_item("Node")?
                .expect("the fake Node class is defined");
            let tree_class = globals
                .get_item("Tree")?
                .expect("the fake Tree class is defined");
            let node = |pointer: u64| node_class.call1((pointer,));
            let tree = tree_class.call1((vec![node(1)?, node(2)?, node(3)?],))?;
            for member in [1, 2, 3] {
                verify_node_in_tree(py, &tree, &node(member)?)
                    .expect("a member is accepted wherever it sits in tree.nodes");
            }
            let foreign = verify_node_in_tree(py, &tree, &node(9)?);
            assert!(
                matches!(
                    &foreign,
                    Err(BlError::ValueError(message))
                        if message == "link endpoint node is not a member of this node tree"
                ),
                "a node outside the tree must be rejected although others are present: {foreign:?}"
            );
            let single = tree_class.call1((vec![node(7)?],))?;
            verify_node_in_tree(py, &single, &node(7)?)
                .expect("the only node of a tree is a member");
            Ok(())
        })
    }

    #[test]
    fn link_rollback_refuses_missing_identity_and_changed_preexisting_endpoints() -> Result<()> {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| {
            let globals = PyDict::new(py);
            py.run(
                c"from types import SimpleNamespace as Namespace
def link(pointer, from_pointer):
    return Namespace(as_pointer=lambda: pointer,
                     from_socket=Namespace(as_pointer=lambda: from_pointer),
                     to_socket=Namespace(as_pointer=lambda: 10),
                     is_valid=True, is_muted=False, is_hidden=False, multi_input_sort_id=0)
class Links(list):
    removals = 0
    def remove(self, link):
        self.removals += 1
        super().remove(link)
before = Links([link(11, 1)])
unchanged = Links([before[0], link(33, 3)])
missing = Links([unchanged[1]])
changed = Links([link(11, 2), unchanged[1]])
",
                Some(&globals),
                None,
            )?;
            let (_, before) = snapshot_links(&py.eval(c"before", Some(&globals), None)?)?;
            for (expression, returned, expected) in [
                (c"unchanged", None, "has no returned link identity"),
                (c"missing", Some(33), "lost pre-existing link 11"),
                (
                    c"changed",
                    Some(33),
                    "changed endpoint for pre-existing link 11",
                ),
            ] {
                let links = py.eval(expression, Some(&globals), None)?;
                let (_, attempted_state) = snapshot_links(&links)?;
                let result = remove_new_links(&links, &before, returned);
                assert!(
                    matches!(&result, Err(BlError::PartialMutation {
                        operation: "link node sockets", completed_steps: 1, source,
                    }) if matches!(&**source, BlError::ValueError(message) if message.contains(expected))),
                    "link rollback must report {expected:?}, got {result:?}"
                );
                assert_eq!(
                    links.getattr("removals")?.extract::<usize>()?,
                    0,
                    "{expected}"
                );
                assert_eq!(snapshot_links(&links)?.1, attempted_state, "{expected}");
            }
            Ok(())
        })
    }

    #[test]
    fn link_rollback_reports_read_only_metadata_mismatch() -> Result<()> {
        use pyo3::types::PyDict;
        use std::ffi::CString;

        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let globals = PyDict::new(py);
            let source = CString::new(
                r"class FakeSocket:
    def __init__(self, pointer): self.pointer = pointer
    def as_pointer(self): return self.pointer

class FakeLink:
    def __init__(self, pointer, from_pointer, to_pointer, hidden):
        self.pointer = pointer
        self.from_socket = FakeSocket(from_pointer)
        self.to_socket = FakeSocket(to_pointer)
        self.is_valid = False
        self.is_muted = True
        self.is_hidden = hidden
        self.multi_input_sort_id = 7
    def as_pointer(self): return self.pointer

class FakeLinks:
    def __init__(self, items): self.items = items
    def __iter__(self): return iter(self.items)
    def remove(self, link): self.items.remove(link)

links = FakeLinks([FakeLink(11, 1, 10, True), FakeLink(33, 3, 30, False)])
",
            )
            .expect("fake read-only source has no interior NUL");
            py.run(source.as_c_str(), Some(&globals), None)?;
            let links = globals
                .get_item("links")?
                .ok_or_else(|| BlError::ValueError("fake links were not created".into()))?;
            let before = [LinkSnapshot {
                pointer: 11,
                endpoint: LinkEndpoint { from: 1, to: 10 },
                metadata: LinkMetadata {
                    is_valid: false,
                    is_muted: true,
                    is_hidden: false,
                    multi_input_sort_id: 7,
                },
            }];
            let result = remove_new_links(&links, &before, Some(33));
            assert!(
                matches!(
                    result,
                    Err(BlError::PartialMutation {
                        operation: "link node sockets",
                        source,
                        ..
                    }) if matches!(&*source, BlError::ValueError(message)
                        if message.contains("read-only is_hidden"))
                ),
                "read-only metadata mismatch reports partial mutation"
            );
            // The exact new link was removed, but the impossible computed-field restore remains a
            // truthful structural partial result rather than an exact-success claim.
            assert_eq!(links.getattr(intern!(py, "items"))?.len()?, 1);
            Ok(())
        })
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "the fake bpy module and its extraction-failure assertions form one scenario"
    )]
    fn raw_node_is_removed_when_post_insertion_extraction_fails() {
        use pyo3::types::PyDict;
        use std::ffi::CString;

        if test_child::run_if_parent(
            "types::nodes::tree::tests::raw_node_is_removed_when_post_insertion_extraction_fails",
        ) {
            return;
        }

        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let globals = PyDict::new(py);
            let code = CString::new(
r"from types import SimpleNamespace
import sys, types

# Generated extraction imports bpy.types before checking isinstance. Keep this host fixture
# independent of any real Blender installation; the child owns these temporary modules.
fake_bpy = types.ModuleType('bpy')
fake_types = types.ModuleType('bpy.types')
fake_types.Node = type('Node', (), {})
fake_bpy.types = fake_types
# Rollback retires node-item generations, which needs an active document epoch.
fake_bpy.app = SimpleNamespace(version=(5, 3, 0))
fake_bpy.app.handlers = SimpleNamespace(load_pre=[], load_post=[], load_post_fail=[])
def persistent(callback):
    callback._bpy_persistent = None
    return callback
fake_bpy.app.handlers.persistent = persistent
fake_bpy.data = SimpleNamespace()
fake_bpy.ops = SimpleNamespace(wm=SimpleNamespace())
sys.modules['bpy'] = fake_bpy
sys.modules['bpy.types'] = fake_types

class FakeNode:
    def __init__(self, tree, name, pointer):
        self.id_data = tree
        self.name = name
        self.pointer = pointer
        self.bl_rna = SimpleNamespace(identifier='FakeNode')
    def as_pointer(self):
        return self.pointer

class FakeNodes:
    def __init__(self, tree):
        self.tree = tree
        self.items = [FakeNode(tree, 'existing', 1)]
        self.events = []
        self.fail_remove = False
        self.remove_mode = 'normal'
        self.next_pointer = 2
    def __iter__(self):
        return iter(self.items)
    def __len__(self):
        return len(self.items)
    def new(self, name):
        node = FakeNode(self.tree, name, self.next_pointer)
        self.next_pointer += 1
        self.items.append(node)
        return node
    def remove(self, node):
        self.events.append('remove:' + node.name)
        if self.fail_remove:
            raise RuntimeError('node cleanup failed')
        if self.remove_mode == 'noop':
            return
        if self.remove_mode == 'collateral':
            self.items = [item for item in self.items if item is not node and item.name != 'existing']
            return
        self.items.remove(node)

class FakeTree:
    def __init__(self):
        self.session_uid = 7
        self.nodes = FakeNodes(self)

tree = FakeTree()
",
            )
            .expect("fake node source has no interior NUL");
            py.run(code.as_c_str(), Some(&globals), None)?;
            let _session = BlenderSession::from_attached(py)?;
            let tree = globals
                .get_item("tree")?
                .ok_or_else(|| BlError::ValueError("fake tree was not created".to_owned()))?;
            let result = transaction::run("add node", |runner| {
                let rollback_expected = node_collection_pointers(&tree)?;
                let raw = runner.irreversible_dispatch(|| add_node_raw(&tree, "FakeNode"))?;
                let rollback_tree = tree.clone().unbind();
                let rollback_node = raw.clone_ref(py);
                runner.register_rollback(move || {
                    remove_node_raw(
                        rollback_tree.bind(py),
                        &rollback_node,
                        &rollback_expected,
                    )
                });
                // This is the same generated-wrapper extraction performed by `add_node<T>`, but
                // the fake Python object intentionally cannot become a generated Node.
                runner.non_restorable_step(|| Ok(raw.bind(py).extract::<Node>()?))
            });
            assert!(matches!(
                result,
                Err(BlError::PartialMutation {
                    operation: "add node",
                    completed_steps: 1,
                    ..
                })
            ), "node wrapper extraction failure reports partial mutation");

            let nodes = tree.getattr(intern!(py, "nodes"))?;
            assert_eq!(nodes.len()?, 1, "only the pre-existing node remains");
            assert_eq!(
                nodes
                    .getattr(intern!(py, "items"))?
                    .get_item(0)?
                    .getattr(intern!(py, "name"))?
                    .extract::<String>()?,
                "existing"
            );
            assert_eq!(
                nodes
                    .getattr(intern!(py, "events"))?
                    .get_item(0)?
                    .extract::<String>()?,
                "remove:FakeNode"
            );

            let validation_result = transaction::run("add node", |runner| {
                let rollback_expected = node_collection_pointers(&tree)?;
                let raw = runner.irreversible_dispatch(|| add_node_raw(&tree, "FakeNode"))?;
                let rollback_tree = tree.clone().unbind();
                let rollback_node = raw.clone_ref(py);
                let rollback_for_cleanup = rollback_expected.clone();
                runner.register_rollback(move || {
                    remove_node_raw(
                        rollback_tree.bind(py),
                        &rollback_node,
                        &rollback_for_cleanup,
                    )
                });
                let returned_pointer: u64 = runner.non_restorable_step(|| {
                    Ok(raw
                        .bind(py)
                        .call_method0(intern!(py, "as_pointer"))?
                        .extract()?)
                })?;
                let after = runner.non_restorable_step(|| node_collection_pointers(&tree))?;
                runner.non_restorable_step(|| {
                    validate_node_creation(&rollback_expected, &after, returned_pointer)
                })?;
                // The identity proof has already armed cleanup; a wrong RNA witness must not
                // strand the newly-created node before generated-wrapper extraction.
                runner.non_restorable_step(|| validate_node_rna(raw.bind(py), "WrongNode"))?;
                Ok(())
            });
            assert!(matches!(
                validation_result,
                Err(BlError::PartialMutation {
                    operation: "add node",
                    ..
                })
            ), "node RNA validation failure reports partial mutation");
            assert_eq!(
                tree.getattr(intern!(py, "nodes"))?.getattr(intern!(py, "items"))?.len()?,
                1,
                "RNA validation failure must remove the proven new node"
            );

            tree.getattr(intern!(py, "nodes"))?
                .setattr(intern!(py, "fail_remove"), true)?;
            let cleanup_result = transaction::run("add node", |runner| {
                let rollback_expected = node_collection_pointers(&tree)?;
                let raw = runner.irreversible_dispatch(|| add_node_raw(&tree, "FakeNode"))?;
                let rollback_tree = tree.clone().unbind();
                let rollback_node = raw.clone_ref(py);
                runner.register_rollback(move || {
                    remove_node_raw(
                        rollback_tree.bind(py),
                        &rollback_node,
                        &rollback_expected,
                    )
                });
                runner.non_restorable_step(|| Ok(raw.bind(py).extract::<Node>()?))
            });
            assert!(matches!(
                cleanup_result,
                Err(BlError::PrimaryAndCleanup { primary, cleanup })
                    if matches!(*primary, BlError::PartialMutation {
                        operation: "add node",
                        completed_steps: 1,
                        ..
                    }) && matches!(*cleanup, BlError::PyError(_))
            ), "node cleanup failure preserves both errors");
            assert_eq!(
                tree.getattr(intern!(py, "nodes"))?
                    .getattr(intern!(py, "items"))?
                    .len()?,
                2,
                "failed cleanup must retain the uncertain node"
            );

            tree.getattr(intern!(py, "nodes"))?
                .setattr(intern!(py, "fail_remove"), false)?;
            tree.getattr(intern!(py, "nodes"))?
                .setattr(intern!(py, "remove_mode"), "noop")?;
            let noop_result = transaction::run("add node", |runner| {
                let rollback_expected = node_collection_pointers(&tree)?;
                let raw = runner.irreversible_dispatch(|| add_node_raw(&tree, "FakeNode"))?;
                let rollback_tree = tree.clone().unbind();
                let rollback_node = raw.clone_ref(py);
                runner.register_rollback(move || {
                    remove_node_raw(
                        rollback_tree.bind(py),
                        &rollback_node,
                        &rollback_expected,
                    )
                });
                runner.non_restorable_step(|| Ok(raw.bind(py).extract::<Node>()?))
            });
            assert!(matches!(
                noop_result,
                Err(BlError::PrimaryAndCleanup { primary, cleanup })
                    if matches!(*primary, BlError::PartialMutation {
                        operation: "add node",
                        completed_steps: 1,
                        ..
                    })
                    && matches!(&*cleanup, BlError::ValueError(message)
                        if message.contains("remained after removal"))
            ), "no-op node cleanup preserves the primary and cleanup errors");
            assert_eq!(
                tree.getattr(intern!(py, "nodes"))?
                    .getattr(intern!(py, "items"))?
                    .len()?,
                3,
                "no-op cleanup must retain the uncertain node"
            );

            tree.getattr(intern!(py, "nodes"))?
                .setattr(intern!(py, "remove_mode"), "collateral")?;
            let mismatch_result = transaction::run("add node", |runner| {
                let rollback_expected = node_collection_pointers(&tree)?;
                let raw = runner.irreversible_dispatch(|| add_node_raw(&tree, "FakeNode"))?;
                let rollback_tree = tree.clone().unbind();
                let rollback_node = raw.clone_ref(py);
                runner.register_rollback(move || {
                    remove_node_raw(
                        rollback_tree.bind(py),
                        &rollback_node,
                        &rollback_expected,
                    )
                });
                runner.non_restorable_step(|| Ok(raw.bind(py).extract::<Node>()?))
            });
            assert!(matches!(
                mismatch_result,
                Err(BlError::PrimaryAndCleanup { primary, cleanup })
                    if matches!(*primary, BlError::PartialMutation {
                        operation: "add node",
                        completed_steps: 1,
                        ..
                    })
                    && matches!(&*cleanup, BlError::ValueError(message)
                        if message.contains("changed unrelated identity"))
            ), "collateral node cleanup preserves the primary and cleanup errors");
            assert_eq!(
                tree.getattr(intern!(py, "nodes"))?
                    .getattr(intern!(py, "items"))?
                    .len()?,
                2,
                "collateral cleanup must preserve residual uncertainty"
            );
            Ok(())
        })
        .expect("raw node extraction test must initialize Python");
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "the fake bpy module, re-entrant capture and reuse assertions form one scenario"
    )]
    fn creation_rollback_retires_item_collections_captured_for_the_removed_node() {
        use crate::types::nodes::items::{ItemKind, NodeItemCollection};
        use blr_sys::bpy::types::GeometryNodeTree;
        use pyo3::types::{PyCFunction, PyDict, PyTuple};
        use std::ffi::CString;
        use std::sync::{Arc, Mutex};

        if test_child::run_if_parent(
            "types::nodes::tree::tests::creation_rollback_retires_item_collections_captured_for_the_removed_node",
        ) {
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let globals = PyDict::new(py);
            let code = CString::new(
                r"import sys, types
from types import SimpleNamespace

fake_bpy = types.ModuleType('bpy')
fake_types = types.ModuleType('bpy.types')
fake_types.Node = type('Node', (), {})
fake_types.GeometryNodeTree = type('GeometryNodeTree', (), {})
fake_bpy.types = fake_types
fake_bpy.app = SimpleNamespace(version=(5, 3, 0))
fake_bpy.app.handlers = SimpleNamespace(load_pre=[], load_post=[], load_post_fail=[])
def persistent(callback):
    callback._bpy_persistent = None
    return callback
fake_bpy.app.handlers.persistent = persistent
fake_bpy.data = SimpleNamespace()
fake_bpy.ops = SimpleNamespace(wm=SimpleNamespace())
sys.modules['bpy'] = fake_bpy
sys.modules['bpy.types'] = fake_types

# Not a bpy.types.Node: generated extraction fails after insertion, so creation rolls back.
class FakeBundleNode:
    def __init__(self, tree, pointer):
        self.id_data = tree
        self.pointer = pointer
        self.bl_rna = SimpleNamespace(identifier='NodeCombineBundle')
        self.bundle_items = []
    def as_pointer(self):
        return self.pointer

class FakeNodes:
    def __init__(self, tree):
        self.tree = tree
        self.items = []
        self.freed = []
        self.created = []
        self.next_pointer = 100
        self.on_new = None
    def __iter__(self):
        return iter(list(self.items))
    def __len__(self):
        return len(self.items)
    def new(self, bl_idname):
        # Blender 5.2 reuses a freed node address for the next node of the same type in a tree.
        if self.freed:
            pointer = self.freed.pop()
        else:
            pointer = self.next_pointer
            self.next_pointer += 1
        node = FakeBundleNode(self.tree, pointer)
        self.items.append(node)
        self.created.append(pointer)
        if self.on_new is not None:
            self.on_new(node)
        return node
    def remove(self, node):
        self.items.remove(node)
        self.freed.append(node.pointer)

class FakeTree(fake_types.GeometryNodeTree):
    def __init__(self):
        self.session_uid = 7
        self.nodes = FakeNodes(self)

tree = FakeTree()
",
            )
            .expect("fake node source has no interior NUL");
            py.run(code.as_c_str(), Some(&globals), None)?;
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let tree_object = globals
                .get_item("tree")?
                .ok_or_else(|| BlError::ValueError("fake tree was not created".into()))?;
            let tree: GeometryNodeTree = tree_object.extract()?;
            let nodes = tree_object.getattr(intern!(py, "nodes"))?;

            // A Python callback inside `nodes.new` re-enters the safe facade and keeps a
            // collection for the node that the failing operation is about to roll back.
            let captured: Arc<Mutex<Option<Result<NodeItemCollection>>>> =
                Arc::new(Mutex::new(None));
            let capture = Arc::clone(&captured);
            let on_new = PyCFunction::new_closure(
                py,
                None,
                None,
                move |args: &Bound<'_, PyTuple>,
                      _kwargs: Option<&Bound<'_, PyDict>>|
                      -> PyResult<()> {
                    let node = args.get_item(0)?;
                    let collection =
                        items::items_collection(&node, "bundle_items", ItemKind::NodeCombineBundle);
                    *capture.lock().map_err(|_| {
                        PyRuntimeError::new_err("node rollback capture lock poisoned")
                    })? = Some(collection);
                    Ok(())
                },
            )?;
            nodes.setattr(intern!(py, "on_new"), on_new)?;
            let result = tree.add_node_by_name(access, "NodeCombineBundle");
            nodes.setattr(intern!(py, "on_new"), py.None())?;

            // Insertion plus the four identity and RNA proofs completed; extraction failed.
            assert!(
                matches!(
                    &result,
                    Err(BlError::PartialMutation {
                        operation: "add node",
                        completed_steps: 5,
                        ..
                    })
                ),
                "expected an exactly rolled-back partial creation, got {:?}",
                result.as_ref().err()
            );
            assert_eq!(nodes.len()?, 0, "rollback must remove the created node");
            let collection = captured
                .lock()
                .expect("node rollback capture lock poisoned")
                .take()
                .expect("the creation callback must run")?;

            let replacement = nodes.call_method1(intern!(py, "new"), ("NodeCombineBundle",))?;
            let created: Vec<u64> = nodes.getattr(intern!(py, "created"))?.extract()?;
            assert_eq!(created, [100, 100], "the replacement reuses the address");
            assert_eq!(
                replacement
                    .call_method0(intern!(py, "as_pointer"))?
                    .extract::<u64>()?,
                100
            );
            let error = collection.len(access).expect_err(
                "a collection captured for a rolled-back node must not address its replacement",
            );
            assert!(
                matches!(&error, BlError::ValueError(message)
                    if message.contains("removed through the safe facade")),
                "expected a retired-node error, got {error:?}"
            );
            Ok(())
        })
        .expect("node rollback retirement child must complete");
    }
}
