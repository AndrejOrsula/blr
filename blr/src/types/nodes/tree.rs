//! Node-tree ergonomics shared by every tree type: standalone group creation, typed node
//! creation, socket linking and node lookup.
use blr_sys::bpy::types::{
    Node, NodeLink, NodeMethods, NodeSocket, NodeSocketMethods, NodeTreeMethods,
};
use blr_sys::{PyObjectBase, PyTypeMarker};
use pyo3::{intern, prelude::*, types::PyDict};

use crate::types::nodes::{bl_idname, NodeExt, NodeGroupInstance};
use crate::{error::BlError, result::Result};

/// Standalone node-group creation in `bpy.data.node_groups` for the concrete tree newtypes.
///
/// Implemented for the four concrete tree types (geometry, shader, compositor, texture) — the
/// base `NodeTree` is abstract in bpy and cannot be instantiated.
pub trait NodeTreeNewExt: Sized {
    /// Creates a new empty node group of this tree type (`bpy.data.node_groups.new`).
    fn new(py: Python, name: &str) -> Result<Self>;
}

macro_rules! impl_node_tree_new {
    ($($tree:ty),+ $(,)?) => {$(
        impl NodeTreeNewExt for $tree {
            fn new(py: Python, name: &str) -> Result<Self> {
                Ok(py
                    .import(intern!(py, "bpy"))?
                    .getattr(intern!(py, "data"))?
                    .getattr(intern!(py, "node_groups"))?
                    .call_method1(intern!(py, "new"), (name, bl_idname::<$tree>()))?
                    .extract()?)
            }
        }
    )+};
}
impl_node_tree_new!(
    blr_sys::bpy::types::GeometryNodeTree,
    blr_sys::bpy::types::ShaderNodeTree,
    blr_sys::bpy::types::CompositorNodeTree,
    blr_sys::bpy::types::TextureNodeTree,
);

/// Graph-building ergonomics for any node tree (blanket-implemented over the generated
/// `NodeTreeMethods`).
pub trait NodeTreeExt: NodeTreeMethods {
    /// Adds a node of type `T` (bl_idname derived from `T::PY_CLASS`) and returns it typed.
    /// Unknown node types and wrong-family nodes error at the bpy layer with the bpy message.
    fn add_node<T: PyTypeMarker>(&self, py: Python) -> Result<T> {
        Ok(self
            .add_node_by_name(py, bl_idname::<T>())?
            .downcast::<T>(py)?)
    }
    /// Dynamic escape hatch: adds a node by its `bl_idname` string, returning the base [`Node`].
    fn add_node_by_name(&self, py: Python, bl_idname: &str) -> Result<Node> {
        let nodes = self.nodes(py)?;
        let node = nodes
            .bind(py)
            .call_method1(intern!(py, "new"), (bl_idname,))?;
        Ok(node.extract()?)
    }
    /// Removes `node` from this tree (`tree.nodes.remove(node)`). The collection is duck-typed
    /// (`isinstance(nodes, bpy.types.Nodes)` is False in 5.2), so the call goes on the live handle.
    fn remove_node(&self, py: Python, node: &Node) -> Result<()> {
        self.nodes(py)?
            .bind(py)
            .call_method1(intern!(py, "remove"), (node.bind(py),))?;
        Ok(())
    }
    /// Links `from`'s output socket named `output` to `to`'s input socket named `input` (first
    /// name match on both sides; use [`NodeExt::output_at`]/[`NodeExt::input_at`] +
    /// [`NodeTreeExt::link_sockets`] for duplicate socket names).
    fn link<A: NodeMethods, B: NodeMethods>(
        &self,
        py: Python,
        from: &A,
        output: &str,
        to: &B,
        input: &str,
    ) -> Result<NodeLink> {
        self.link_sockets(py, &from.output(py, output)?, &to.input(py, input)?)
    }
    /// Raw socket-level link: `from` must be an output socket and `to` an input socket (checked
    /// here, since bpy's argument naming is inverted and easy to get wrong).
    fn link_sockets(&self, py: Python, from: &NodeSocket, to: &NodeSocket) -> Result<NodeLink> {
        if !from.is_output(py)? {
            return Err(BlError::ValueError(format!(
                "link source socket {:?} is not an output socket",
                from.name(py)?
            )));
        }
        if to.is_output(py)? {
            return Err(BlError::ValueError(format!(
                "link target socket {:?} is not an input socket",
                to.name(py)?
            )));
        }
        // Blender 5.2 made `verify_limits` / `handle_dynamic_sockets` keyword-only on
        // `NodeLinks.new(input, output, ...)`, so they must be passed as kwargs (the
        // collection itself is duck-typed — `isinstance(links, bpy.types.NodeLinks)` is False).
        let links = self.links(py)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "verify_limits"), true)?;
        kwargs.set_item(intern!(py, "handle_dynamic_sockets"), true)?;
        let link = links.bind(py).call_method(
            intern!(py, "new"),
            (from.bind(py), to.bind(py)),
            Some(&kwargs),
        )?;
        Ok(link.extract()?)
    }
    /// Returns the node named `name`, or a `ValueError` listing the tree's node names.
    fn find_node(&self, py: Python, name: &str) -> Result<Node> {
        let nodes = self.nodes(py)?;
        let bound = nodes.bind(py);
        if let Ok(node) = bound.get_item(name) {
            return Ok(node.extract()?);
        }
        let mut available = Vec::new();
        for node in bound.try_iter()? {
            available.push(node?.getattr(intern!(py, "name"))?.extract::<String>()?);
        }
        Err(BlError::ValueError(format!(
            "node tree has no node named {name:?} (available: {available:?})"
        )))
    }
    /// Returns the first node in this tree that is an instance of the concrete node newtype `T`
    /// (e.g. `ShaderNodeBsdfPrincipled`), typed. Errors with a `ValueError` listing the tree's
    /// present node `type` identifiers (Blender's `Node.type` enum, e.g. `"MATH"`, not the RNA
    /// class name) if no node matches. Use this to locate a well-known node by kind rather than
    /// by (renameable) name.
    fn find_node_of<T: PyTypeMarker>(&self, py: Python) -> Result<T> {
        let mut present = Vec::new();
        for node in self.nodes(py)?.iter(py)? {
            if let Some(found) = node.try_downcast::<T>(py)? {
                return Ok(found);
            }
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
    /// ```compile_fail
    /// use blr::prelude::*;
    /// use blr::{GeometryNodeTree, ShaderNodeTree};
    /// use blr::blr_sys::bpy::types::GeometryNodeGroup;
    ///
    /// pyo3::Python::attach(|py| -> BlResult<()> {
    ///     let shader = ShaderNodeTree::new(py, "shader")?;
    ///     let main = GeometryNodeTree::new(py, "main")?;
    ///     // A GeometryNodeGroup requires a &GeometryNodeTree sub-group — passing a
    ///     // &ShaderNodeTree is a compile error.
    ///     let _ = main.add_group::<GeometryNodeGroup>(py, &shader)?;
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    ///
    /// ```no_run
    /// use blr::prelude::*;
    /// use blr::{CompositorNodeTree, GeometryNodeTree, ShaderNodeTree};
    /// use blr::blr_sys::bpy::types::{CompositorNodeGroup, GeometryNodeGroup, ShaderNodeGroup};
    ///
    /// pyo3::Python::attach(|py| -> BlResult<()> {
    ///     let geo = GeometryNodeTree::new(py, "geo")?;
    ///     let geo_sub = GeometryNodeTree::new(py, "geo_sub")?;
    ///     let _ = geo.add_group::<GeometryNodeGroup>(py, &geo_sub)?;
    ///
    ///     let shader = ShaderNodeTree::new(py, "shader")?;
    ///     let shader_sub = ShaderNodeTree::new(py, "shader_sub")?;
    ///     let _ = shader.add_group::<ShaderNodeGroup>(py, &shader_sub)?;
    ///
    ///     let comp = CompositorNodeTree::new(py, "comp")?;
    ///     let comp_sub = CompositorNodeTree::new(py, "comp_sub")?;
    ///     let _ = comp.add_group::<CompositorNodeGroup>(py, &comp_sub)?;
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    fn add_group<G: NodeGroupInstance>(&self, py: Python, sub: &G::Tree) -> Result<G> {
        let group = self.add_node::<G>(py)?;
        group.assign_node_tree(py, sub)?;
        Ok(group)
    }
}

impl<T: NodeTreeMethods> NodeTreeExt for T {}
