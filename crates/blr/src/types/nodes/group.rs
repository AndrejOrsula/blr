//! Nested node groups: instancing a reusable node group inside another tree.
//!
//! [`NodeGroupInstance`] ties each group-instance node type to the node-tree family it accepts,
//! so [`NodeTreeExt::add_group`](crate::types::nodes::NodeTreeExt::add_group) can assign a
//! sub-group with the family checked at compile time (a `ShaderNodeTree` cannot be assigned to a
//! [`GeometryNodeGroup`]). After assignment the instance node exposes the sub-group's interface
//! sockets, drivable through [`NodeExt`](crate::types::nodes::NodeExt) and
//! [`NodeTreeExt::link`](crate::types::nodes::NodeTreeExt::link).
use blr_sys::bpy::types::{
    CompositorNodeGroup, CompositorNodeGroupMethods, GeometryNodeGroup, GeometryNodeGroupMethods,
    NodeTree, ShaderNodeGroup, ShaderNodeGroupMethods,
};
use blr_sys::PyTypeMarker;

use crate::{result::Result, runtime::SessionAccess};

/// A node that instantiates a reusable node group of a specific tree family.
///
/// Implemented for the three group-instance node types. `Tree` is the node-tree type this group
/// node accepts as its sub-group; `assign_node_tree` performs the family-specific assignment.
pub trait NodeGroupInstance: PyTypeMarker {
    /// The node-tree type this group node accepts as its sub-group.
    type Tree: AsRef<NodeTree>;
    /// Assigns the family-typed sub-group `tree` to this instance (the family-specific generated
    /// `set_node_tree`). Takes `&Self::Tree` so a wrong-family tree is a compile-time type error.
    fn assign_node_tree(&self, access: SessionAccess<'_, '_>, tree: &Self::Tree) -> Result<()>;
}

impl NodeGroupInstance for GeometryNodeGroup {
    type Tree = blr_sys::bpy::types::GeometryNodeTree;
    fn assign_node_tree(&self, access: SessionAccess<'_, '_>, tree: &Self::Tree) -> Result<()> {
        let py = access.raw_python();
        // `node_tree` is a nullable pointer, so the generated setter takes `Option` (None
        // unassigns); this always assigns, hence `Some` of a cheap refcount clone.
        let tree: &NodeTree = tree.as_ref();
        Ok(self.set_node_tree(py, Some(tree.clone_ref(py)))?)
    }
}

impl NodeGroupInstance for ShaderNodeGroup {
    type Tree = blr_sys::bpy::types::ShaderNodeTree;
    fn assign_node_tree(&self, access: SessionAccess<'_, '_>, tree: &Self::Tree) -> Result<()> {
        let py = access.raw_python();
        let tree: &NodeTree = tree.as_ref();
        Ok(self.set_node_tree(py, Some(tree.clone_ref(py)))?)
    }
}

impl NodeGroupInstance for CompositorNodeGroup {
    type Tree = blr_sys::bpy::types::CompositorNodeTree;
    fn assign_node_tree(&self, access: SessionAccess<'_, '_>, tree: &Self::Tree) -> Result<()> {
        let py = access.raw_python();
        let tree: &NodeTree = tree.as_ref();
        Ok(self.set_node_tree(py, Some(tree.clone_ref(py)))?)
    }
}
