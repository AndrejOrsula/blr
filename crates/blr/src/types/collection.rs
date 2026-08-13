//! Collection-management ergonomics for the generated [`Collection`] newtype.
//!
//! Collections organize a Blender scene: named groups of objects, nested into a tree, each
//! toggleable per view layer. [`CollectionExt`] adds creation, object/child linking, scene
//! linking, and per-view-layer exclusion; [`crate::ObjectExt::new_collection_instance`]
//! instances a whole collection as one object.
//!
//! [`CollectionExt::new`] creates an *unlinked* datablock (like `bpy.data.collections.new`):
//! call [`link_to_scene`](CollectionExt::link_to_scene) to place it at the scene root, or
//! `parent.link_child(&it)` to nest it, before it becomes visible.
//!
//! # Example
//!
//! ```no_run
//! use blr::prelude::*;
//! use blr::{Collection, Object};
//!
//! let session = BlenderSession::initialize().unwrap();
//! let _blend = BlendProject::empty(&session).unwrap();
//! session
//!     .with_python(|access| {
//!         let props = Collection::new(access, "Props")?;
//!         props.link_to_scene(access)?;
//!         let cube = Object::new_mesh_primitive_cube(
//!             access,
//!             1.0,
//!             true,
//!             [0.0; 3],
//!             [0.0; 3],
//!             [1.0; 3],
//!         )?;
//!         props.link_object(access, &cube)?;
//!         let _instance = Object::new_collection_instance(access, &props, [3.0, 0.0, 0.0])?;
//!         Ok(())
//!     })
//!     .unwrap();
//! ```
use blr_sys::bpy::types::{
    Collection, LayerCollection, LayerCollectionMethods, Object, ViewLayer, ViewLayerMethods,
};
use blr_sys::{PyObjectBase, PyTypeMarker};
use pyo3::{intern, prelude::*};

use crate::utils::pyx::{get_opt, scene_master_collection};
use crate::{error::BlError, result::Result, runtime::SessionAccess};

/// Recursively collects **every** `LayerCollection` node whose `.collection` is `target` into
/// `out`. Read-only: it does not mutate the tree, so the collection is a clean pass before any
/// `.exclude` write.
///
/// A single collection can be linked at several positions in the view-layer tree (a collection may
/// be a child of more than one parent), and each position is a distinct `LayerCollection` with its
/// own `.exclude`. Stopping at the first match — as this once did — would leave the collection
/// still included through the other branches, so the whole tree is walked.
fn collect_layer_nodes(
    access: SessionAccess<'_, '_>,
    node: &LayerCollection,
    target: &Collection,
    out: &mut Vec<LayerCollection>,
) -> Result<()> {
    let py = access.raw_python();
    if node.collection(py)?.bind(py).eq(target.bind(py))? {
        out.push(node.clone_ref(py));
    }
    for child in node.children(py)?.iter(py)? {
        collect_layer_nodes(access, &child, target, out)?;
    }
    Ok(())
}

/// Ergonomic collection management for the generated [`Collection`] newtype.
pub trait CollectionExt: Sized {
    /// Creates a new, empty collection named `name` (`bpy.data.collections.new`). The
    /// collection is NOT yet linked into any scene — call [`link_to_scene`](Self::link_to_scene)
    /// or `parent.link_child(&it)` to make it visible.
    fn new(access: SessionAccess<'_, '_>, name: &str) -> Result<Self>;

    /// Returns the collection named `name`, or `None` if there is none such
    /// (`bpy.data.collections.get`).
    fn try_from_name(access: SessionAccess<'_, '_>, name: &str) -> Result<Option<Self>>;
    /// Links `obj` into this collection (`self.objects.link(obj)`).
    fn link_object(&self, access: SessionAccess<'_, '_>, obj: &Object) -> Result<()>;
    /// Unlinks `obj` from this collection (`self.objects.unlink(obj)`).
    fn unlink_object(&self, access: SessionAccess<'_, '_>, obj: &Object) -> Result<()>;
    /// Nests `child` under this collection (`self.children.link(child)`).
    fn link_child(&self, access: SessionAccess<'_, '_>, child: &Collection) -> Result<()>;
    /// Un-nests `child` from this collection (`self.children.unlink(child)`).
    fn unlink_child(&self, access: SessionAccess<'_, '_>, child: &Collection) -> Result<()>;
    /// Links this collection into the active scene's master collection so it is visible.
    fn link_to_scene(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Sets whether this collection is excluded from `view_layer`, on **every** node where it
    /// appears in that view layer's tree — a collection linked under several parents has one
    /// independent exclusion per position, and all are set. Errors with [`BlError::ValueError`] if
    /// the collection is not in that view layer's tree at all (link it into the scene first).
    fn set_excluded(
        &self,
        access: SessionAccess<'_, '_>,
        view_layer: &ViewLayer,
        excluded: bool,
    ) -> Result<()>;
}

impl CollectionExt for Collection {
    fn new(access: SessionAccess<'_, '_>, name: &str) -> Result<Collection> {
        let py = access.raw_python();
        Ok(py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "collections"))?
            .call_method1(intern!(py, "new"), (name,))?
            .extract()?)
    }

    fn try_from_name(access: SessionAccess<'_, '_>, name: &str) -> Result<Option<Collection>> {
        let py = access.raw_python();
        let collections = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "collections"))?;
        get_opt(&collections, py, name)
    }

    fn link_object(&self, access: SessionAccess<'_, '_>, obj: &Object) -> Result<()> {
        let py = access.raw_python();
        self.bind(py)
            .getattr(intern!(py, "objects"))?
            .call_method1(intern!(py, "link"), (obj.bind(py),))?;
        Ok(())
    }

    fn unlink_object(&self, access: SessionAccess<'_, '_>, obj: &Object) -> Result<()> {
        let py = access.raw_python();
        self.bind(py)
            .getattr(intern!(py, "objects"))?
            .call_method1(intern!(py, "unlink"), (obj.bind(py),))?;
        Ok(())
    }

    fn link_child(&self, access: SessionAccess<'_, '_>, child: &Collection) -> Result<()> {
        let py = access.raw_python();
        self.bind(py)
            .getattr(intern!(py, "children"))?
            .call_method1(intern!(py, "link"), (child.bind(py),))?;
        Ok(())
    }

    fn unlink_child(&self, access: SessionAccess<'_, '_>, child: &Collection) -> Result<()> {
        let py = access.raw_python();
        self.bind(py)
            .getattr(intern!(py, "children"))?
            .call_method1(intern!(py, "unlink"), (child.bind(py),))?;
        Ok(())
    }

    fn link_to_scene(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.raw_python();
        scene_master_collection(py)?
            .getattr(intern!(py, "children"))?
            .call_method1(intern!(py, "link"), (self.bind(py),))?;
        Ok(())
    }

    fn set_excluded(
        &self,
        access: SessionAccess<'_, '_>,
        view_layer: &ViewLayer,
        excluded: bool,
    ) -> Result<()> {
        let py = access.raw_python();
        let root = view_layer.layer_collection(py)?;
        // Two-phase: collect every matching node read-only first, then write. Writing `.exclude`
        // triggers a Blender view-layer resync, so mutating mid-traversal could invalidate the
        // `.children` iterator; a clean collect pass avoids that.
        let mut nodes = Vec::new();
        collect_layer_nodes(access, &root, self, &mut nodes)?;
        if nodes.is_empty() {
            let name: String = view_layer
                .bind(py)
                .getattr(intern!(py, "name"))?
                .extract()?;
            return Err(BlError::ValueError(format!(
                "collection not found in view layer {name:?} (link it into the scene first)"
            )));
        }
        for node in &nodes {
            node.bind(py).setattr(intern!(py, "exclude"), excluded)?;
        }
        Ok(())
    }
}
