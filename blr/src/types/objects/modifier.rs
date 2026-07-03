//! Subtype ergonomics for the generated [`Modifier`] newtype.
//!
//! A modifier obtained from [`ObjectExt::add_modifier`](super::object::ObjectExt::add_modifier)
//! wraps the concrete subtype instance at runtime, so a checked downcast to the matching subtype
//! succeeds and unlocks its generated setters (e.g. `m.as_subsurf(py)?.set_levels(py, 3)?`; the
//! subtype method traits are in the prelude). Downcasting to the WRONG subtype fails with an
//! error (checked isinstance), never a panic.
use crate::result::Result;
use blr_sys::bpy::types::Modifier;
use blr_sys::PyObjectBase;
use pyo3::prelude::*;

// Re-exported (publicly) so callers can name the subtype newtypes via `blr::types::*` without
// importing from `blr_sys`. The subtype method traits (SubsurfModifierMethods, ...) are in the
// prelude.
pub use blr_sys::bpy::types::{
    ArrayModifier, BevelModifier, MirrorModifier, SolidifyModifier, SubsurfModifier,
};

/// Ergonomic subtype downcasts for the generated [`Modifier`] newtype.
pub trait ModifierExt: Sized {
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
}

impl ModifierExt for Modifier {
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
}
