//! Node-tree ergonomics shared by every tree type: standalone group creation, typed node
//! creation, socket linking and node lookup.
use blr_sys::bpy::types::{
    Node, NodeLink, NodeMethods, NodeSocket, NodeSocketMethods, NodeTreeMethods,
};
use blr_sys::{PyObjectBase, PyTypeMarker};
use pyo3::{intern, prelude::*, types::PyDict};

use crate::types::nodes::{bl_idname, NodeExt, NodeGroupInstance};
use crate::{error::BlError, result::Result, runtime::SessionAccess};

/// Standalone node-group creation in `bpy.data.node_groups` for the concrete tree newtypes.
///
/// Implemented for the four concrete tree types (geometry, shader, compositor, texture) — the
/// base `NodeTree` is abstract in bpy and cannot be instantiated.
pub trait NodeTreeNewExt: Sized {
    /// Creates a new empty node group of this tree type (`bpy.data.node_groups.new`).
    fn new(access: SessionAccess<'_, '_>, name: &str) -> Result<Self>;
}

macro_rules! impl_node_tree_new {
    ($($tree:ty),+ $(,)?) => {$(
        impl NodeTreeNewExt for $tree {
            fn new(access: SessionAccess<'_, '_>, name: &str) -> Result<Self> {
                let py = access.raw_python();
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
    fn add_node<T: PyTypeMarker>(&self, access: SessionAccess<'_, '_>) -> Result<T> {
        let py = access.raw_python();
        Ok(self
            .add_node_by_name(access, bl_idname::<T>())?
            .downcast::<T>(py)?)
    }
    /// Dynamic escape hatch: adds a node by its `bl_idname` string, returning the base [`Node`].
    fn add_node_by_name(&self, access: SessionAccess<'_, '_>, bl_idname: &str) -> Result<Node> {
        let py = access.raw_python();
        let nodes = self.nodes(py)?;
        let node = nodes
            .bind(py)
            .call_method1(intern!(py, "new"), (bl_idname,))?;
        Ok(node.extract()?)
    }
    /// Removes `node` from this tree (`tree.nodes.remove(node)`). The collection is duck-typed
    /// (`isinstance(nodes, bpy.types.Nodes)` is False in 5.2), so the call goes on the live handle.
    fn remove_node(&self, access: SessionAccess<'_, '_>, node: &Node) -> Result<()> {
        let py = access.raw_python();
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
        access: SessionAccess<'_, '_>,
        from: &A,
        output: &str,
        to: &B,
        input: &str,
    ) -> Result<NodeLink> {
        let _py = access.raw_python();
        self.link_sockets(
            access,
            &from.output(access, output)?,
            &to.input(access, input)?,
        )
    }
    /// Raw socket-level link: `from` must be an output socket and `to` an input socket (checked
    /// here, since bpy's argument naming is inverted and easy to get wrong).
    fn link_sockets(
        &self,
        access: SessionAccess<'_, '_>,
        from: &NodeSocket,
        to: &NodeSocket,
    ) -> Result<NodeLink> {
        let py = access.raw_python();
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
    fn find_node(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<Node> {
        let py = access.raw_python();
        let nodes = self.nodes(py)?;
        if let Some(node) = nodes.get_by_key(py, name)? {
            return Ok(node);
        }
        let mut available = Vec::new();
        for node in nodes.iter(py)? {
            available.push(node.name(py)?);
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
    fn find_node_of<T: PyTypeMarker>(&self, access: SessionAccess<'_, '_>) -> Result<T> {
        let py = access.raw_python();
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
    /// let session = BlenderSession::initialize().unwrap();
    /// let _blend = BlendProject::empty(&session).unwrap();
    /// session
    ///     .with_python(|access| {
    ///         let shader = ShaderNodeTree::new(access, "shader")?;
    ///         let main = GeometryNodeTree::new(access, "main")?;
    ///         // A GeometryNodeGroup requires a &GeometryNodeTree sub-group — passing a
    ///         // &ShaderNodeTree is a compile error.
    ///         let _ = main.add_group::<GeometryNodeGroup>(access, &shader)?;
    ///         Ok(())
    ///     })
    ///     .unwrap();
    /// ```
    ///
    /// ```no_run
    /// use blr::prelude::*;
    /// use blr::{CompositorNodeTree, GeometryNodeTree, ShaderNodeTree};
    /// use blr::blr_sys::bpy::types::{CompositorNodeGroup, GeometryNodeGroup, ShaderNodeGroup};
    ///
    /// let session = BlenderSession::initialize().unwrap();
    /// let _blend = BlendProject::empty(&session).unwrap();
    /// session
    ///     .with_python(|access| {
    ///         let geo = GeometryNodeTree::new(access, "geo")?;
    ///         let geo_sub = GeometryNodeTree::new(access, "geo_sub")?;
    ///         let _ = geo.add_group::<GeometryNodeGroup>(access, &geo_sub)?;
    ///
    ///         let shader = ShaderNodeTree::new(access, "shader")?;
    ///         let shader_sub = ShaderNodeTree::new(access, "shader_sub")?;
    ///         let _ = shader.add_group::<ShaderNodeGroup>(access, &shader_sub)?;
    ///
    ///         let comp = CompositorNodeTree::new(access, "comp")?;
    ///         let comp_sub = CompositorNodeTree::new(access, "comp_sub")?;
    ///         let _ = comp.add_group::<CompositorNodeGroup>(access, &comp_sub)?;
    ///         Ok(())
    ///     })
    ///     .unwrap();
    /// ```
    fn add_group<G: NodeGroupInstance>(
        &self,
        access: SessionAccess<'_, '_>,
        sub: &G::Tree,
    ) -> Result<G> {
        let _py = access.raw_python();
        let group = self.add_node::<G>(access)?;
        group.assign_node_tree(access, sub)?;
        Ok(group)
    }
}

impl<T: NodeTreeMethods> NodeTreeExt for T {}
