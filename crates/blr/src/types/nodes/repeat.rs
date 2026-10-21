//! Ergonomics for Blender geometry-node repeat zones — zone pairing and repeat-item management.
//!
//! A repeat zone is a paired [`GeometryNodeRepeatInput`]/[`GeometryNodeRepeatOutput`]
//! ([`NodeTreeRepeatExt::add_repeat_zone`]); the loop's carried values live entirely on the OUTPUT
//! node as `repeat_items` ([`GeometryNodeRepeatOutputExt::add_repeat_item`]), like the closure and
//! simulation zones. Repeat items are the simplest item family: each carries only `name`,
//! `socket_type`, and `color` — no `structure_type` and no `attribute_domain`.
//!
//! The number of iterations is a fixed `Iterations` input socket on the INPUT node (set it through
//! [`NodeExt::set_input`](super::node::NodeExt::set_input)); the input node also exposes the
//! current `Iteration` index as an output socket.
//!
//! Item handles obey the validity rules in [the items module](super::items): a returned
//! [`NodeItemKey`] is valid only until the next mutation of `repeat_items`.
//!
//! # Example
//!
//! ```no_run
//! use blr::prelude::*;
//! use blr::{GeometryNodeTree, SocketItemType};
//!
//! let session = BlenderSession::initialize().unwrap();
//! let _blend = BlendProject::empty(&session).unwrap();
//! session
//!     .with_python(|access| {
//!         let tree = GeometryNodeTree::new(access, "Repeat")?;
//!
//!         // Zone pairing: the input/output node pair defines the repeat zone. The output node is
//!         // created WITH the default "Geometry" repeat item in a geometry tree.
//!         let (repeat_in, repeat_out) = tree.add_repeat_zone(access)?;
//!         // `name` is an explicit generated-layer accessor.
//!         let py = access.raw_python();
//!         assert_eq!(repeat_in.paired_output_node(access)?.name(py)?, repeat_out.name(py)?);
//!
//!         // The loop count is the `Iterations` input socket on the input node.
//!         repeat_in.set_input(access, "Iterations", 4_i64)?;
//!
//!         // Extra carried values are repeat items on the OUTPUT node.
//!         let fac = repeat_out.add_repeat_item(access, SocketItemType::Float, "Fac")?;
//!         assert_eq!(SocketItemType::from(fac.socket_type(access)?), SocketItemType::Float);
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
    GeometryNodeRepeatInputMethods, GeometryNodeRepeatOutputMethods, NodeTreeMethods,
};
use blr_sys::bpy::types::{GeometryNodeTree, NodeTree, ShaderNodeTree};
use blr_sys::{PyObjectBase, PyTypeMarker};

// Re-exported (publicly) so callers can name the node/item types via `blr::types::...`.
pub use blr_sys::bpy::types::{GeometryNodeRepeatInput, GeometryNodeRepeatOutput};

/// Repeat-zone creation on geometry, shader, or dynamically typed node trees.
pub trait NodeTreeRepeatExt {
    /// Adds a paired [`GeometryNodeRepeatInput`]/[`GeometryNodeRepeatOutput`] zone.
    /// Errors with [`BlError::ValueError`] if Blender declines the pairing.
    ///
    /// Blender creates the output node WITH a default `Geometry` repeat item (probe-verified on
    /// 5.2.0 final); in a geometry tree, the zone is geometry-ready as returned. Adding another
    /// item named `Geometry` would be deduplicated to `Geometry.001` (Blender's standard
    /// suffixing). The input node carries the fixed `Iterations` input socket that controls the
    /// loop count.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] when Blender declines the pairing, after both created nodes
    /// are rolled back. A failure while adding either node or dispatching the pairing is returned
    /// as [`BlError::PartialMutation`]. If removing an already created node also fails, the primary
    /// error is returned with that cleanup failure as [`BlError::PrimaryAndCleanup`].
    fn add_repeat_zone(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<(GeometryNodeRepeatInput, GeometryNodeRepeatOutput)>;
}

fn add_repeat_zone<T: NodeTreeMethods>(
    tree: &T,
    access: SessionAccess<'_, '_>,
) -> Result<(GeometryNodeRepeatInput, GeometryNodeRepeatOutput)> {
    let py = access.checked_python()?;
    transaction::run("add repeat zone", |runner| {
        let input: GeometryNodeRepeatInput =
            runner.non_restorable_step(|| tree.add_node(access))?;
        let rollback_input = input.clone_ref(py);
        runner.register_rollback(move || tree.remove_node(access, rollback_input.as_ref()));

        let output: GeometryNodeRepeatOutput =
            runner.non_restorable_step(|| tree.add_node(access))?;
        let rollback_output = output.clone_ref(py);
        runner.register_rollback(move || tree.remove_node(access, rollback_output.as_ref()));

        let paired = runner.non_restorable_step(|| {
            let result = input.pair_with_output(py, output.as_ref());
            crate::types::objects::mesh_geometry::invalidate_all_evaluated_mesh_slots();
            result.map_err(Into::into)
        })?;
        if !paired {
            return Err(BlError::ValueError(
                "pairing GeometryNodeRepeatInput with GeometryNodeRepeatOutput was declined"
                    .to_string(),
            ));
        }
        Ok((input, output))
    })
}

macro_rules! impl_repeat_zone {
    ($($tree:ty),+ $(,)?) => {$(
        impl NodeTreeRepeatExt for $tree {
            fn add_repeat_zone(
                &self,
                access: SessionAccess<'_, '_>,
            ) -> Result<(GeometryNodeRepeatInput, GeometryNodeRepeatOutput)> {
                add_repeat_zone(self, access)
            }
        }
    )+};
}

impl_repeat_zone!(GeometryNodeTree, ShaderNodeTree, NodeTree);

/// Typed pairing read-back for [`GeometryNodeRepeatInput`].
pub trait GeometryNodeRepeatInputExt {
    /// The paired output node, downcast to the concrete [`GeometryNodeRepeatOutput`] (the
    /// generated [`paired_output`](GeometryNodeRepeatInputMethods::paired_output) returns the bare
    /// `Option<Node>`). Errors with [`BlError::ValueError`] if the node is unpaired.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] when the node is unpaired, and [`BlError::PyError`] when
    /// reading `paired_output` fails or the paired node is not a `GeometryNodeRepeatOutput`.
    fn paired_output_node(&self, access: SessionAccess<'_, '_>)
    -> Result<GeometryNodeRepeatOutput>;
}

impl<T: GeometryNodeRepeatInputMethods> GeometryNodeRepeatInputExt for T {
    fn paired_output_node(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<GeometryNodeRepeatOutput> {
        let py = access.checked_python()?;
        Ok(self
            .paired_output(py)?
            .ok_or_else(|| {
                BlError::ValueError(
                    "GeometryNodeRepeatInput is not paired with a GeometryNodeRepeatOutput"
                        .to_string(),
                )
            })?
            .downcast::<GeometryNodeRepeatOutput>(py)?)
    }
}

/// Repeat-item management for [`GeometryNodeRepeatOutput`] — the zone's carried values live here.
pub trait GeometryNodeRepeatOutputExt {
    /// Returns the safe repeat-item collection; reads yield generation-checked keys.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] when no document is ready, and [`BlError::ValueError`] or
    /// [`BlError::TypeError`] when the node's RNA type, `repeat_items` collection, or tree
    /// membership cannot be proven; a failed Python read of the node is returned as
    /// [`BlError::PyError`].
    fn repeat_items(&self, access: SessionAccess<'_, '_>) -> Result<NodeItemCollection>;
    /// Adds a repeat item (`repeat_items.new`); both zone nodes gain matching sockets.
    ///
    /// The returned key is rejected after any mutation of this collection — see [the items
    /// module](super::items) for the validity rules.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] when no document is ready, and [`BlError::ValueError`] or
    /// [`BlError::TypeError`] when the node's RNA type, `repeat_items` collection, or tree
    /// membership cannot be proven; a failed Python read before dispatch is returned as
    /// [`BlError::PyError`]. Once `repeat_items.new` is dispatched, a Blender error, a missing
    /// item, or a readback mismatch is returned as [`BlError::PartialMutation`], or as
    /// [`BlError::PrimaryAndCleanup`] when removing the created item also fails. When `new` raises
    /// or returns no item, nothing is removed: Blender may already have added the item.
    fn add_repeat_item(
        &self,
        access: SessionAccess<'_, '_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeItemKey>;
    /// Removes `item` (`repeat_items.remove`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] when the document changed since `item` was issued or none
    /// is ready, [`BlError::TypeError`] when `item` belongs to another item family, and
    /// [`BlError::ValueError`] when `item` is stale, belongs to another collection, or the node
    /// cannot be proven; Python read failures before dispatch, including an out-of-range item
    /// index, are returned as [`BlError::PyError`]. Once `repeat_items.remove` is dispatched, a
    /// Blender error or a failed collection readback is returned as [`BlError::PartialMutation`].
    fn remove_repeat_item(&self, access: SessionAccess<'_, '_>, item: &NodeItemKey) -> Result<()>;
    /// Removes the item at `index` (fetches a fresh handle via `repeat_items[index]`); the
    /// handle-free removal path — see [the items module](super::items) for why this matters when
    /// no live item handle exists.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] when no document is ready, and [`BlError::ValueError`] or
    /// [`BlError::TypeError`] when the node's RNA type, `repeat_items` collection, or tree
    /// membership cannot be proven; Python read failures before dispatch, including an `index`
    /// outside the collection, are returned as [`BlError::PyError`]. Once `repeat_items.remove` is
    /// dispatched, a Blender error or a failed collection readback is returned as
    /// [`BlError::PartialMutation`].
    fn remove_repeat_item_at(&self, access: SessionAccess<'_, '_>, index: usize) -> Result<()>;
    /// Removes all repeat items (`repeat_items.clear`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] when no document is ready, and [`BlError::ValueError`] or
    /// [`BlError::TypeError`] when the node's RNA type, `repeat_items` collection, or tree
    /// membership cannot be proven; a failed Python read before dispatch is returned as
    /// [`BlError::PyError`]. Once `repeat_items.clear` is dispatched, a Blender error or a failed
    /// collection readback is returned as [`BlError::PartialMutation`].
    fn clear_repeat_items(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Moves the item at `from_index` to `to_index` (`repeat_items.move`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] when no document is ready, and [`BlError::ValueError`] or
    /// [`BlError::TypeError`] when the node's RNA type, `repeat_items` collection, or tree
    /// membership cannot be proven, or [`BlError::ValueError`] when `from_index` or `to_index` is
    /// outside the collection; a failed Python read before dispatch is returned as
    /// [`BlError::PyError`]. Once `repeat_items.move` is dispatched, a Blender error or a failed
    /// collection readback is returned as [`BlError::PartialMutation`].
    fn move_repeat_item(
        &self,
        access: SessionAccess<'_, '_>,
        from_index: usize,
        to_index: usize,
    ) -> Result<()>;
}

impl<T: GeometryNodeRepeatOutputMethods> GeometryNodeRepeatOutputExt for T {
    fn repeat_items(&self, access: SessionAccess<'_, '_>) -> Result<NodeItemCollection> {
        let py = access.checked_python()?;
        items_collection(self.__pyo3_obj().bind(py), "repeat_items", ItemKind::Repeat)
    }

    fn add_repeat_item(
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
            "repeat_items",
            socket_type,
            name,
            ItemKind::Repeat,
        )
    }

    fn remove_repeat_item(&self, access: SessionAccess<'_, '_>, item: &NodeItemKey) -> Result<()> {
        let py = access.checked_python()?;
        items_remove(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "repeat_items",
            item,
            ItemKind::Repeat,
        )
    }

    fn remove_repeat_item_at(&self, access: SessionAccess<'_, '_>, index: usize) -> Result<()> {
        let py = access.checked_python()?;
        items_remove_at(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "repeat_items",
            index,
            ItemKind::Repeat,
        )
    }

    fn clear_repeat_items(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.checked_python()?;
        items_clear(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "repeat_items",
            ItemKind::Repeat,
        )
    }

    fn move_repeat_item(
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
            "repeat_items",
            from_index,
            to_index,
            ItemKind::Repeat,
        )
    }
}
