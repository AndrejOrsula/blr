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
//! [`SimulationStateItem`] is valid only until the next mutation of `state_items`.
//!
//! # Example
//!
//! ```no_run
//! use blr::prelude::*;
//! use blr::{GeometryNodeTree, SimulationStateItem_attribute_domain, SocketItemType};
//!
//! pyo3::Python::initialize();
//! pyo3::Python::attach(|py| -> BlResult<()> {
//!     let _blend = BlendProject::empty(py)?;
//!     let tree = GeometryNodeTree::new(py, "Simulation")?;
//!
//!     // Zone pairing: the input/output node pair defines the simulation zone. The output
//!     // node is created WITH a default "Geometry" state item, so the zone is geometry-ready.
//!     let (sim_in, sim_out) = tree.add_simulation_zone(py)?;
//!     assert_eq!(sim_in.paired_output_node(py)?.name(py)?, sim_out.name(py)?);
//!
//!     // State-item editing lives on the OUTPUT node; attribute_domain governs how data-typed
//!     // items (Float/Vector/...) are stored on the geometry.
//!     let velocity = sim_out.add_state_item(py, SocketItemType::Vector, "Velocity")?;
//!     velocity.set_attribute_domain(py, &SimulationStateItem_attribute_domain::Point)?;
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
    GeometryNodeSimulationInputMethods, GeometryNodeSimulationOutputMethods, NodeTreeMethods,
};
use blr_sys::PyObjectBase;
use pyo3::prelude::*;

// Re-exported (publicly) so callers can name the node/item types via `blr::types::...`.
pub use blr_sys::bpy::types::{
    GeometryNodeSimulationInput, GeometryNodeSimulationOutput, SimulationStateItem,
    SimulationStateItem_attribute_domain,
};

/// Simulation-zone creation on any node tree.
pub trait NodeTreeSimulationExt {
    /// Adds a paired [`GeometryNodeSimulationInput`]/[`GeometryNodeSimulationOutput`] zone.
    /// Errors with [`BlError::ValueError`] if Blender declines the pairing.
    ///
    /// Blender creates the output node WITH a default `Geometry` state item (probe-verified on
    /// 5.2.0 final), so the zone is geometry-ready as returned; adding another item named
    /// `Geometry` would be deduplicated to `Geometry.001` (Blender's standard suffixing).
    fn add_simulation_zone(
        &self,
        py: Python<'_>,
    ) -> Result<(GeometryNodeSimulationInput, GeometryNodeSimulationOutput)>;
}

impl<T: NodeTreeMethods> NodeTreeSimulationExt for T {
    fn add_simulation_zone(
        &self,
        py: Python<'_>,
    ) -> Result<(GeometryNodeSimulationInput, GeometryNodeSimulationOutput)> {
        let input: GeometryNodeSimulationInput = self.add_node(py)?;
        let output: GeometryNodeSimulationOutput = self.add_node(py)?;
        if !input.pair_with_output(py, output.as_ref())? {
            // Pairing declined: remove both freshly added nodes so the failure leaves the tree
            // unchanged (best-effort; the pairing decline is the meaningful error).
            let _ = self.remove_node(py, output.as_ref());
            let _ = self.remove_node(py, input.as_ref());
            return Err(BlError::ValueError(
                "pairing GeometryNodeSimulationInput with GeometryNodeSimulationOutput was declined"
                    .to_string(),
            ));
        }
        Ok((input, output))
    }
}

/// Typed pairing read-back for [`GeometryNodeSimulationInput`].
pub trait GeometryNodeSimulationInputExt {
    /// The paired output node, downcast to the concrete [`GeometryNodeSimulationOutput`] (the
    /// generated
    /// [`paired_output`](GeometryNodeSimulationInputMethods::paired_output) returns the bare
    /// `Option<Node>`). Errors with [`BlError::ValueError`] if the node is unpaired.
    fn paired_output_node(&self, py: Python<'_>) -> Result<GeometryNodeSimulationOutput>;
}

impl<T: GeometryNodeSimulationInputMethods> GeometryNodeSimulationInputExt for T {
    fn paired_output_node(&self, py: Python<'_>) -> Result<GeometryNodeSimulationOutput> {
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
    /// Adds a state item (`state_items.new`); both zone nodes gain matching sockets.
    ///
    /// The returned item is valid only until the next mutation of this collection — see [the
    /// items module](super::items) for the validity rules.
    fn add_state_item(
        &self,
        py: Python<'_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<SimulationStateItem>;
    /// Removes `item` (`state_items.remove`).
    fn remove_state_item(&self, py: Python<'_>, item: &SimulationStateItem) -> Result<()>;
    /// Removes the item at `index` (fetches a fresh handle via `state_items[index]`); the
    /// handle-free removal path — see [the items module](super::items) for why this matters when
    /// no live item handle exists.
    fn remove_state_item_at(&self, py: Python<'_>, index: usize) -> Result<()>;
    /// Removes all state items (`state_items.clear`).
    fn clear_state_items(&self, py: Python<'_>) -> Result<()>;
    /// Moves the item at `from_index` to `to_index` (`state_items.move`).
    fn move_state_item(&self, py: Python<'_>, from_index: usize, to_index: usize) -> Result<()>;
}

impl<T: GeometryNodeSimulationOutputMethods> GeometryNodeSimulationOutputExt for T {
    fn add_state_item(
        &self,
        py: Python<'_>,
        socket_type: SocketItemType,
        name: &str,
    ) -> Result<SimulationStateItem> {
        items_new(
            self.__pyo3_obj().bind(py),
            py,
            "state_items",
            socket_type,
            name,
        )
    }

    fn remove_state_item(&self, py: Python<'_>, item: &SimulationStateItem) -> Result<()> {
        items_remove(self.__pyo3_obj().bind(py), py, "state_items", item.bind(py))
    }

    fn remove_state_item_at(&self, py: Python<'_>, index: usize) -> Result<()> {
        items_remove_at(self.__pyo3_obj().bind(py), py, "state_items", index)
    }

    fn clear_state_items(&self, py: Python<'_>) -> Result<()> {
        items_clear(self.__pyo3_obj().bind(py), py, "state_items")
    }

    fn move_state_item(&self, py: Python<'_>, from_index: usize, to_index: usize) -> Result<()> {
        items_move(
            self.__pyo3_obj().bind(py),
            py,
            "state_items",
            from_index,
            to_index,
        )
    }
}
