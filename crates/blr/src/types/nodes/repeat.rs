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
//!         // created WITH a default "Geometry" repeat item, so the zone is geometry-ready.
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
    items_clear, items_collection, items_move, items_new, items_remove, items_remove_at, ItemKind,
    NodeItemCollection, NodeItemKey, SocketItemType,
};
use super::tree::NodeTreeExt;
use crate::utils::transaction;
use crate::{error::BlError, result::Result, runtime::SessionAccess};
use blr_sys::bpy::types::{
    GeometryNodeRepeatInputMethods, GeometryNodeRepeatOutputMethods, NodeTreeMethods,
};
use blr_sys::{PyObjectBase, PyTypeMarker};

// Re-exported (publicly) so callers can name the node/item types via `blr::types::...`.
pub use blr_sys::bpy::types::{GeometryNodeRepeatInput, GeometryNodeRepeatOutput};

/// Repeat-zone creation on any node tree.
pub trait NodeTreeRepeatExt {
    /// Adds a paired [`GeometryNodeRepeatInput`]/[`GeometryNodeRepeatOutput`] zone.
    /// Errors with [`BlError::ValueError`] if Blender declines the pairing.
    ///
    /// Blender creates the output node WITH a default `Geometry` repeat item (probe-verified on
    /// 5.2.0 final), so the zone is geometry-ready as returned; adding another item named
    /// `Geometry` would be deduplicated to `Geometry.001` (Blender's standard suffixing). The
    /// input node carries the fixed `Iterations` input socket that controls the loop count.
    fn add_repeat_zone(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<(GeometryNodeRepeatInput, GeometryNodeRepeatOutput)>;
}

impl<T: NodeTreeMethods> NodeTreeRepeatExt for T {
    fn add_repeat_zone(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<(GeometryNodeRepeatInput, GeometryNodeRepeatOutput)> {
        let py = access.raw_python();
        transaction::run("add repeat zone", |runner| {
            let input: GeometryNodeRepeatInput =
                runner.non_restorable_step(|| self.add_node(access))?;
            let rollback_input = input.clone_ref(py);
            runner.register_rollback(move || self.remove_node(access, rollback_input.as_ref()));

            let output: GeometryNodeRepeatOutput =
                runner.non_restorable_step(|| self.add_node(access))?;
            let rollback_output = output.clone_ref(py);
            runner.register_rollback(move || self.remove_node(access, rollback_output.as_ref()));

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
}

/// Typed pairing read-back for [`GeometryNodeRepeatInput`].
pub trait GeometryNodeRepeatInputExt {
    /// The paired output node, downcast to the concrete [`GeometryNodeRepeatOutput`] (the
    /// generated [`paired_output`](GeometryNodeRepeatInputMethods::paired_output) returns the bare
    /// `Option<Node>`). Errors with [`BlError::ValueError`] if the node is unpaired.
    fn paired_output_node(&self, access: SessionAccess<'_, '_>)
        -> Result<GeometryNodeRepeatOutput>;
}

impl<T: GeometryNodeRepeatInputMethods> GeometryNodeRepeatInputExt for T {
    fn paired_output_node(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<GeometryNodeRepeatOutput> {
        let py = access.raw_python();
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
    fn repeat_items(&self, access: SessionAccess<'_, '_>) -> Result<NodeItemCollection>;
    /// Adds a repeat item (`repeat_items.new`); both zone nodes gain matching sockets.
    ///
    /// The returned key is rejected after any mutation of this collection — see [the items
    /// module](super::items) for the validity rules.
    fn add_repeat_item(
        &self,
        access: SessionAccess<'_, '_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeItemKey>;
    /// Removes `item` (`repeat_items.remove`).
    fn remove_repeat_item(&self, access: SessionAccess<'_, '_>, item: &NodeItemKey) -> Result<()>;
    /// Removes the item at `index` (fetches a fresh handle via `repeat_items[index]`); the
    /// handle-free removal path — see [the items module](super::items) for why this matters when
    /// no live item handle exists.
    fn remove_repeat_item_at(&self, access: SessionAccess<'_, '_>, index: usize) -> Result<()>;
    /// Removes all repeat items (`repeat_items.clear`).
    fn clear_repeat_items(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Moves the item at `from_index` to `to_index` (`repeat_items.move`).
    fn move_repeat_item(
        &self,
        access: SessionAccess<'_, '_>,
        from_index: usize,
        to_index: usize,
    ) -> Result<()>;
}

impl<T: GeometryNodeRepeatOutputMethods> GeometryNodeRepeatOutputExt for T {
    fn repeat_items(&self, access: SessionAccess<'_, '_>) -> Result<NodeItemCollection> {
        let py = access.raw_python();
        items_collection(self.__pyo3_obj().bind(py), "repeat_items", ItemKind::Repeat)
    }

    fn add_repeat_item(
        &self,
        access: SessionAccess<'_, '_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeItemKey> {
        let py = access.raw_python();
        items_new(
            self.__pyo3_obj().bind(py),
            py,
            "repeat_items",
            socket_type,
            name,
            ItemKind::Repeat,
        )
    }

    fn remove_repeat_item(&self, access: SessionAccess<'_, '_>, item: &NodeItemKey) -> Result<()> {
        let py = access.raw_python();
        items_remove(
            self.__pyo3_obj().bind(py),
            py,
            "repeat_items",
            item,
            ItemKind::Repeat,
        )
    }

    fn remove_repeat_item_at(&self, access: SessionAccess<'_, '_>, index: usize) -> Result<()> {
        let py = access.raw_python();
        items_remove_at(
            self.__pyo3_obj().bind(py),
            py,
            "repeat_items",
            index,
            ItemKind::Repeat,
        )
    }

    fn clear_repeat_items(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.raw_python();
        items_clear(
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
        let py = access.raw_python();
        items_move(
            self.__pyo3_obj().bind(py),
            py,
            "repeat_items",
            from_index,
            to_index,
            ItemKind::Repeat,
        )
    }
}
