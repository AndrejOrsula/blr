//! Generic node-graph ergonomics shared by every node-tree type (geometry, shader, compositor,
//! texture).
//!
//! The generated `blr_sys` layer already provides the full static node surface (552 typed node
//! newtypes, 82 socket newtypes, the tree/collection/interface types). This module adds the hand
//! ergonomics on top: typed node creation, socket lookup and linking, group-interface building,
//! and the Blender 5.2 geometry-nodes modifier input plumbing.
//!
//! # Conventions and footguns (Blender 5.2, probe-verified)
//!
//! - The NODES modifier feeds the object's geometry into the **first** Geometry INPUT interface
//!   socket; build interfaces geometry-first or the modifier silently outputs empty geometry.
//! - Modifier-level input writes do not invalidate the depsgraph on their own; reading evaluated
//!   data afterwards requires a `view_layer.update()`.
//! - Never call `Depsgraph.update()` from background `bpy` — it segfaults the embedded
//!   interpreter. `blr` never calls it; neither should callers.
//!
//! # Example
//!
//! ```no_run
//! use blr::blr_sys::bpy::types::{GeometryNodeExtrudeMesh, NodeGroupInput, NodeGroupOutput};
//! use blr::prelude::*;
//! use blr::{GeometryNodeTree, NodeSocketFloat, Object};
//!
//! // Blender's CPython is static-only; start the embedded interpreter explicitly.
//! pyo3::Python::initialize();
//! pyo3::Python::attach(|py| -> BlResult<()> {
//!     let _project = BlendProject::empty(py)?;
//!     let cube = Object::new_mesh_primitive_cube(
//!         py, 1.0, true, [0.0, 0.0, 0.0], [0.0, 0.0, 0.0], [1.0, 1.0, 1.0],
//!     )?;
//!
//!     let tree = GeometryNodeTree::new(py, "Extrude")?;
//!     let iface = tree.interface(py)?.expect("a new node tree has an interface");
//!     iface.add_geometry_io(py)?;
//!     iface.add_input::<NodeSocketFloat>(py, "Scale")?;
//!
//!     let group_in = tree.add_node::<NodeGroupInput>(py)?;
//!     let group_out = tree.add_node::<NodeGroupOutput>(py)?;
//!     let extrude = tree.add_node::<GeometryNodeExtrudeMesh>(py)?;
//!     tree.link(py, &group_in, "Geometry", &extrude, "Mesh")?;
//!     tree.link(py, &group_in, "Scale", &extrude, "Offset Scale")?;
//!     tree.link(py, &extrude, "Mesh", &group_out, "Geometry")?;
//!     extrude.set_input(py, "Individual", false)?;
//!
//!     let modifier = cube.add_geometry_nodes(py, &tree)?;
//!     modifier.set_input(py, "Scale", 3.0)?;
//!     Ok(())
//! })
//! .unwrap();
//! ```
pub mod bundle;
pub mod closure;
pub mod group;
pub mod interface;
pub mod items;
pub mod modifier;
pub mod node;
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
    NodeCombineBundleExt, NodeCombineBundleItem, NodeGetBundleItem, NodeGetNestedBundlePaths,
    NodeJoinBundle, NodeSeparateBundle, NodeSeparateBundleExt, NodeSeparateBundleItem,
    NodeSocketBundle, NodeStoreBundleItem,
};
pub use closure::{
    GeometryNodeClosureToList, GeometryNodeClosureToListExt, GeometryNodeClosureToListItem,
    NodeClosureInput, NodeClosureInputExt, NodeClosureInputItem, NodeClosureOutput,
    NodeClosureOutputExt, NodeClosureOutputItem, NodeEvaluateClosure, NodeEvaluateClosureExt,
    NodeEvaluateClosureInputItem, NodeEvaluateClosureOutputItem, NodeSocketClosure,
    NodeTreeClosureExt,
};
pub use group::NodeGroupInstance;
pub use interface::{
    NodeTreeInterfaceExt, NodeTreeInterfaceSocketExt, NodeTreeInterfaceSocket_attribute_domain,
    NodeTreeInterfaceSocket_default_input,
};
pub use items::{SocketItemType, StructureType};
pub use modifier::{
    NodesModifierBake_bake_mode, NodesModifierBake_bake_target, NodesModifierExt,
    NodesModifier_bake_target,
};
pub use node::NodeExt;
pub use repeat::{
    GeometryNodeRepeatInput, GeometryNodeRepeatInputExt, GeometryNodeRepeatOutput,
    GeometryNodeRepeatOutputExt, NodeTreeRepeatExt, RepeatItem,
};
pub use simulation::{
    GeometryNodeSimulationInput, GeometryNodeSimulationInputExt, GeometryNodeSimulationOutput,
    GeometryNodeSimulationOutputExt, NodeTreeSimulationExt, SimulationStateItem,
    SimulationStateItem_attribute_domain,
};
pub use tree::{NodeTreeExt, NodeTreeNewExt};

/// Strips the module path from a `PyTypeMarker::PY_CLASS` (`"bpy.types.GeometryNodeExtrudeMesh"`
/// -> `"GeometryNodeExtrudeMesh"`); for node, tree and socket classes this equals the RNA
/// `bl_idname` that bpy's factory functions expect.
pub(crate) fn bl_idname<T: blr_sys::PyTypeMarker>() -> &'static str {
    T::PY_CLASS
        .rsplit_once('.')
        .map_or(T::PY_CLASS, |(_, name)| name)
}
