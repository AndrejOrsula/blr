//! Ergonomics for Blender 5.2 geometry-bundle nodes — typed item management on
//! [`NodeCombineBundle`]/[`NodeSeparateBundle`].
//!
//! Each combine item adds one INPUT socket to the node; each separate item adds one OUTPUT
//! socket. Reading items back stays on the generated accessors
//! ([`NodeCombineBundleMethods::bundle_items`])
//! which return a read-only [`PyCollection`](blr_sys::PyCollection); the mutating
//! grammar (`new`/`remove`/`clear`/`move`) lives here. The single-item config nodes
//! ([`NodeGetBundleItem`], [`NodeStoreBundleItem`]) need no ext trait: the
//! [`SocketItemType`]/[`StructureType`](super::items::StructureType) `From` conversions make
//! their generated setters ergonomic directly
//! (`get.set_socket_type(py, &SocketItemType::Float.into())?`).
//!
//! The fixed-socket bundle nodes ([`GeometryNodeGetGeometryBundle`],
//! [`GeometryNodeSetGeometryBundle`], [`NodeJoinBundle`], [`NodeGetNestedBundlePaths`]) are plain
//! [`NodeTreeExt::add_node`](super::tree::NodeTreeExt::add_node) targets with no item surface.
//!
//! # Example
//!
//! ```no_run
//! use blr::prelude::*;
//! use blr::{GeometryNodeTree, NodeCombineBundle, SocketItemType, StructureType};
//!
//! pyo3::Python::initialize();
//! pyo3::Python::attach(|py| -> BlResult<()> {
//!     let _blend = BlendProject::empty(py)?;
//!     let tree = GeometryNodeTree::new(py, "Bundles")?;
//!     let combine = tree.add_node::<NodeCombineBundle>(py)?;
//!     let geo = combine.add_bundle_item(py, SocketItemType::Geometry, "geo")?;
//!     geo.set_structure_type(py, &StructureType::Single.into())?;
//!     Ok(())
//! })
//! .unwrap();
//! ```
use super::items::{
    items_clear, items_move, items_new, items_remove, items_remove_at, SocketItemType,
};
use crate::result::Result;
use blr_sys::bpy::types::{NodeCombineBundleMethods, NodeSeparateBundleMethods};
use blr_sys::PyObjectBase;
use pyo3::prelude::*;

// Re-exported (publicly) so callers can name the node/item types via `blr::types::...`.
pub use blr_sys::bpy::types::{
    GeometryNodeGetGeometryBundle, GeometryNodeSetGeometryBundle, NodeCombineBundle,
    NodeCombineBundleItem, NodeGetBundleItem, NodeGetNestedBundlePaths, NodeJoinBundle,
    NodeSeparateBundle, NodeSeparateBundleItem, NodeSocketBundle, NodeStoreBundleItem,
};

/// Item management for [`NodeCombineBundle`] (each item = one input socket).
pub trait NodeCombineBundleExt {
    /// Adds an item (`bundle_items.new`); the node gains a matching input socket.
    ///
    /// The returned item is valid only until the next mutation of this collection — see [the
    /// items module](super::items) for the validity rules.
    fn add_bundle_item(
        &self,
        py: Python<'_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeCombineBundleItem>;
    /// Removes `item` (`bundle_items.remove`).
    fn remove_bundle_item(&self, py: Python<'_>, item: &NodeCombineBundleItem) -> Result<()>;
    /// Removes the item at `index` (fetches a fresh handle via `bundle_items[index]`); the
    /// handle-free removal path — see [the items module](super::items) for why this matters when
    /// no live item handle exists.
    fn remove_bundle_item_at(&self, py: Python<'_>, index: usize) -> Result<()>;
    /// Removes all items (`bundle_items.clear`).
    fn clear_bundle_items(&self, py: Python<'_>) -> Result<()>;
    /// Moves the item at `from_index` to `to_index` (`bundle_items.move`).
    fn move_bundle_item(&self, py: Python<'_>, from_index: usize, to_index: usize) -> Result<()>;
}

impl<T: NodeCombineBundleMethods> NodeCombineBundleExt for T {
    fn add_bundle_item(
        &self,
        py: Python<'_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeCombineBundleItem> {
        items_new(
            self.__pyo3_obj().bind(py),
            py,
            "bundle_items",
            socket_type,
            name,
        )
    }

    fn remove_bundle_item(&self, py: Python<'_>, item: &NodeCombineBundleItem) -> Result<()> {
        items_remove(
            self.__pyo3_obj().bind(py),
            py,
            "bundle_items",
            item.bind(py),
        )
    }

    fn remove_bundle_item_at(&self, py: Python<'_>, index: usize) -> Result<()> {
        items_remove_at(self.__pyo3_obj().bind(py), py, "bundle_items", index)
    }

    fn clear_bundle_items(&self, py: Python<'_>) -> Result<()> {
        items_clear(self.__pyo3_obj().bind(py), py, "bundle_items")
    }

    fn move_bundle_item(&self, py: Python<'_>, from_index: usize, to_index: usize) -> Result<()> {
        items_move(
            self.__pyo3_obj().bind(py),
            py,
            "bundle_items",
            from_index,
            to_index,
        )
    }
}

/// Item management for [`NodeSeparateBundle`] (each item = one output socket).
pub trait NodeSeparateBundleExt {
    /// Adds an item (`bundle_items.new`); the node gains a matching output socket.
    ///
    /// The returned item is valid only until the next mutation of this collection — see [the
    /// items module](super::items) for the validity rules.
    fn add_bundle_item(
        &self,
        py: Python<'_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeSeparateBundleItem>;
    /// Removes `item` (`bundle_items.remove`).
    fn remove_bundle_item(&self, py: Python<'_>, item: &NodeSeparateBundleItem) -> Result<()>;
    /// Removes the item at `index` (fetches a fresh handle via `bundle_items[index]`); the
    /// handle-free removal path — see [the items module](super::items) for why this matters when
    /// no live item handle exists.
    fn remove_bundle_item_at(&self, py: Python<'_>, index: usize) -> Result<()>;
    /// Removes all items (`bundle_items.clear`).
    fn clear_bundle_items(&self, py: Python<'_>) -> Result<()>;
    /// Moves the item at `from_index` to `to_index` (`bundle_items.move`).
    fn move_bundle_item(&self, py: Python<'_>, from_index: usize, to_index: usize) -> Result<()>;
}

impl<T: NodeSeparateBundleMethods> NodeSeparateBundleExt for T {
    fn add_bundle_item(
        &self,
        py: Python<'_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeSeparateBundleItem> {
        items_new(
            self.__pyo3_obj().bind(py),
            py,
            "bundle_items",
            socket_type,
            name,
        )
    }

    fn remove_bundle_item(&self, py: Python<'_>, item: &NodeSeparateBundleItem) -> Result<()> {
        items_remove(
            self.__pyo3_obj().bind(py),
            py,
            "bundle_items",
            item.bind(py),
        )
    }

    fn remove_bundle_item_at(&self, py: Python<'_>, index: usize) -> Result<()> {
        items_remove_at(self.__pyo3_obj().bind(py), py, "bundle_items", index)
    }

    fn clear_bundle_items(&self, py: Python<'_>) -> Result<()> {
        items_clear(self.__pyo3_obj().bind(py), py, "bundle_items")
    }

    fn move_bundle_item(&self, py: Python<'_>, from_index: usize, to_index: usize) -> Result<()> {
        items_move(
            self.__pyo3_obj().bind(py),
            py,
            "bundle_items",
            from_index,
            to_index,
        )
    }
}
