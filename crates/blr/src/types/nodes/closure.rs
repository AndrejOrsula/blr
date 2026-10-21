//! Ergonomics for Blender 5.2 closure nodes — zone pairing and signature/item management.
//!
//! A closure is defined by a paired [`NodeClosureInput`]/[`NodeClosureOutput`] zone
//! ([`NodeTreeClosureExt::add_closure_zone`]). Its signature (parameter list) lives entirely on
//! the OUTPUT node: [`NodeClosureOutputExt::add_input_item`]/[`add_output_item`] (RNA design —
//! the input node only mirrors the paired signature). A closure is consumed by
//! [`NodeEvaluateClosure`], whose call-site items mirror the same grammar
//! ([`NodeEvaluateClosureExt`]), or converted to a list by [`GeometryNodeClosureToList`]
//! ([`GeometryNodeClosureToListExt`]). Item socket types include
//! [`SocketItemType::Bundle`] and [`SocketItemType::Closure`], so signatures nest.
//!
//! [`add_output_item`]: NodeClosureOutputExt::add_output_item
//!
//! # Example
//!
//! ```no_run
//! use blr::prelude::*;
//! use blr::{GeometryNodeTree, NodeEvaluateClosure, SocketItemType};
//!
//! let session = BlenderSession::initialize().unwrap();
//! let _blend = BlendProject::empty(&session).unwrap();
//! session
//!     .with_python(|access| {
//!         let tree = GeometryNodeTree::new(access, "Closures")?;
//!
//!         // Zone pairing: the input/output node pair defines the closure.
//!         let (cin, cout) = tree.add_closure_zone(access)?;
//!         // `name` is an explicit generated-layer accessor.
//!         let py = access.raw_python();
//!         assert_eq!(cin.paired_output_node(access)?.name(py)?, cout.name(py)?);
//!
//!         // Signature editing lives on the OUTPUT node.
//!         cout.add_input_item(access, SocketItemType::Geometry, "geo")?;
//!         cout.add_output_item(access, SocketItemType::Geometry, "out")?;
//!
//!         // Call-site items on NodeEvaluateClosure mirror the same grammar.
//!         let eval = tree.add_node::<NodeEvaluateClosure>(access)?;
//!         eval.add_input_item(access, SocketItemType::Geometry, "geo")?;
//!         eval.add_output_item(access, SocketItemType::Geometry, "out")?;
//!         Ok(())
//!     })
//!     .unwrap();
//! ```
use super::items::{
    ItemKind, NodeItemCollection, NodeItemKey, SocketItemType, items_clear, items_collection,
    items_move, items_new, items_remove, items_remove_at,
};
use super::tree::NodeTreeExt;
use crate::utils::transaction;
use crate::{error::BlError, result::Result, runtime::SessionAccess};
use blr_sys::bpy::types::{
    GeometryNodeClosureToListMethods, NodeClosureInputMethods, NodeClosureOutputMethods,
    NodeEvaluateClosureMethods, NodeTreeMethods,
};
use blr_sys::bpy::types::{GeometryNodeTree, NodeTree, ShaderNodeTree};
use blr_sys::{PyObjectBase, PyTypeMarker};

// Re-exported (publicly) so callers can name the node/item types via `blr::types::...`.
pub use blr_sys::bpy::types::{
    GeometryNodeClosureToList, NodeClosureInput, NodeClosureOutput, NodeEvaluateClosure,
    NodeSocketClosure,
};

/// Closure-zone creation on geometry, shader, or dynamically typed node trees.
pub trait NodeTreeClosureExt {
    /// Adds a paired [`NodeClosureInput`]/[`NodeClosureOutput`] zone. Errors with
    /// [`BlError::ValueError`] if Blender declines the pairing.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::PartialMutation`] if adding either node or the pairing call fails, and
    /// [`BlError::ValueError`] if Blender declines pairing the closure input with the closure
    /// output. Nodes already added are removed before the error is returned; a failed removal is
    /// reported alongside it.
    fn add_closure_zone(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<(NodeClosureInput, NodeClosureOutput)>;
}

fn add_closure_zone<T: NodeTreeMethods>(
    tree: &T,
    access: SessionAccess<'_, '_>,
) -> Result<(NodeClosureInput, NodeClosureOutput)> {
    let py = access.checked_python()?;
    transaction::run("add closure zone", |runner| {
        let input: NodeClosureInput = runner.non_restorable_step(|| tree.add_node(access))?;
        let rollback_input = input.clone_ref(py);
        runner.register_rollback(move || tree.remove_node(access, rollback_input.as_ref()));

        let output: NodeClosureOutput = runner.non_restorable_step(|| tree.add_node(access))?;
        let rollback_output = output.clone_ref(py);
        runner.register_rollback(move || tree.remove_node(access, rollback_output.as_ref()));

        let paired = runner.non_restorable_step(|| {
            let result = input.pair_with_output(py, output.as_ref());
            crate::types::objects::mesh_geometry::invalidate_all_evaluated_mesh_slots();
            result.map_err(Into::into)
        })?;
        if !paired {
            return Err(BlError::ValueError(
                "pairing NodeClosureInput with NodeClosureOutput was declined".to_string(),
            ));
        }
        Ok((input, output))
    })
}

macro_rules! impl_closure_zone {
    ($($tree:ty),+ $(,)?) => {$(
        impl NodeTreeClosureExt for $tree {
            fn add_closure_zone(
                &self,
                access: SessionAccess<'_, '_>,
            ) -> Result<(NodeClosureInput, NodeClosureOutput)> {
                add_closure_zone(self, access)
            }
        }
    )+};
}

impl_closure_zone!(GeometryNodeTree, ShaderNodeTree, NodeTree);

/// Typed pairing read-back for [`NodeClosureInput`].
pub trait NodeClosureInputExt {
    /// The paired output node, downcast to the concrete [`NodeClosureOutput`] (the generated
    /// [`paired_output`](NodeClosureInputMethods::paired_output) returns the bare
    /// `Option<Node>`). Errors with [`BlError::ValueError`] if the node is unpaired.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if the node is unpaired, and propagates Python exceptions
    /// from reading the pair or downcasting it to [`NodeClosureOutput`].
    fn paired_output_node(&self, access: SessionAccess<'_, '_>) -> Result<NodeClosureOutput>;
}

impl<T: NodeClosureInputMethods> NodeClosureInputExt for T {
    fn paired_output_node(&self, access: SessionAccess<'_, '_>) -> Result<NodeClosureOutput> {
        let py = access.checked_python()?;
        Ok(self
            .paired_output(py)?
            .ok_or_else(|| {
                BlError::ValueError(
                    "NodeClosureInput is not paired with a NodeClosureOutput".to_string(),
                )
            })?
            .downcast::<NodeClosureOutput>(py)?)
    }
}

/// Signature editing for [`NodeClosureOutput`] — the closure's parameter list lives here.
pub trait NodeClosureOutputExt {
    /// Returns the safe input-item collection; reads yield generation-checked keys.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is current, [`BlError::TypeError`] if this
    /// is not a `NodeClosureOutput` node, and [`BlError::ValueError`] if the node is no longer a
    /// member of its owning node tree. Python exceptions from the identity readback are propagated.
    fn input_items(&self, access: SessionAccess<'_, '_>) -> Result<NodeItemCollection>;
    /// Returns the safe output-item collection; reads yield generation-checked keys.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is current, [`BlError::TypeError`] if this
    /// is not a `NodeClosureOutput` node, and [`BlError::ValueError`] if the node is no longer a
    /// member of its owning node tree. Python exceptions from the identity readback are propagated.
    fn output_items(&self, access: SessionAccess<'_, '_>) -> Result<NodeItemCollection>;
    /// Adds a closure INPUT parameter (`input_items.new`).
    ///
    /// The returned key is rejected after any mutation of this collection — see [the items
    /// module](super::items) for the validity rules.
    ///
    /// # Errors
    ///
    /// Returns the [`input_items`](Self::input_items) preflight errors without mutating. Once
    /// `input_items.new` is dispatched, every failure is reported as [`BlError::PartialMutation`].
    /// When `new` returns an item and a later readback (a missing item, a socket-type mismatch
    /// or any other collection change) fails, that item is removed again and a failed removal is
    /// reported alongside the error. When `new` raises or returns no item, nothing is removed:
    /// Blender may already have added the item.
    fn add_input_item(
        &self,
        access: SessionAccess<'_, '_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeItemKey>;
    /// Adds a closure OUTPUT parameter (`output_items.new`).
    ///
    /// The returned key is rejected after any mutation of this collection — see [the items
    /// module](super::items) for the validity rules.
    ///
    /// # Errors
    ///
    /// Returns the [`output_items`](Self::output_items) preflight errors without mutating. Once
    /// `output_items.new` is dispatched, every failure is reported as [`BlError::PartialMutation`].
    /// When `new` returns an item and a later readback (a missing item, a socket-type mismatch
    /// or any other collection change) fails, that item is removed again and a failed removal is
    /// reported alongside the error. When `new` raises or returns no item, nothing is removed:
    /// Blender may already have added the item.
    fn add_output_item(
        &self,
        access: SessionAccess<'_, '_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeItemKey>;
    /// Removes an input parameter (`input_items.remove`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if `item` was issued for another document, and
    /// [`BlError::TypeError`] or [`BlError::ValueError`] if it belongs to another item family or
    /// collection or was invalidated by a later mutation, plus the
    /// [`input_items`](Self::input_items) preflight errors. Once `input_items.remove` is
    /// dispatched, a Python error or unexpected remaining items are reported as
    /// [`BlError::PartialMutation`].
    fn remove_input_item(&self, access: SessionAccess<'_, '_>, item: &NodeItemKey) -> Result<()>;
    /// Removes an output parameter (`output_items.remove`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if `item` was issued for another document, and
    /// [`BlError::TypeError`] or [`BlError::ValueError`] if it belongs to another item family or
    /// collection or was invalidated by a later mutation, plus the
    /// [`output_items`](Self::output_items) preflight errors. Once `output_items.remove` is
    /// dispatched, a Python error or unexpected remaining items are reported as
    /// [`BlError::PartialMutation`].
    fn remove_output_item(&self, access: SessionAccess<'_, '_>, item: &NodeItemKey) -> Result<()>;
    /// Removes the input parameter at `index` (fetches a fresh handle via `input_items[index]`);
    /// the handle-free removal path — see [the items module](super::items) for why this matters
    /// when no live item handle exists.
    ///
    /// # Errors
    ///
    /// Returns the [`input_items`](Self::input_items) preflight errors and propagates Python's
    /// `IndexError` if `index` is out of range. Once `input_items.remove` is dispatched, a Python
    /// error or unexpected remaining items are reported as [`BlError::PartialMutation`].
    fn remove_input_item_at(&self, access: SessionAccess<'_, '_>, index: usize) -> Result<()>;
    /// Removes the output parameter at `index` (fetches a fresh handle via `output_items[index]`);
    /// the handle-free removal path — see [the items module](super::items) for why this matters
    /// when no live item handle exists.
    ///
    /// # Errors
    ///
    /// Returns the [`output_items`](Self::output_items) preflight errors and propagates Python's
    /// `IndexError` if `index` is out of range. Once `output_items.remove` is dispatched, a Python
    /// error or unexpected remaining items are reported as [`BlError::PartialMutation`].
    fn remove_output_item_at(&self, access: SessionAccess<'_, '_>, index: usize) -> Result<()>;
    /// Removes all input parameters (`input_items.clear`).
    ///
    /// # Errors
    ///
    /// Returns the [`input_items`](Self::input_items) preflight errors. Once `input_items.clear` is
    /// dispatched, a Python error or any item left in the collection is reported as
    /// [`BlError::PartialMutation`].
    fn clear_input_items(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Removes all output parameters (`output_items.clear`).
    ///
    /// # Errors
    ///
    /// Returns the [`output_items`](Self::output_items) preflight errors. Once `output_items.clear`
    /// is dispatched, a Python error or any item left in the collection is reported as
    /// [`BlError::PartialMutation`].
    fn clear_output_items(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Reorders input parameters (`input_items.move`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if either index is outside the collection, plus the
    /// [`input_items`](Self::input_items) preflight errors. Once `input_items.move` is dispatched,
    /// a Python error or an unexpected item order is reported as [`BlError::PartialMutation`].
    fn move_input_item(
        &self,
        access: SessionAccess<'_, '_>,
        from_index: usize,
        to_index: usize,
    ) -> Result<()>;
    /// Reorders output parameters (`output_items.move`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if either index is outside the collection, plus the
    /// [`output_items`](Self::output_items) preflight errors. Once `output_items.move` is
    /// dispatched, a Python error or an unexpected item order is reported as
    /// [`BlError::PartialMutation`].
    fn move_output_item(
        &self,
        access: SessionAccess<'_, '_>,
        from_index: usize,
        to_index: usize,
    ) -> Result<()>;
}

impl<T: NodeClosureOutputMethods> NodeClosureOutputExt for T {
    fn input_items(&self, access: SessionAccess<'_, '_>) -> Result<NodeItemCollection> {
        let py = access.checked_python()?;
        items_collection(
            self.__pyo3_obj().bind(py),
            "input_items",
            ItemKind::NodeClosureInput,
        )
    }

    fn output_items(&self, access: SessionAccess<'_, '_>) -> Result<NodeItemCollection> {
        let py = access.checked_python()?;
        items_collection(
            self.__pyo3_obj().bind(py),
            "output_items",
            ItemKind::NodeClosureOutput,
        )
    }

    fn add_input_item(
        &self,
        access: SessionAccess<'_, '_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeItemKey> {
        let py = access.checked_python()?;
        items_new(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "input_items",
            socket_type,
            name,
            ItemKind::NodeClosureInput,
        )
    }

    fn add_output_item(
        &self,
        access: SessionAccess<'_, '_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeItemKey> {
        let py = access.checked_python()?;
        items_new(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "output_items",
            socket_type,
            name,
            ItemKind::NodeClosureOutput,
        )
    }

    fn remove_input_item(&self, access: SessionAccess<'_, '_>, item: &NodeItemKey) -> Result<()> {
        let py = access.checked_python()?;
        items_remove(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "input_items",
            item,
            ItemKind::NodeClosureInput,
        )
    }

    fn remove_output_item(&self, access: SessionAccess<'_, '_>, item: &NodeItemKey) -> Result<()> {
        let py = access.checked_python()?;
        items_remove(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "output_items",
            item,
            ItemKind::NodeClosureOutput,
        )
    }

    fn remove_input_item_at(&self, access: SessionAccess<'_, '_>, index: usize) -> Result<()> {
        let py = access.checked_python()?;
        items_remove_at(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "input_items",
            index,
            ItemKind::NodeClosureInput,
        )
    }

    fn remove_output_item_at(&self, access: SessionAccess<'_, '_>, index: usize) -> Result<()> {
        let py = access.checked_python()?;
        items_remove_at(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "output_items",
            index,
            ItemKind::NodeClosureOutput,
        )
    }

    fn clear_input_items(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.checked_python()?;
        items_clear(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "input_items",
            ItemKind::NodeClosureInput,
        )
    }

    fn clear_output_items(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.checked_python()?;
        items_clear(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "output_items",
            ItemKind::NodeClosureOutput,
        )
    }

    fn move_input_item(
        &self,
        access: SessionAccess<'_, '_>,
        from_index: usize,
        to_index: usize,
    ) -> Result<()> {
        let py = access.checked_python()?;
        items_move(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "input_items",
            from_index,
            to_index,
            ItemKind::NodeClosureInput,
        )
    }

    fn move_output_item(
        &self,
        access: SessionAccess<'_, '_>,
        from_index: usize,
        to_index: usize,
    ) -> Result<()> {
        let py = access.checked_python()?;
        items_move(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "output_items",
            from_index,
            to_index,
            ItemKind::NodeClosureOutput,
        )
    }
}

/// Call-site item editing for [`NodeEvaluateClosure`] (mirrors [`NodeClosureOutputExt`]).
pub trait NodeEvaluateClosureExt {
    /// Returns the safe input-item collection; reads yield generation-checked keys.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is current, [`BlError::TypeError`] if this
    /// is not a `NodeEvaluateClosure` node, and [`BlError::ValueError`] if the node is no longer a
    /// member of its owning node tree. Python exceptions from the identity readback are propagated.
    fn input_items(&self, access: SessionAccess<'_, '_>) -> Result<NodeItemCollection>;
    /// Returns the safe output-item collection; reads yield generation-checked keys.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is current, [`BlError::TypeError`] if this
    /// is not a `NodeEvaluateClosure` node, and [`BlError::ValueError`] if the node is no longer a
    /// member of its owning node tree. Python exceptions from the identity readback are propagated.
    fn output_items(&self, access: SessionAccess<'_, '_>) -> Result<NodeItemCollection>;
    /// Adds a call-site INPUT item (`input_items.new`).
    ///
    /// The returned key is rejected after any mutation of this collection — see [the items
    /// module](super::items) for the validity rules.
    ///
    /// # Errors
    ///
    /// Returns the [`input_items`](Self::input_items) preflight errors without mutating. Once
    /// `input_items.new` is dispatched, every failure is reported as [`BlError::PartialMutation`].
    /// When `new` returns an item and a later readback (a missing item, a socket-type mismatch
    /// or any other collection change) fails, that item is removed again and a failed removal is
    /// reported alongside the error. When `new` raises or returns no item, nothing is removed:
    /// Blender may already have added the item.
    fn add_input_item(
        &self,
        access: SessionAccess<'_, '_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeItemKey>;
    /// Adds a call-site OUTPUT item (`output_items.new`).
    ///
    /// The returned key is rejected after any mutation of this collection — see [the items
    /// module](super::items) for the validity rules.
    ///
    /// # Errors
    ///
    /// Returns the [`output_items`](Self::output_items) preflight errors without mutating. Once
    /// `output_items.new` is dispatched, every failure is reported as [`BlError::PartialMutation`].
    /// When `new` returns an item and a later readback (a missing item, a socket-type mismatch
    /// or any other collection change) fails, that item is removed again and a failed removal is
    /// reported alongside the error. When `new` raises or returns no item, nothing is removed:
    /// Blender may already have added the item.
    fn add_output_item(
        &self,
        access: SessionAccess<'_, '_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeItemKey>;
    /// Removes an input item (`input_items.remove`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if `item` was issued for another document, and
    /// [`BlError::TypeError`] or [`BlError::ValueError`] if it belongs to another item family or
    /// collection or was invalidated by a later mutation, plus the
    /// [`input_items`](Self::input_items) preflight errors. Once `input_items.remove` is
    /// dispatched, a Python error or unexpected remaining items are reported as
    /// [`BlError::PartialMutation`].
    fn remove_input_item(&self, access: SessionAccess<'_, '_>, item: &NodeItemKey) -> Result<()>;
    /// Removes an output item (`output_items.remove`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if `item` was issued for another document, and
    /// [`BlError::TypeError`] or [`BlError::ValueError`] if it belongs to another item family or
    /// collection or was invalidated by a later mutation, plus the
    /// [`output_items`](Self::output_items) preflight errors. Once `output_items.remove` is
    /// dispatched, a Python error or unexpected remaining items are reported as
    /// [`BlError::PartialMutation`].
    fn remove_output_item(&self, access: SessionAccess<'_, '_>, item: &NodeItemKey) -> Result<()>;
    /// Removes the input item at `index` (fetches a fresh handle via `input_items[index]`); the
    /// handle-free removal path — see [the items module](super::items) for why this matters when
    /// no live item handle exists.
    ///
    /// # Errors
    ///
    /// Returns the [`input_items`](Self::input_items) preflight errors and propagates Python's
    /// `IndexError` if `index` is out of range. Once `input_items.remove` is dispatched, a Python
    /// error or unexpected remaining items are reported as [`BlError::PartialMutation`].
    fn remove_input_item_at(&self, access: SessionAccess<'_, '_>, index: usize) -> Result<()>;
    /// Removes the output item at `index` (fetches a fresh handle via `output_items[index]`); the
    /// handle-free removal path — see [the items module](super::items) for why this matters when
    /// no live item handle exists.
    ///
    /// # Errors
    ///
    /// Returns the [`output_items`](Self::output_items) preflight errors and propagates Python's
    /// `IndexError` if `index` is out of range. Once `output_items.remove` is dispatched, a Python
    /// error or unexpected remaining items are reported as [`BlError::PartialMutation`].
    fn remove_output_item_at(&self, access: SessionAccess<'_, '_>, index: usize) -> Result<()>;
    /// Removes all input items (`input_items.clear`).
    ///
    /// # Errors
    ///
    /// Returns the [`input_items`](Self::input_items) preflight errors. Once `input_items.clear` is
    /// dispatched, a Python error or any item left in the collection is reported as
    /// [`BlError::PartialMutation`].
    fn clear_input_items(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Removes all output items (`output_items.clear`).
    ///
    /// # Errors
    ///
    /// Returns the [`output_items`](Self::output_items) preflight errors. Once `output_items.clear`
    /// is dispatched, a Python error or any item left in the collection is reported as
    /// [`BlError::PartialMutation`].
    fn clear_output_items(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Reorders input items (`input_items.move`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if either index is outside the collection, plus the
    /// [`input_items`](Self::input_items) preflight errors. Once `input_items.move` is dispatched,
    /// a Python error or an unexpected item order is reported as [`BlError::PartialMutation`].
    fn move_input_item(
        &self,
        access: SessionAccess<'_, '_>,
        from_index: usize,
        to_index: usize,
    ) -> Result<()>;
    /// Reorders output items (`output_items.move`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if either index is outside the collection, plus the
    /// [`output_items`](Self::output_items) preflight errors. Once `output_items.move` is
    /// dispatched, a Python error or an unexpected item order is reported as
    /// [`BlError::PartialMutation`].
    fn move_output_item(
        &self,
        access: SessionAccess<'_, '_>,
        from_index: usize,
        to_index: usize,
    ) -> Result<()>;
}

impl<T: NodeEvaluateClosureMethods> NodeEvaluateClosureExt for T {
    fn input_items(&self, access: SessionAccess<'_, '_>) -> Result<NodeItemCollection> {
        let py = access.checked_python()?;
        items_collection(
            self.__pyo3_obj().bind(py),
            "input_items",
            ItemKind::NodeEvaluateClosureInput,
        )
    }

    fn output_items(&self, access: SessionAccess<'_, '_>) -> Result<NodeItemCollection> {
        let py = access.checked_python()?;
        items_collection(
            self.__pyo3_obj().bind(py),
            "output_items",
            ItemKind::NodeEvaluateClosureOutput,
        )
    }

    fn add_input_item(
        &self,
        access: SessionAccess<'_, '_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeItemKey> {
        let py = access.checked_python()?;
        items_new(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "input_items",
            socket_type,
            name,
            ItemKind::NodeEvaluateClosureInput,
        )
    }

    fn add_output_item(
        &self,
        access: SessionAccess<'_, '_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeItemKey> {
        let py = access.checked_python()?;
        items_new(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "output_items",
            socket_type,
            name,
            ItemKind::NodeEvaluateClosureOutput,
        )
    }

    fn remove_input_item(&self, access: SessionAccess<'_, '_>, item: &NodeItemKey) -> Result<()> {
        let py = access.checked_python()?;
        items_remove(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "input_items",
            item,
            ItemKind::NodeEvaluateClosureInput,
        )
    }

    fn remove_output_item(&self, access: SessionAccess<'_, '_>, item: &NodeItemKey) -> Result<()> {
        let py = access.checked_python()?;
        items_remove(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "output_items",
            item,
            ItemKind::NodeEvaluateClosureOutput,
        )
    }

    fn remove_input_item_at(&self, access: SessionAccess<'_, '_>, index: usize) -> Result<()> {
        let py = access.checked_python()?;
        items_remove_at(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "input_items",
            index,
            ItemKind::NodeEvaluateClosureInput,
        )
    }

    fn remove_output_item_at(&self, access: SessionAccess<'_, '_>, index: usize) -> Result<()> {
        let py = access.checked_python()?;
        items_remove_at(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "output_items",
            index,
            ItemKind::NodeEvaluateClosureOutput,
        )
    }

    fn clear_input_items(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.checked_python()?;
        items_clear(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "input_items",
            ItemKind::NodeEvaluateClosureInput,
        )
    }

    fn clear_output_items(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.checked_python()?;
        items_clear(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "output_items",
            ItemKind::NodeEvaluateClosureOutput,
        )
    }

    fn move_input_item(
        &self,
        access: SessionAccess<'_, '_>,
        from_index: usize,
        to_index: usize,
    ) -> Result<()> {
        let py = access.checked_python()?;
        items_move(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "input_items",
            from_index,
            to_index,
            ItemKind::NodeEvaluateClosureInput,
        )
    }

    fn move_output_item(
        &self,
        access: SessionAccess<'_, '_>,
        from_index: usize,
        to_index: usize,
    ) -> Result<()> {
        let py = access.checked_python()?;
        items_move(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "output_items",
            from_index,
            to_index,
            ItemKind::NodeEvaluateClosureOutput,
        )
    }
}

/// Item management for [`GeometryNodeClosureToList`].
pub trait GeometryNodeClosureToListExt {
    /// Returns the safe list-item collection; reads yield generation-checked keys.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is current, [`BlError::TypeError`] if this
    /// is not a `GeometryNodeClosureToList` node, and [`BlError::ValueError`] if the node is no
    /// longer a member of its owning node tree. Python exceptions from the identity readback are
    /// propagated.
    fn list_items(&self, access: SessionAccess<'_, '_>) -> Result<NodeItemCollection>;
    /// Adds a list item (`list_items.new`).
    ///
    /// The returned key is rejected after any mutation of this collection — see [the items
    /// module](super::items) for the validity rules.
    ///
    /// # Errors
    ///
    /// Returns the [`list_items`](Self::list_items) preflight errors without mutating. Once
    /// `list_items.new` is dispatched, every failure is reported as [`BlError::PartialMutation`].
    /// When `new` returns an item and a later readback (a missing item, a socket-type mismatch
    /// or any other collection change) fails, that item is removed again and a failed removal is
    /// reported alongside the error. When `new` raises or returns no item, nothing is removed:
    /// Blender may already have added the item.
    fn add_list_item(
        &self,
        access: SessionAccess<'_, '_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeItemKey>;
    /// Removes `item` (`list_items.remove`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if `item` was issued for another document, and
    /// [`BlError::TypeError`] or [`BlError::ValueError`] if it belongs to another item family or
    /// collection or was invalidated by a later mutation, plus the [`list_items`](Self::list_items)
    /// preflight errors. Once `list_items.remove` is dispatched, a Python error or unexpected
    /// remaining items are reported as [`BlError::PartialMutation`].
    fn remove_list_item(&self, access: SessionAccess<'_, '_>, item: &NodeItemKey) -> Result<()>;
    /// Removes the item at `index` (fetches a fresh handle via `list_items[index]`); the
    /// handle-free removal path — see [the items module](super::items) for why this matters when
    /// no live item handle exists.
    ///
    /// # Errors
    ///
    /// Returns the [`list_items`](Self::list_items) preflight errors and propagates Python's
    /// `IndexError` if `index` is out of range. Once `list_items.remove` is dispatched, a Python
    /// error or unexpected remaining items are reported as [`BlError::PartialMutation`].
    fn remove_list_item_at(&self, access: SessionAccess<'_, '_>, index: usize) -> Result<()>;
    /// Removes all items (`list_items.clear`).
    ///
    /// # Errors
    ///
    /// Returns the [`list_items`](Self::list_items) preflight errors. Once `list_items.clear` is
    /// dispatched, a Python error or any item left in the collection is reported as
    /// [`BlError::PartialMutation`].
    fn clear_list_items(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Moves the item at `from_index` to `to_index` (`list_items.move`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if either index is outside the collection, plus the
    /// [`list_items`](Self::list_items) preflight errors. Once `list_items.move` is dispatched, a
    /// Python error or an unexpected item order is reported as [`BlError::PartialMutation`].
    fn move_list_item(
        &self,
        access: SessionAccess<'_, '_>,
        from_index: usize,
        to_index: usize,
    ) -> Result<()>;
}

impl<T: GeometryNodeClosureToListMethods> GeometryNodeClosureToListExt for T {
    fn list_items(&self, access: SessionAccess<'_, '_>) -> Result<NodeItemCollection> {
        let py = access.checked_python()?;
        items_collection(
            self.__pyo3_obj().bind(py),
            "list_items",
            ItemKind::GeometryNodeClosureToList,
        )
    }

    fn add_list_item(
        &self,
        access: SessionAccess<'_, '_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeItemKey> {
        let py = access.checked_python()?;
        items_new(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "list_items",
            socket_type,
            name,
            ItemKind::GeometryNodeClosureToList,
        )
    }

    fn remove_list_item(&self, access: SessionAccess<'_, '_>, item: &NodeItemKey) -> Result<()> {
        let py = access.checked_python()?;
        items_remove(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "list_items",
            item,
            ItemKind::GeometryNodeClosureToList,
        )
    }

    fn remove_list_item_at(&self, access: SessionAccess<'_, '_>, index: usize) -> Result<()> {
        let py = access.checked_python()?;
        items_remove_at(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "list_items",
            index,
            ItemKind::GeometryNodeClosureToList,
        )
    }

    fn clear_list_items(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.checked_python()?;
        items_clear(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "list_items",
            ItemKind::GeometryNodeClosureToList,
        )
    }

    fn move_list_item(
        &self,
        access: SessionAccess<'_, '_>,
        from_index: usize,
        to_index: usize,
    ) -> Result<()> {
        let py = access.checked_python()?;
        items_move(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "list_items",
            from_index,
            to_index,
            ItemKind::GeometryNodeClosureToList,
        )
    }
}
