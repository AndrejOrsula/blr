//! Subtype ergonomics for the generated [`Modifier`] newtype.
//!
//! A modifier obtained from [`ObjectExt::add_modifier`](super::object::ObjectExt::add_modifier)
//! wraps the concrete subtype instance at runtime, so a checked downcast to the matching subtype
//! succeeds and unlocks its generated setters (e.g. `m.as_subsurf(py)?.set_levels(py, 3)?`; the
//! subtype method traits are in the prelude). Downcasting to the WRONG subtype fails with an
//! error (checked isinstance), never a panic.
use crate::result::Result;
use crate::types::nodes::NodesModifier;
use blr_sys::bpy::types::Modifier;
use blr_sys::PyObjectBase;
use pyo3::prelude::*;

// Re-exported (publicly) so callers can name the subtype newtypes via `blr::types::*` without
// importing from `blr_sys`. The subtype method traits (SubsurfModifierMethods, ...) are in the
// prelude.
pub use blr_sys::bpy::types::{
    ArrayModifier, BevelModifier, BooleanModifier, CastModifier, ClothModifier, DecimateModifier,
    DisplaceModifier, FluidModifier, MirrorModifier, RemeshModifier, ShrinkwrapModifier,
    SimpleDeformModifier, SolidifyModifier, SubsurfModifier, WaveModifier, WeldModifier,
    WireframeModifier,
};

/// Ergonomic subtype downcasts for the generated [`Modifier`] newtype.
pub trait ModifierExt: Sized {
    /// Downcasts to the concrete [`ClothModifier`], erroring if this modifier is not a cloth.
    fn as_cloth(&self, py: Python) -> Result<ClothModifier>;
    /// Downcasts to the concrete [`SubsurfModifier`], erroring if this modifier is not a subsurf.
    fn as_subsurf(&self, py: Python) -> Result<SubsurfModifier>;
    /// Downcasts to the concrete [`MirrorModifier`], erroring if this modifier is not a mirror.
    fn as_mirror(&self, py: Python) -> Result<MirrorModifier>;
    /// Downcasts to the concrete [`ArrayModifier`], erroring if this modifier is not an array.
    fn as_array(&self, py: Python) -> Result<ArrayModifier>;
    /// Downcasts to the concrete [`SolidifyModifier`], erroring if this modifier is not a solidify.
    fn as_solidify(&self, py: Python) -> Result<SolidifyModifier>;
    /// Downcasts to the concrete [`BevelModifier`], erroring if this modifier is not a bevel.
    fn as_bevel(&self, py: Python) -> Result<BevelModifier>;
    /// Downcasts to the concrete [`BooleanModifier`], erroring if this modifier is not a boolean.
    fn as_boolean(&self, py: Python) -> Result<BooleanModifier>;
    /// Downcasts to the concrete [`DecimateModifier`], erroring if this modifier is not a decimate.
    fn as_decimate(&self, py: Python) -> Result<DecimateModifier>;
    /// Downcasts to the concrete [`RemeshModifier`], erroring if this modifier is not a remesh.
    fn as_remesh(&self, py: Python) -> Result<RemeshModifier>;
    /// Downcasts to the concrete [`ShrinkwrapModifier`], erroring if this modifier is not a shrinkwrap.
    fn as_shrinkwrap(&self, py: Python) -> Result<ShrinkwrapModifier>;
    /// Downcasts to the concrete [`DisplaceModifier`], erroring if this modifier is not a displace.
    fn as_displace(&self, py: Python) -> Result<DisplaceModifier>;
    /// Downcasts to the concrete [`WeldModifier`], erroring if this modifier is not a weld.
    fn as_weld(&self, py: Python) -> Result<WeldModifier>;
    /// Downcasts to the concrete [`CastModifier`], erroring if this modifier is not a cast.
    fn as_cast(&self, py: Python) -> Result<CastModifier>;
    /// Downcasts to the concrete [`WaveModifier`], erroring if this modifier is not a wave.
    fn as_wave(&self, py: Python) -> Result<WaveModifier>;
    /// Downcasts to the concrete [`WireframeModifier`], erroring if this modifier is not a wireframe.
    fn as_wireframe(&self, py: Python) -> Result<WireframeModifier>;
    /// Downcasts to the concrete [`SimpleDeformModifier`], erroring if this modifier is not a simple-deform.
    fn as_simple_deform(&self, py: Python) -> Result<SimpleDeformModifier>;
    /// Downcasts to the concrete [`FluidModifier`], erroring if this modifier is not a fluid.
    fn as_fluid(&self, py: Python) -> Result<FluidModifier>;
    /// Checked downcast to a geometry-nodes modifier (`type == 'NODES'`).
    fn as_nodes(&self, py: Python) -> Result<NodesModifier>;
}

impl ModifierExt for Modifier {
    fn as_cloth(&self, py: Python) -> Result<ClothModifier> {
        Ok(self.downcast::<ClothModifier>(py)?)
    }

    fn as_subsurf(&self, py: Python) -> Result<SubsurfModifier> {
        Ok(self.downcast::<SubsurfModifier>(py)?)
    }

    fn as_mirror(&self, py: Python) -> Result<MirrorModifier> {
        Ok(self.downcast::<MirrorModifier>(py)?)
    }

    fn as_array(&self, py: Python) -> Result<ArrayModifier> {
        Ok(self.downcast::<ArrayModifier>(py)?)
    }

    fn as_solidify(&self, py: Python) -> Result<SolidifyModifier> {
        Ok(self.downcast::<SolidifyModifier>(py)?)
    }

    fn as_bevel(&self, py: Python) -> Result<BevelModifier> {
        Ok(self.downcast::<BevelModifier>(py)?)
    }

    fn as_boolean(&self, py: Python) -> Result<BooleanModifier> {
        Ok(self.downcast::<BooleanModifier>(py)?)
    }

    fn as_decimate(&self, py: Python) -> Result<DecimateModifier> {
        Ok(self.downcast::<DecimateModifier>(py)?)
    }

    fn as_remesh(&self, py: Python) -> Result<RemeshModifier> {
        Ok(self.downcast::<RemeshModifier>(py)?)
    }

    fn as_shrinkwrap(&self, py: Python) -> Result<ShrinkwrapModifier> {
        Ok(self.downcast::<ShrinkwrapModifier>(py)?)
    }

    fn as_displace(&self, py: Python) -> Result<DisplaceModifier> {
        Ok(self.downcast::<DisplaceModifier>(py)?)
    }

    fn as_weld(&self, py: Python) -> Result<WeldModifier> {
        Ok(self.downcast::<WeldModifier>(py)?)
    }

    fn as_cast(&self, py: Python) -> Result<CastModifier> {
        Ok(self.downcast::<CastModifier>(py)?)
    }

    fn as_wave(&self, py: Python) -> Result<WaveModifier> {
        Ok(self.downcast::<WaveModifier>(py)?)
    }

    fn as_wireframe(&self, py: Python) -> Result<WireframeModifier> {
        Ok(self.downcast::<WireframeModifier>(py)?)
    }

    fn as_simple_deform(&self, py: Python) -> Result<SimpleDeformModifier> {
        Ok(self.downcast::<SimpleDeformModifier>(py)?)
    }

    fn as_fluid(&self, py: Python) -> Result<FluidModifier> {
        Ok(self.downcast::<FluidModifier>(py)?)
    }

    fn as_nodes(&self, py: Python) -> Result<NodesModifier> {
        Ok(self.downcast::<NodesModifier>(py)?)
    }
}
