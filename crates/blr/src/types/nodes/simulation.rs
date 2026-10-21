//! Ergonomics for Blender 5.2 simulation zones — zone pairing and state-item management.
//!
//! A simulation zone is a paired [`GeometryNodeSimulationInput`]/[`GeometryNodeSimulationOutput`]
//! ([`NodeTreeSimulationExt::add_simulation_zone`]); its state signature lives entirely on the
//! OUTPUT node as `state_items` ([`GeometryNodeSimulationOutputExt::add_state_item`]), exactly
//! like closure signatures. Each state item carries `name`, `socket_type`, `color`, and — unlike
//! bundle/closure items — an `attribute_domain`
//! ([`SimulationStateItem_attribute_domain`]) instead of a `structure_type`.
//!
//! Item handles obey the validity rules in [the items module](super::items): a returned
//! [`NodeItemKey`] is valid only until the next mutation of `state_items`.
//!
//! # Example
//!
//! ```no_run
//! use blr::prelude::*;
//! use blr::{GeometryNodeTree, SimulationStateItem_attribute_domain, SocketItemType};
//!
//! let session = BlenderSession::initialize().unwrap();
//! let _blend = BlendProject::empty(&session).unwrap();
//! session
//!     .with_python(|access| {
//!         let tree = GeometryNodeTree::new(access, "Simulation")?;
//!
//!         // Zone pairing: the input/output node pair defines the simulation zone. The output
//!         // node is created WITH a default "Geometry" state item, so the zone is geometry-ready.
//!         let (sim_in, sim_out) = tree.add_simulation_zone(access)?;
//!         // `name` is an explicit generated-layer accessor.
//!         let py = access.raw_python();
//!         assert_eq!(sim_in.paired_output_node(access)?.name(py)?, sim_out.name(py)?);
//!
//!         // State-item editing lives on the OUTPUT node; attribute_domain governs how data-typed
//!         // items (Float/Vector/...) are stored on the geometry.
//!         let velocity = sim_out.add_state_item(access, SocketItemType::Vector, "Velocity")?;
//!         velocity.set_attribute_domain(access, &SimulationStateItem_attribute_domain::Point)?;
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
    GeometryNodeSimulationInputMethods, GeometryNodeSimulationOutputMethods, NodeTreeMethods,
};
use blr_sys::bpy::types::{GeometryNodeTree, NodeTree};
use blr_sys::{PyObjectBase, PyTypeMarker};

// Re-exported (publicly) so callers can name the node/item types via `blr::types::...`.
pub use blr_sys::bpy::types::{
    GeometryNodeSimulationInput, GeometryNodeSimulationOutput, SimulationStateItem_attribute_domain,
};

/// Simulation-zone creation on geometry or dynamically typed node trees.
pub trait NodeTreeSimulationExt {
    /// Adds a paired [`GeometryNodeSimulationInput`]/[`GeometryNodeSimulationOutput`] zone.
    /// Errors with [`BlError::ValueError`] if Blender declines the pairing.
    ///
    /// Blender creates the output node WITH a default `Geometry` state item (probe-verified on
    /// 5.2.0 final), so the zone is geometry-ready as returned; adding another item named
    /// `Geometry` would be deduplicated to `Geometry.001` (Blender's standard suffixing).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::PartialMutation`] if adding either node or the pairing call fails, and
    /// [`BlError::ValueError`] if Blender declines pairing the simulation input with the simulation
    /// output. Nodes already added are removed before the error is returned; a failed removal is
    /// reported alongside it.
    fn add_simulation_zone(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<(GeometryNodeSimulationInput, GeometryNodeSimulationOutput)>;
}

fn add_simulation_zone<T: NodeTreeMethods>(
    tree: &T,
    access: SessionAccess<'_, '_>,
) -> Result<(GeometryNodeSimulationInput, GeometryNodeSimulationOutput)> {
    let py = access.checked_python()?;
    transaction::run("add simulation zone", |runner| {
        let input: GeometryNodeSimulationInput =
            runner.non_restorable_step(|| tree.add_node(access))?;
        let rollback_input = input.clone_ref(py);
        runner.register_rollback(move || tree.remove_node(access, rollback_input.as_ref()));

        let output: GeometryNodeSimulationOutput =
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
                "pairing GeometryNodeSimulationInput with GeometryNodeSimulationOutput was declined"
                    .to_string(),
            ));
        }
        Ok((input, output))
    })
}

macro_rules! impl_simulation_zone {
    ($($tree:ty),+ $(,)?) => {$(
        impl NodeTreeSimulationExt for $tree {
            fn add_simulation_zone(
                &self,
                access: SessionAccess<'_, '_>,
            ) -> Result<(GeometryNodeSimulationInput, GeometryNodeSimulationOutput)> {
                add_simulation_zone(self, access)
            }
        }
    )+};
}

impl_simulation_zone!(GeometryNodeTree, NodeTree);

/// Typed pairing read-back for [`GeometryNodeSimulationInput`].
pub trait GeometryNodeSimulationInputExt {
    /// The paired output node, downcast to the concrete [`GeometryNodeSimulationOutput`] (the
    /// generated
    /// [`paired_output`](GeometryNodeSimulationInputMethods::paired_output) returns the bare
    /// `Option<Node>`). Errors with [`BlError::ValueError`] if the node is unpaired.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if the node is unpaired, and propagates Python exceptions
    /// from reading the pair or downcasting it to [`GeometryNodeSimulationOutput`].
    fn paired_output_node(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<GeometryNodeSimulationOutput>;
}

impl<T: GeometryNodeSimulationInputMethods> GeometryNodeSimulationInputExt for T {
    fn paired_output_node(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<GeometryNodeSimulationOutput> {
        let py = access.checked_python()?;
        Ok(self
            .paired_output(py)?
            .ok_or_else(|| {
                BlError::ValueError(
                    "GeometryNodeSimulationInput is not paired with a GeometryNodeSimulationOutput"
                        .to_string(),
                )
            })?
            .downcast::<GeometryNodeSimulationOutput>(py)?)
    }
}

/// State-item management for [`GeometryNodeSimulationOutput`] — the zone's state signature
/// lives here.
pub trait GeometryNodeSimulationOutputExt {
    /// Returns the safe state-item collection; reads yield generation-checked keys.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is current, [`BlError::TypeError`] if this
    /// is not a `GeometryNodeSimulationOutput` node, and [`BlError::ValueError`] if the node is no
    /// longer a member of its owning node tree. Python exceptions from the identity readback are
    /// propagated.
    fn state_items(&self, access: SessionAccess<'_, '_>) -> Result<NodeItemCollection>;
    /// Adds a state item (`state_items.new`); both zone nodes gain matching sockets.
    ///
    /// The returned key is rejected after any mutation of this collection — see [the items
    /// module](super::items) for the validity rules.
    ///
    /// # Errors
    ///
    /// Returns the [`state_items`](Self::state_items) preflight errors without mutating. Once
    /// `state_items.new` is dispatched, every failure is reported as [`BlError::PartialMutation`].
    /// When `new` returns an item and a later readback (a missing item, a socket-type mismatch
    /// or any other collection change) fails, that item is removed again and a failed removal is
    /// reported alongside the error. When `new` raises or returns no item, nothing is removed:
    /// Blender may already have added the item.
    fn add_state_item(
        &self,
        access: SessionAccess<'_, '_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<NodeItemKey>;
    /// Removes `item` (`state_items.remove`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if `item` was issued for another document, and
    /// [`BlError::TypeError`] or [`BlError::ValueError`] if it belongs to another item family or
    /// collection or was invalidated by a later mutation, plus the
    /// [`state_items`](Self::state_items) preflight errors. Once `state_items.remove` is
    /// dispatched, a Python error or unexpected remaining items are reported as
    /// [`BlError::PartialMutation`].
    fn remove_state_item(&self, access: SessionAccess<'_, '_>, item: &NodeItemKey) -> Result<()>;
    /// Removes the item at `index` (fetches a fresh handle via `state_items[index]`); the
    /// handle-free removal path — see [the items module](super::items) for why this matters when
    /// no live item handle exists.
    ///
    /// # Errors
    ///
    /// Returns the [`state_items`](Self::state_items) preflight errors and propagates Python's
    /// `IndexError` if `index` is out of range. Once `state_items.remove` is dispatched, a Python
    /// error or unexpected remaining items are reported as [`BlError::PartialMutation`].
    fn remove_state_item_at(&self, access: SessionAccess<'_, '_>, index: usize) -> Result<()>;
    /// Removes all state items (`state_items.clear`).
    ///
    /// # Errors
    ///
    /// Returns the [`state_items`](Self::state_items) preflight errors. Once `state_items.clear` is
    /// dispatched, a Python error or any item left in the collection is reported as
    /// [`BlError::PartialMutation`].
    fn clear_state_items(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Moves the item at `from_index` to `to_index` (`state_items.move`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if either index is outside the collection, plus the
    /// [`state_items`](Self::state_items) preflight errors. Once `state_items.move` is dispatched,
    /// a Python error or an unexpected item order is reported as [`BlError::PartialMutation`].
    fn move_state_item(
        &self,
        access: SessionAccess<'_, '_>,
        from_index: usize,
        to_index: usize,
    ) -> Result<()>;
}

impl<T: GeometryNodeSimulationOutputMethods> GeometryNodeSimulationOutputExt for T {
    fn state_items(&self, access: SessionAccess<'_, '_>) -> Result<NodeItemCollection> {
        let py = access.checked_python()?;
        items_collection(
            self.__pyo3_obj().bind(py),
            "state_items",
            ItemKind::SimulationState,
        )
    }

    fn add_state_item(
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
            "state_items",
            socket_type,
            name,
            ItemKind::SimulationState,
        )
    }

    fn remove_state_item(&self, access: SessionAccess<'_, '_>, item: &NodeItemKey) -> Result<()> {
        let py = access.checked_python()?;
        items_remove(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "state_items",
            item,
            ItemKind::SimulationState,
        )
    }

    fn remove_state_item_at(&self, access: SessionAccess<'_, '_>, index: usize) -> Result<()> {
        let py = access.checked_python()?;
        items_remove_at(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "state_items",
            index,
            ItemKind::SimulationState,
        )
    }

    fn clear_state_items(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.checked_python()?;
        items_clear(
            access,
            self.__pyo3_obj().bind(py),
            py,
            "state_items",
            ItemKind::SimulationState,
        )
    }

    fn move_state_item(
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
            "state_items",
            from_index,
            to_index,
            ItemKind::SimulationState,
        )
    }
}
