//! Safe node item collection facade.

use super::identity::{
    CollectionGeneration, CollectionIdentity, NodeLocator, capture_collection_identity,
    collection_generation, reacquire_node, retired_node_error, validate_item_kind,
};
use super::{ItemKind, NodeItemKey};
use crate::error::BlError;
use crate::result::Result;
use crate::runtime;
use crate::runtime::SessionAccess;
use pyo3::intern;
use pyo3::prelude::*;
use std::sync::Arc;

/// Opaque safe access to one dynamic node-item collection.
///
/// Unlike the generated `PyCollection<T>`, this collection never yields a generated item
/// wrapper. [`get`](Self::get) yields a generation-checked [`NodeItemKey`] instead.
#[derive(Debug)]
pub struct NodeItemCollection {
    pub(super) owner_tree: Py<PyAny>,
    pub(super) locator: NodeLocator,
    pub(super) collection_identity: CollectionIdentity,
    pub(super) generation: Arc<CollectionGeneration>,
    pub(super) kind: ItemKind,
}

impl NodeItemCollection {
    pub(super) fn from_node(
        node: &Bound<'_, PyAny>,
        attribute: &str,
        kind: ItemKind,
    ) -> Result<Self> {
        let (collection_identity, locator, owner_tree) =
            capture_collection_identity(node, attribute, kind)?;
        let generation = collection_generation(&collection_identity)?;
        Ok(Self {
            owner_tree,
            locator,
            collection_identity,
            generation,
            kind,
        })
    }

    pub(super) fn node<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyAny>> {
        // Epoch validation must precede binding the retained tree proxy. A document transition can
        // invalidate every Blender proxy, including the owner tree retained by this collection.
        let epoch = runtime::current_document_epoch()?;
        if epoch != self.collection_identity.node.epoch {
            return Err(BlError::StaleDocument {
                expected_epoch: self.collection_identity.node.epoch,
                actual_epoch: Some(epoch),
            });
        }
        // Rust-only, like the epoch check: the node may have been freed and its address reused.
        if self.generation.is_retired() {
            return Err(retired_node_error("node item collection"));
        }
        let tree = self.owner_tree.bind(py);
        let tree_session_uid: i64 = tree.getattr(intern!(py, "session_uid"))?.extract()?;
        if tree_session_uid != self.collection_identity.node.owner_session_uid {
            return Err(BlError::ValueError(
                "node item collection owner tree identity changed".into(),
            ));
        }
        reacquire_node(tree, &self.locator)
    }

    pub(super) fn collection<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyAny>> {
        let node = self.node(py)?;
        validate_item_kind(&node, self.collection_identity.attribute.name(), self.kind)?;
        Ok(node.getattr(self.collection_identity.attribute.name())?)
    }

    /// Returns the current number of items.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is ready or it changed since the
    /// collection was captured, [`BlError::ValueError`] if the node was removed through
    /// [`NodeTreeExt::remove_node`](super::super::NodeTreeExt::remove_node), the owner tree identity
    /// changed, or the node is no longer a member of it, and [`BlError::TypeError`] if the live
    /// node no longer has this collection's RNA type. Python errors from reading the collection
    /// are propagated.
    pub fn len(&self, access: SessionAccess<'_, '_>) -> Result<usize> {
        let py = access.checked_python()?;
        Ok(self.collection(py)?.len()?)
    }

    /// Returns whether the collection currently has no items.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Self::len`], including stale-document, owner-identity,
    /// removed-node, RNA-type, and Python collection-access errors.
    pub fn is_empty(&self, access: SessionAccess<'_, '_>) -> Result<bool> {
        self.len(access).map(|len| len == 0)
    }

    /// Returns a fresh key for `index`, or `None` when the index is out of range.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is ready or it changed since the
    /// collection was captured, [`BlError::ValueError`] if the node was removed through
    /// [`NodeTreeExt::remove_node`](super::super::NodeTreeExt::remove_node), the owner tree identity
    /// changed, or the node is no longer a member of it, and [`BlError::TypeError`] if the live
    /// node no longer has this collection's RNA type. Python errors from reading the collection
    /// are propagated.
    pub fn get(&self, access: SessionAccess<'_, '_>, index: usize) -> Result<Option<NodeItemKey>> {
        let py = access.checked_python()?;
        if index >= self.len(access)? {
            return Ok(None);
        }

        Ok(Some(NodeItemKey {
            owner_tree: self.owner_tree.clone_ref(py),
            locator: self.locator.clone(),
            collection_identity: self.collection_identity.clone(),
            generation: self.generation.current(),
            state: Arc::clone(&self.generation),
            index,
            kind: self.kind,
        }))
    }
}
/// Returns a safe item collection for `node.<attr>`.
pub(crate) fn items_collection(
    node: &Bound<'_, PyAny>,
    attr: &str,
    kind: ItemKind,
) -> Result<NodeItemCollection> {
    NodeItemCollection::from_node(node, attr, kind)
}
