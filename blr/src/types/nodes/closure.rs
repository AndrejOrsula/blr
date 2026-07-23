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
//! pyo3::Python::initialize();
//! pyo3::Python::attach(|py| -> BlResult<()> {
//!     let _blend = BlendProject::empty(py)?;
//!     let tree = GeometryNodeTree::new(py, "Closures")?;
//!
//!     // Zone pairing: the input/output node pair defines the closure.
//!     let (cin, cout) = tree.add_closure_zone(py)?;
//!     assert_eq!(cin.paired_output_node(py)?.name(py)?, cout.name(py)?);
//!
//!     // Signature editing lives on the OUTPUT node.
//!     cout.add_input_item(py, SocketItemType::Geometry, "geo")?;
//!     cout.add_output_item(py, SocketItemType::Geometry, "out")?;
//!
//!     // Call-site items on NodeEvaluateClosure mirror the same grammar.
//!     let eval = tree.add_node::<NodeEvaluateClosure>(py)?;
//!     eval.add_input_item(py, SocketItemType::Geometry, "geo")?;
//!     eval.add_output_item(py, SocketItemType::Geometry, "out")?;
//!     Ok(())
//! })
//! .unwrap();
//! ```
use super::items::{
    items_clear, items_move, items_new, items_remove, items_remove_at, SocketItemType,
};
use super::tree::NodeTreeExt;
use crate::error::BlError;
use crate::result::Result;
use blr_sys::bpy::types::{
    GeometryNodeClosureToListMethods, NodeClosureInputMethods, NodeClosureOutputMethods,
    NodeEvaluateClosureMethods, NodeTreeMethods,
};
use blr_sys::PyObjectBase;
use pyo3::prelude::*;

// Re-exported (publicly) so callers can name the node/item types via `blr::types::...`.
pub use blr_sys::bpy::types::{
    GeometryNodeClosureToList, GeometryNodeClosureToListItem, NodeClosureInput,
    NodeClosureInputItem, NodeClosureOutput, NodeClosureOutputItem, NodeEvaluateClosure,
    NodeEvaluateClosureInputItem, NodeEvaluateClosureOutputItem, NodeSocketClosure,
};

/// Closure-zone creation on any node tree.
pub trait NodeTreeClosureExt {
    /// Adds a paired [`NodeClosureInput`]/[`NodeClosureOutput`] zone. Errors with
    /// [`BlError::ValueError`] if Blender declines the pairing.
    fn add_closure_zone(&self, py: Python<'_>) -> Result<(NodeClosureInput, NodeClosureOutput)>;
}

impl<T: NodeTreeMethods> NodeTreeClosureExt for T {
    fn add_closure_zone(&self, py: Python<'_>) -> Result<(NodeClosureInput, NodeClosureOutput)> {
        let input: NodeClosureInput = self.add_node(py)?;
        let output: NodeClosureOutput = self.add_node(py)?;
        if !input.pair_with_output(py, output.as_ref())? {
            // Pairing declined: remove both freshly added nodes so the failure leaves the tree
            // unchanged (best-effort; the pairing decline is the meaningful error).
            let _ = self.remove_node(py, output.as_ref());
            let _ = self.remove_node(py, input.as_ref());
            return Err(BlError::ValueError(
                "pairing NodeClosureInput with NodeClosureOutput was declined".to_string(),
            ));
        }
        Ok((input, output))
    }
}

/// Typed pairing read-back for [`NodeClosureInput`].
pub trait NodeClosureInputExt {
    /// The paired output node, downcast to the concrete [`NodeClosureOutput`] (the generated
    /// [`paired_output`](NodeClosureInputMethods::paired_output) returns the bare
    /// `Option<Node>`). Errors with [`BlError::ValueError`] if the node is unpaired.
    fn paired_output_node(&self, py: Python<'_>) -> Result<NodeClosureOutput>;
}

impl<T: NodeClosureInputMethods> NodeClosureInputExt for T {
    fn paired_output_node(&self, py: Python<'_>) -> Result<NodeClosureOutput> {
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
    /// Adds a closure INPUT parameter (`input_items.new`).
    ///
    /// The returned item is valid only until the next mutation of this collection — see [the
    /// items module](super::items) for the validity rules.
    fn add_input_item(
        &self,
        py: Python<'_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeClosureInputItem>;
    /// Adds a closure OUTPUT parameter (`output_items.new`).
    ///
    /// The returned item is valid only until the next mutation of this collection — see [the
    /// items module](super::items) for the validity rules.
    fn add_output_item(
        &self,
        py: Python<'_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeClosureOutputItem>;
    /// Removes an input parameter (`input_items.remove`).
    fn remove_input_item(&self, py: Python<'_>, item: &NodeClosureInputItem) -> Result<()>;
    /// Removes an output parameter (`output_items.remove`).
    fn remove_output_item(&self, py: Python<'_>, item: &NodeClosureOutputItem) -> Result<()>;
    /// Removes the input parameter at `index` (fetches a fresh handle via `input_items[index]`);
    /// the handle-free removal path — see [the items module](super::items) for why this matters
    /// when no live item handle exists.
    fn remove_input_item_at(&self, py: Python<'_>, index: usize) -> Result<()>;
    /// Removes the output parameter at `index` (fetches a fresh handle via `output_items[index]`);
    /// the handle-free removal path — see [the items module](super::items) for why this matters
    /// when no live item handle exists.
    fn remove_output_item_at(&self, py: Python<'_>, index: usize) -> Result<()>;
    /// Removes all input parameters (`input_items.clear`).
    fn clear_input_items(&self, py: Python<'_>) -> Result<()>;
    /// Removes all output parameters (`output_items.clear`).
    fn clear_output_items(&self, py: Python<'_>) -> Result<()>;
    /// Reorders input parameters (`input_items.move`).
    fn move_input_item(&self, py: Python<'_>, from_index: usize, to_index: usize) -> Result<()>;
    /// Reorders output parameters (`output_items.move`).
    fn move_output_item(&self, py: Python<'_>, from_index: usize, to_index: usize) -> Result<()>;
}

impl<T: NodeClosureOutputMethods> NodeClosureOutputExt for T {
    fn add_input_item(
        &self,
        py: Python<'_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeClosureInputItem> {
        items_new(
            self.__pyo3_obj().bind(py),
            py,
            "input_items",
            socket_type,
            name,
        )
    }

    fn add_output_item(
        &self,
        py: Python<'_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeClosureOutputItem> {
        items_new(
            self.__pyo3_obj().bind(py),
            py,
            "output_items",
            socket_type,
            name,
        )
    }

    fn remove_input_item(&self, py: Python<'_>, item: &NodeClosureInputItem) -> Result<()> {
        items_remove(self.__pyo3_obj().bind(py), py, "input_items", item.bind(py))
    }

    fn remove_output_item(&self, py: Python<'_>, item: &NodeClosureOutputItem) -> Result<()> {
        items_remove(
            self.__pyo3_obj().bind(py),
            py,
            "output_items",
            item.bind(py),
        )
    }

    fn remove_input_item_at(&self, py: Python<'_>, index: usize) -> Result<()> {
        items_remove_at(self.__pyo3_obj().bind(py), py, "input_items", index)
    }

    fn remove_output_item_at(&self, py: Python<'_>, index: usize) -> Result<()> {
        items_remove_at(self.__pyo3_obj().bind(py), py, "output_items", index)
    }

    fn clear_input_items(&self, py: Python<'_>) -> Result<()> {
        items_clear(self.__pyo3_obj().bind(py), py, "input_items")
    }

    fn clear_output_items(&self, py: Python<'_>) -> Result<()> {
        items_clear(self.__pyo3_obj().bind(py), py, "output_items")
    }

    fn move_input_item(&self, py: Python<'_>, from_index: usize, to_index: usize) -> Result<()> {
        items_move(
            self.__pyo3_obj().bind(py),
            py,
            "input_items",
            from_index,
            to_index,
        )
    }

    fn move_output_item(&self, py: Python<'_>, from_index: usize, to_index: usize) -> Result<()> {
        items_move(
            self.__pyo3_obj().bind(py),
            py,
            "output_items",
            from_index,
            to_index,
        )
    }
}

/// Call-site item editing for [`NodeEvaluateClosure`] (mirrors [`NodeClosureOutputExt`]).
pub trait NodeEvaluateClosureExt {
    /// Adds a call-site INPUT item (`input_items.new`).
    ///
    /// The returned item is valid only until the next mutation of this collection — see [the
    /// items module](super::items) for the validity rules.
    fn add_input_item(
        &self,
        py: Python<'_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeEvaluateClosureInputItem>;
    /// Adds a call-site OUTPUT item (`output_items.new`).
    ///
    /// The returned item is valid only until the next mutation of this collection — see [the
    /// items module](super::items) for the validity rules.
    fn add_output_item(
        &self,
        py: Python<'_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeEvaluateClosureOutputItem>;
    /// Removes an input item (`input_items.remove`).
    fn remove_input_item(&self, py: Python<'_>, item: &NodeEvaluateClosureInputItem) -> Result<()>;
    /// Removes an output item (`output_items.remove`).
    fn remove_output_item(
        &self,
        py: Python<'_>,
        item: &NodeEvaluateClosureOutputItem,
    ) -> Result<()>;
    /// Removes the input item at `index` (fetches a fresh handle via `input_items[index]`); the
    /// handle-free removal path — see [the items module](super::items) for why this matters when
    /// no live item handle exists.
    fn remove_input_item_at(&self, py: Python<'_>, index: usize) -> Result<()>;
    /// Removes the output item at `index` (fetches a fresh handle via `output_items[index]`); the
    /// handle-free removal path — see [the items module](super::items) for why this matters when
    /// no live item handle exists.
    fn remove_output_item_at(&self, py: Python<'_>, index: usize) -> Result<()>;
    /// Removes all input items (`input_items.clear`).
    fn clear_input_items(&self, py: Python<'_>) -> Result<()>;
    /// Removes all output items (`output_items.clear`).
    fn clear_output_items(&self, py: Python<'_>) -> Result<()>;
    /// Reorders input items (`input_items.move`).
    fn move_input_item(&self, py: Python<'_>, from_index: usize, to_index: usize) -> Result<()>;
    /// Reorders output items (`output_items.move`).
    fn move_output_item(&self, py: Python<'_>, from_index: usize, to_index: usize) -> Result<()>;
}

impl<T: NodeEvaluateClosureMethods> NodeEvaluateClosureExt for T {
    fn add_input_item(
        &self,
        py: Python<'_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeEvaluateClosureInputItem> {
        items_new(
            self.__pyo3_obj().bind(py),
            py,
            "input_items",
            socket_type,
            name,
        )
    }

    fn add_output_item(
        &self,
        py: Python<'_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeEvaluateClosureOutputItem> {
        items_new(
            self.__pyo3_obj().bind(py),
            py,
            "output_items",
            socket_type,
            name,
        )
    }

    fn remove_input_item(&self, py: Python<'_>, item: &NodeEvaluateClosureInputItem) -> Result<()> {
        items_remove(self.__pyo3_obj().bind(py), py, "input_items", item.bind(py))
    }

    fn remove_output_item(
        &self,
        py: Python<'_>,
        item: &NodeEvaluateClosureOutputItem,
    ) -> Result<()> {
        items_remove(
            self.__pyo3_obj().bind(py),
            py,
            "output_items",
            item.bind(py),
        )
    }

    fn remove_input_item_at(&self, py: Python<'_>, index: usize) -> Result<()> {
        items_remove_at(self.__pyo3_obj().bind(py), py, "input_items", index)
    }

    fn remove_output_item_at(&self, py: Python<'_>, index: usize) -> Result<()> {
        items_remove_at(self.__pyo3_obj().bind(py), py, "output_items", index)
    }

    fn clear_input_items(&self, py: Python<'_>) -> Result<()> {
        items_clear(self.__pyo3_obj().bind(py), py, "input_items")
    }

    fn clear_output_items(&self, py: Python<'_>) -> Result<()> {
        items_clear(self.__pyo3_obj().bind(py), py, "output_items")
    }

    fn move_input_item(&self, py: Python<'_>, from_index: usize, to_index: usize) -> Result<()> {
        items_move(
            self.__pyo3_obj().bind(py),
            py,
            "input_items",
            from_index,
            to_index,
        )
    }

    fn move_output_item(&self, py: Python<'_>, from_index: usize, to_index: usize) -> Result<()> {
        items_move(
            self.__pyo3_obj().bind(py),
            py,
            "output_items",
            from_index,
            to_index,
        )
    }
}

/// Item management for [`GeometryNodeClosureToList`].
pub trait GeometryNodeClosureToListExt {
    /// Adds a list item (`list_items.new`).
    ///
    /// The returned item is valid only until the next mutation of this collection — see [the
    /// items module](super::items) for the validity rules.
    fn add_list_item(
        &self,
        py: Python<'_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<GeometryNodeClosureToListItem>;
    /// Removes `item` (`list_items.remove`).
    fn remove_list_item(&self, py: Python<'_>, item: &GeometryNodeClosureToListItem) -> Result<()>;
    /// Removes the item at `index` (fetches a fresh handle via `list_items[index]`); the
    /// handle-free removal path — see [the items module](super::items) for why this matters when
    /// no live item handle exists.
    fn remove_list_item_at(&self, py: Python<'_>, index: usize) -> Result<()>;
    /// Removes all items (`list_items.clear`).
    fn clear_list_items(&self, py: Python<'_>) -> Result<()>;
    /// Moves the item at `from_index` to `to_index` (`list_items.move`).
    fn move_list_item(&self, py: Python<'_>, from_index: usize, to_index: usize) -> Result<()>;
}

impl<T: GeometryNodeClosureToListMethods> GeometryNodeClosureToListExt for T {
    fn add_list_item(
        &self,
        py: Python<'_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<GeometryNodeClosureToListItem> {
        items_new(
            self.__pyo3_obj().bind(py),
            py,
            "list_items",
            socket_type,
            name,
        )
    }

    fn remove_list_item(&self, py: Python<'_>, item: &GeometryNodeClosureToListItem) -> Result<()> {
        items_remove(self.__pyo3_obj().bind(py), py, "list_items", item.bind(py))
    }

    fn remove_list_item_at(&self, py: Python<'_>, index: usize) -> Result<()> {
        items_remove_at(self.__pyo3_obj().bind(py), py, "list_items", index)
    }

    fn clear_list_items(&self, py: Python<'_>) -> Result<()> {
        items_clear(self.__pyo3_obj().bind(py), py, "list_items")
    }

    fn move_list_item(&self, py: Python<'_>, from_index: usize, to_index: usize) -> Result<()> {
        items_move(
            self.__pyo3_obj().bind(py),
            py,
            "list_items",
            from_index,
            to_index,
        )
    }
}
