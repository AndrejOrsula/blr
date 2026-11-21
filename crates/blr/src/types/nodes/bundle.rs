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
//! use blr::{
//!     BlendProject, BlenderSession, GeometryNodeTree, NodeCombineBundle, NodeCombineBundleExt,
//!     NodeTreeExt, NodeTreeNewExt, SocketItemType, StructureType,
//! };
//!
//! fn main() -> blr::BlResult<()> {
//!     let session = BlenderSession::initialize()?;
//!     let _blend = BlendProject::empty(&session)?;
//!     session.with_python(|access| {
//!         let tree = GeometryNodeTree::try_new(access, "Bundles")?;
//!         let combine = tree.add_node::<NodeCombineBundle>(access)?;
//!         let geo = combine.add_bundle_item(access, SocketItemType::Geometry, "geo")?;
//!         geo.set_structure_type(access, StructureType::Single)?;
//!         Ok(())
//!     })?;
//!     Ok(())
//! }
//! ```
use super::items;
use super::items::{ItemKind, NodeItemCollection, NodeItemKey, SocketItemType};
use crate::result::Result;
use crate::runtime::SessionAccess;
use blr_sys::bpy::types::{NodeCombineBundleMethods, NodeSeparateBundleMethods};

// Re-exported (publicly) so callers can name the node/item types via `blr::types::...`.
pub use blr_sys::bpy::types::{
    GeometryNodeGetGeometryBundle, GeometryNodeSetGeometryBundle, NodeCombineBundle,
    NodeGetBundleItem, NodeGetNestedBundlePaths, NodeJoinBundle, NodeSeparateBundle,
    NodeSocketBundle, NodeStoreBundleItem,
};

/// Item management for [`NodeCombineBundle`] (each item = one input socket).
pub trait NodeCombineBundleExt {
    /// Returns the safe dynamic item collection. Its [`NodeItemCollection::get`] method yields
    /// generation-checked [`NodeItemKey`] values rather than generated item wrappers.
    ///
    /// # Errors
    ///
    /// Returns `BlError::StaleDocument` when no document is ready, and `BlError::ValueError` or
    /// `BlError::TypeError` when the node's RNA type, `bundle_items` collection, or tree membership
    /// cannot be proven; a failed Python read of the node is returned as `BlError::PyError`.
    fn bundle_items(&self, access: SessionAccess<'_, '_>) -> Result<NodeItemCollection>;
    /// Adds an item (`bundle_items.new`); the node gains a matching input socket.
    ///
    /// The returned key is rejected after any mutation of this collection — see [the items
    /// module](super::items) for the validity rules.
    ///
    /// # Errors
    ///
    /// Returns `BlError::StaleDocument` when no document is ready, and `BlError::ValueError` or
    /// `BlError::TypeError` when the node's RNA type, `bundle_items` collection, or tree membership
    /// cannot be proven; a failed Python read before dispatch is returned as `BlError::PyError`.
    /// Once `bundle_items.new` is dispatched, a Blender error, a missing item, or a readback
    /// mismatch is returned as `BlError::PartialMutation`, or as `BlError::PrimaryAndCleanup` when
    /// removing the created item also fails. When `new` raises or returns no item, nothing is
    /// removed: Blender may already have added the item.
    fn add_bundle_item(
        &self,
        access: SessionAccess<'_, '_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeItemKey>;
    /// Removes `item` (`bundle_items.remove`).
    ///
    /// # Errors
    ///
    /// Returns `BlError::StaleDocument` when the document changed since `item` was issued or none
    /// is ready, `BlError::TypeError` when `item` belongs to another item family, and
    /// `BlError::ValueError` when `item` is stale, belongs to another collection, or the node
    /// cannot be proven; Python read failures before dispatch, including an out-of-range item
    /// index, are returned as `BlError::PyError`. Once `bundle_items.remove` is dispatched, a
    /// Blender error or a failed collection readback is returned as `BlError::PartialMutation`.
    fn remove_bundle_item(&self, access: SessionAccess<'_, '_>, item: &NodeItemKey) -> Result<()>;
    /// Removes the item at `index` (fetches a fresh handle via `bundle_items[index]`); the
    /// handle-free removal path — see [the items module](super::items) for why this matters when
    /// no live item handle exists.
    ///
    /// # Errors
    ///
    /// Returns `BlError::StaleDocument` when no document is ready, and `BlError::ValueError` or
    /// `BlError::TypeError` when the node's RNA type, `bundle_items` collection, or tree membership
    /// cannot be proven; Python read failures before dispatch, including an `index` outside the
    /// collection, are returned as `BlError::PyError`. Once `bundle_items.remove` is dispatched, a
    /// Blender error or a failed collection readback is returned as `BlError::PartialMutation`.
    fn remove_bundle_item_at(&self, access: SessionAccess<'_, '_>, index: usize) -> Result<()>;
    /// Removes all items (`bundle_items.clear`).
    ///
    /// # Errors
    ///
    /// Returns `BlError::StaleDocument` when no document is ready, and `BlError::ValueError` or
    /// `BlError::TypeError` when the node's RNA type, `bundle_items` collection, or tree membership
    /// cannot be proven; a failed Python read before dispatch is returned as `BlError::PyError`.
    /// Once `bundle_items.clear` is dispatched, a Blender error or a failed collection readback is
    /// returned as `BlError::PartialMutation`.
    fn clear_bundle_items(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Moves the item at `from_index` to `to_index` (`bundle_items.move`).
    ///
    /// # Errors
    ///
    /// Returns `BlError::StaleDocument` when no document is ready, and `BlError::ValueError` or
    /// `BlError::TypeError` when the node's RNA type, `bundle_items` collection, or tree membership
    /// cannot be proven, or `BlError::ValueError` when `from_index` or `to_index` is outside the
    /// collection; a failed Python read before dispatch is returned as `BlError::PyError`. Once
    /// `bundle_items.move` is dispatched, a Blender error or a failed collection readback is
    /// returned as `BlError::PartialMutation`.
    fn move_bundle_item(
        &self,
        access: SessionAccess<'_, '_>,
        from_index: usize,
        to_index: usize,
    ) -> Result<()>;
}

impl<T: NodeCombineBundleMethods> NodeCombineBundleExt for T {
    fn bundle_items(&self, access: SessionAccess<'_, '_>) -> Result<NodeItemCollection> {
        let py = access.checked_python()?;
        items::items_collection(
            self.__pyo3_obj().bind(py),
            "bundle_items",
            ItemKind::NodeCombineBundle,
        )
    }

    fn add_bundle_item(
        &self,
        access: SessionAccess<'_, '_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeItemKey> {
        let py = access.checked_python()?;
        items::items_new(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "bundle_items",
            socket_type,
            name,
            ItemKind::NodeCombineBundle,
        )
    }

    fn remove_bundle_item(&self, access: SessionAccess<'_, '_>, item: &NodeItemKey) -> Result<()> {
        let py = access.checked_python()?;
        items::items_remove(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "bundle_items",
            item,
            ItemKind::NodeCombineBundle,
        )
    }

    fn remove_bundle_item_at(&self, access: SessionAccess<'_, '_>, index: usize) -> Result<()> {
        let py = access.checked_python()?;
        items::items_remove_at(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "bundle_items",
            index,
            ItemKind::NodeCombineBundle,
        )
    }

    fn clear_bundle_items(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.checked_python()?;
        items::items_clear(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "bundle_items",
            ItemKind::NodeCombineBundle,
        )
    }

    fn move_bundle_item(
        &self,
        access: SessionAccess<'_, '_>,
        from_index: usize,
        to_index: usize,
    ) -> Result<()> {
        let py = access.checked_python()?;
        items::items_move(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "bundle_items",
            from_index,
            to_index,
            ItemKind::NodeCombineBundle,
        )
    }
}

/// Item management for [`NodeSeparateBundle`] (each item = one output socket).
pub trait NodeSeparateBundleExt {
    /// Returns the safe dynamic item collection. Its [`NodeItemCollection::get`] method yields
    /// generation-checked [`NodeItemKey`] values rather than generated item wrappers.
    ///
    /// # Errors
    ///
    /// Returns `BlError::StaleDocument` when no document is ready, and `BlError::ValueError` or
    /// `BlError::TypeError` when the node's RNA type, `bundle_items` collection, or tree membership
    /// cannot be proven; a failed Python read of the node is returned as `BlError::PyError`.
    fn bundle_items(&self, access: SessionAccess<'_, '_>) -> Result<NodeItemCollection>;
    /// Adds an item (`bundle_items.new`); the node gains a matching output socket.
    ///
    /// The returned key is rejected after any mutation of this collection — see [the items
    /// module](super::items) for the validity rules.
    ///
    /// # Errors
    ///
    /// Returns `BlError::StaleDocument` when no document is ready, and `BlError::ValueError` or
    /// `BlError::TypeError` when the node's RNA type, `bundle_items` collection, or tree membership
    /// cannot be proven; a failed Python read before dispatch is returned as `BlError::PyError`.
    /// Once `bundle_items.new` is dispatched, a Blender error, a missing item, or a readback
    /// mismatch is returned as `BlError::PartialMutation`, or as `BlError::PrimaryAndCleanup` when
    /// removing the created item also fails. When `new` raises or returns no item, nothing is
    /// removed: Blender may already have added the item.
    fn add_bundle_item(
        &self,
        access: SessionAccess<'_, '_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeItemKey>;
    /// Removes `item` (`bundle_items.remove`).
    ///
    /// # Errors
    ///
    /// Returns `BlError::StaleDocument` when the document changed since `item` was issued or none
    /// is ready, `BlError::TypeError` when `item` belongs to another item family, and
    /// `BlError::ValueError` when `item` is stale, belongs to another collection, or the node
    /// cannot be proven; Python read failures before dispatch, including an out-of-range item
    /// index, are returned as `BlError::PyError`. Once `bundle_items.remove` is dispatched, a
    /// Blender error or a failed collection readback is returned as `BlError::PartialMutation`.
    fn remove_bundle_item(&self, access: SessionAccess<'_, '_>, item: &NodeItemKey) -> Result<()>;
    /// Removes the item at `index` (fetches a fresh handle via `bundle_items[index]`); the
    /// handle-free removal path — see [the items module](super::items) for why this matters when
    /// no live item handle exists.
    ///
    /// # Errors
    ///
    /// Returns `BlError::StaleDocument` when no document is ready, and `BlError::ValueError` or
    /// `BlError::TypeError` when the node's RNA type, `bundle_items` collection, or tree membership
    /// cannot be proven; Python read failures before dispatch, including an `index` outside the
    /// collection, are returned as `BlError::PyError`. Once `bundle_items.remove` is dispatched, a
    /// Blender error or a failed collection readback is returned as `BlError::PartialMutation`.
    fn remove_bundle_item_at(&self, access: SessionAccess<'_, '_>, index: usize) -> Result<()>;
    /// Removes all items (`bundle_items.clear`).
    ///
    /// # Errors
    ///
    /// Returns `BlError::StaleDocument` when no document is ready, and `BlError::ValueError` or
    /// `BlError::TypeError` when the node's RNA type, `bundle_items` collection, or tree membership
    /// cannot be proven; a failed Python read before dispatch is returned as `BlError::PyError`.
    /// Once `bundle_items.clear` is dispatched, a Blender error or a failed collection readback is
    /// returned as `BlError::PartialMutation`.
    fn clear_bundle_items(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Moves the item at `from_index` to `to_index` (`bundle_items.move`).
    ///
    /// # Errors
    ///
    /// Returns `BlError::StaleDocument` when no document is ready, and `BlError::ValueError` or
    /// `BlError::TypeError` when the node's RNA type, `bundle_items` collection, or tree membership
    /// cannot be proven, or `BlError::ValueError` when `from_index` or `to_index` is outside the
    /// collection; a failed Python read before dispatch is returned as `BlError::PyError`. Once
    /// `bundle_items.move` is dispatched, a Blender error or a failed collection readback is
    /// returned as `BlError::PartialMutation`.
    fn move_bundle_item(
        &self,
        access: SessionAccess<'_, '_>,
        from_index: usize,
        to_index: usize,
    ) -> Result<()>;
}

impl<T: NodeSeparateBundleMethods> NodeSeparateBundleExt for T {
    fn bundle_items(&self, access: SessionAccess<'_, '_>) -> Result<NodeItemCollection> {
        let py = access.checked_python()?;
        items::items_collection(
            self.__pyo3_obj().bind(py),
            "bundle_items",
            ItemKind::NodeSeparateBundle,
        )
    }

    fn add_bundle_item(
        &self,
        access: SessionAccess<'_, '_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeItemKey> {
        let py = access.checked_python()?;
        items::items_new(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "bundle_items",
            socket_type,
            name,
            ItemKind::NodeSeparateBundle,
        )
    }

    fn remove_bundle_item(&self, access: SessionAccess<'_, '_>, item: &NodeItemKey) -> Result<()> {
        let py = access.checked_python()?;
        items::items_remove(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "bundle_items",
            item,
            ItemKind::NodeSeparateBundle,
        )
    }

    fn remove_bundle_item_at(&self, access: SessionAccess<'_, '_>, index: usize) -> Result<()> {
        let py = access.checked_python()?;
        items::items_remove_at(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "bundle_items",
            index,
            ItemKind::NodeSeparateBundle,
        )
    }

    fn clear_bundle_items(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.checked_python()?;
        items::items_clear(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "bundle_items",
            ItemKind::NodeSeparateBundle,
        )
    }

    fn move_bundle_item(
        &self,
        access: SessionAccess<'_, '_>,
        from_index: usize,
        to_index: usize,
    ) -> Result<()> {
        let py = access.checked_python()?;
        items::items_move(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "bundle_items",
            from_index,
            to_index,
            ItemKind::NodeSeparateBundle,
        )
    }
}
