//! Generic node-graph ergonomics shared by every node-tree type (geometry, shader, compositor,
//! texture).
//!
//! The generated `blr_sys` layer already provides the full static node surface (552 typed node
//! newtypes, 82 socket newtypes, the tree/collection/interface types). This module adds the hand
//! ergonomics on top: typed node creation, named and positional socket lookup (including typed
//! positional lookup for duplicate names), linking, session-checked group-interface acquisition
//! and building, and the Blender 5.2 geometry-nodes modifier input plumbing. Generated handles
//! retain the raw tier's documented document-lifetime limits.
//!
//! # Conventions and footguns (Blender 5.2)
//!
//! - The NODES modifier feeds the object's geometry into the **first** Geometry INPUT interface
//!   socket; build interfaces geometry-first or the modifier silently outputs empty geometry.
//! - Modifier-level input writes do not immediately evaluate the depsgraph; reading newly tagged
//!   data requires [`blr_sys::bpy::types::ViewLayerMethods::update`].
//!   Safe evaluated-mesh handles are invalidated when the owner is tagged, so reacquire them after
//!   that update rather than reading a stale handle.
//! - The node example updates the view layer after modifier-input writes before reading evaluated
//!   geometry. [`crate::MeshSnapshotSource::Evaluated`] currently calls
//!   [`blr_sys::bpy::types::DepsgraphMethods::update`] before reading an evaluated snapshot. The
//!   background behavior of that direct update path has not been qualified here for Blender 5.2;
//!   this module makes no blanket safety claim about it.
//!
//! # Example
//!
//! ```no_run
//! use blr::blr_sys::bpy::types::{GeometryNodeExtrudeMesh, NodeGroupInput, NodeGroupOutput};
//! use blr::prelude::*;
//! use blr::{GeometryNodeTree, NodeSocketFloat, Object};
//!
//! fn main() -> BlResult<()> {
//!     let session = BlenderSession::initialize()?;
//!     let _project = BlendProject::empty(&session)?;
//!     session.with_python(|access| {
//!         let cube = Object::new_mesh_primitive_cube(
//!             access,
//!             1.0,
//!             true,
//!             [0.0, 0.0, 0.0],
//!             [0.0, 0.0, 0.0],
//!             [1.0, 1.0, 1.0],
//!         )?;
//!
//!         let tree = GeometryNodeTree::new(access, "Extrude")?;
//!         let iface = tree
//!             .group_interface(access)?
//!             .expect("a new node tree has an interface");
//!         iface.add_geometry_io(access)?;
//!         iface.add_input::<NodeSocketFloat>(access, "Scale")?;
//!
//!         let group_in = tree.add_node::<NodeGroupInput>(access)?;
//!         let group_out = tree.add_node::<NodeGroupOutput>(access)?;
//!         let extrude = tree.add_node::<GeometryNodeExtrudeMesh>(access)?;
//!         tree.link(access, &group_in, "Geometry", &extrude, "Mesh")?;
//!         tree.link(access, &group_in, "Scale", &extrude, "Offset Scale")?;
//!         tree.link(access, &extrude, "Mesh", &group_out, "Geometry")?;
//!         extrude.set_input(access, "Individual", false)?;
//!
//!         let modifier = cube.add_geometry_nodes(access, &tree)?;
//!         modifier.set_input(access, "Scale", 3.0)?;
//!         Ok(())
//!     })?;
//!     Ok(())
//! }
//! ```
use blr_sys::PyTypeMarker;

pub mod bundle;
pub mod closure;
pub mod group;
pub mod interface;
pub mod items;
pub mod modifier;
pub mod node;
mod nodes_modifier_ext;
pub mod repeat;
pub mod simulation;
pub mod tree;

pub use blr_sys::bpy::types::{
    CompositorNodeGroup, CompositorNodeTree, GeometryNodeGroup, GeometryNodeTree, Node,
    NodeGroupInput, NodeGroupOutput, NodeLink, NodeLinks, NodeSocket, NodeSocketBool,
    NodeSocketColor, NodeSocketFloat, NodeSocketFloatFactor, NodeSocketGeometry, NodeSocketInt,
    NodeSocketString, NodeSocketVector, NodeTree, NodeTreeInterface, NodeTreeInterfaceSocket,
    Nodes, NodesModifier, NodesModifierBake, ShaderNodeGroup, ShaderNodeTree, TextureNodeTree,
};
pub use bundle::{
    GeometryNodeGetGeometryBundle, GeometryNodeSetGeometryBundle, NodeCombineBundle,
    NodeCombineBundleExt, NodeGetBundleItem, NodeGetNestedBundlePaths, NodeJoinBundle,
    NodeSeparateBundle, NodeSeparateBundleExt, NodeSocketBundle, NodeStoreBundleItem,
};
pub use closure::{
    GeometryNodeClosureToList, GeometryNodeClosureToListExt, NodeClosureInput, NodeClosureInputExt,
    NodeClosureOutput, NodeClosureOutputExt, NodeEvaluateClosure, NodeEvaluateClosureExt,
    NodeSocketClosure, NodeTreeClosureExt,
};
pub use group::NodeGroupInstance;
pub use interface::{
    NodeTreeInterfaceExt, NodeTreeInterfaceSocket_attribute_domain,
    NodeTreeInterfaceSocket_default_input, NodeTreeInterfaceSocketExt,
};
pub use items::{NodeItemCollection, NodeItemKey, SocketItemType, StructureType};

#[cfg(test)]
pub(crate) use items::document_cache_probe_for_test;

/// Clears process-wide node-item identity state before Blender replaces its current document.
pub(crate) fn clear_document_cache() -> crate::result::Result<()> {
    items::clear_document_cache()
}

pub use modifier::{
    NodesModifier_bake_target, NodesModifierBake_bake_mode, NodesModifierBake_bake_target,
    NodesModifierExt,
};
pub use node::NodeExt;
pub use repeat::{
    GeometryNodeRepeatInput, GeometryNodeRepeatInputExt, GeometryNodeRepeatOutput,
    GeometryNodeRepeatOutputExt, NodeTreeRepeatExt,
};
pub use simulation::{
    GeometryNodeSimulationInput, GeometryNodeSimulationInputExt, GeometryNodeSimulationOutput,
    GeometryNodeSimulationOutputExt, NodeTreeSimulationExt, SimulationStateItem_attribute_domain,
};
pub use tree::{NodeTreeExt, NodeTreeNewExt};

/// Strips the module path from a `PyTypeMarker::PY_CLASS` (`"bpy.types.GeometryNodeExtrudeMesh"`
/// -> `"GeometryNodeExtrudeMesh"`); for node, tree and socket classes this equals the RNA
/// `bl_idname` that bpy's factory functions expect.
pub(crate) fn bl_idname<T: PyTypeMarker>() -> &'static str {
    T::PY_CLASS
        .rsplit_once('.')
        .map_or(T::PY_CLASS, |(_, name)| name)
}
