//! Node-graph extensions for Blender's geometry, shader, compositor, and texture trees.
//!
//! The generated `blr_sys` layer supplies node, socket, tree, and interface types; this module adds
//! typed node creation, socket lookup, linking, group-interface helpers, and Geometry Nodes
//! modifier inputs.
//! Generated handles retain the raw tier's document-lifetime limits.
//!
//! # Blender behavior
//!
//! A Geometry Nodes modifier uses the first Geometry INPUT interface socket, so add it first or
//! the modifier may produce empty geometry. Modifier input writes require a view-layer update
//! before reading evaluated data; tagging the owner invalidates safe evaluated-mesh handles, which
//! must then be reacquired. The example uses this update. `MeshSnapshotSource::Evaluated` instead
//! calls `DepsgraphMethods::update`; that direct path's background behavior is not qualified here.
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
//!         let cube = Object::try_new_mesh_primitive_cube(
//!             access,
//!             1.0,
//!             PrimitiveUvs::Generate,
//!             [0.0, 0.0, 0.0],
//!             [0.0, 0.0, 0.0],
//!             [1.0, 1.0, 1.0],
//!         )?;
//!
//!         let tree = GeometryNodeTree::try_new(access, "Extrude")?;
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
