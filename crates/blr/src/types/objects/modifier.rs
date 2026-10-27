//! Subtype ergonomics for the generated [`Modifier`] newtype.
//!
//! A modifier obtained from [`ObjectExt::add_modifier`](super::object::ObjectExt::add_modifier)
//! wraps the concrete subtype instance at runtime, so a checked downcast to the matching subtype
//! succeeds and unlocks its generated setters (e.g. `m.as_subsurf(access)?.set_levels(py, 3)?`;
//! the downcast uses checked [`SessionAccess`], while generated setters take `PyO3`'s Python token;
//! the subtype method traits are in the prelude). Downcasting to the WRONG subtype fails with an
//! error (checked isinstance), never a panic.
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::types::nodes::NodesModifier;
use blr_sys::PyObjectBase;
use blr_sys::bpy::types::Modifier;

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
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this modifier is not a
    /// `ClothModifier`. Python errors from resolving the class or from the `isinstance` check are
    /// propagated.
    fn as_cloth(&self, access: SessionAccess<'_, '_>) -> Result<ClothModifier>;
    /// Downcasts to the concrete [`SubsurfModifier`], erroring if this modifier is not a subsurf.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this modifier is not a
    /// `SubsurfModifier`. Python errors from resolving the class or from the `isinstance` check are
    /// propagated.
    fn as_subsurf(&self, access: SessionAccess<'_, '_>) -> Result<SubsurfModifier>;
    /// Downcasts to the concrete [`MirrorModifier`], erroring if this modifier is not a mirror.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this modifier is not a
    /// `MirrorModifier`. Python errors from resolving the class or from the `isinstance` check are
    /// propagated.
    fn as_mirror(&self, access: SessionAccess<'_, '_>) -> Result<MirrorModifier>;
    /// Downcasts to the concrete [`ArrayModifier`], erroring if this modifier is not an array.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this modifier is not a
    /// `ArrayModifier`. Python errors from resolving the class or from the `isinstance` check are
    /// propagated.
    fn as_array(&self, access: SessionAccess<'_, '_>) -> Result<ArrayModifier>;
    /// Downcasts to the concrete [`SolidifyModifier`], erroring if this modifier is not a solidify.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this modifier is not a
    /// `SolidifyModifier`. Python errors from resolving the class or from the `isinstance` check
    /// are propagated.
    fn as_solidify(&self, access: SessionAccess<'_, '_>) -> Result<SolidifyModifier>;
    /// Downcasts to the concrete [`BevelModifier`], erroring if this modifier is not a bevel.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this modifier is not a
    /// `BevelModifier`. Python errors from resolving the class or from the `isinstance` check are
    /// propagated.
    fn as_bevel(&self, access: SessionAccess<'_, '_>) -> Result<BevelModifier>;
    /// Downcasts to the concrete [`BooleanModifier`], erroring if this modifier is not a boolean.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this modifier is not a
    /// `BooleanModifier`. Python errors from resolving the class or from the `isinstance` check are
    /// propagated.
    fn as_boolean(&self, access: SessionAccess<'_, '_>) -> Result<BooleanModifier>;
    /// Downcasts to the concrete [`DecimateModifier`], erroring if this modifier is not a decimate.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this modifier is not a
    /// `DecimateModifier`. Python errors from resolving the class or from the `isinstance` check
    /// are propagated.
    fn as_decimate(&self, access: SessionAccess<'_, '_>) -> Result<DecimateModifier>;
    /// Downcasts to the concrete [`RemeshModifier`], erroring if this modifier is not a remesh.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this modifier is not a
    /// `RemeshModifier`. Python errors from resolving the class or from the `isinstance` check are
    /// propagated.
    fn as_remesh(&self, access: SessionAccess<'_, '_>) -> Result<RemeshModifier>;
    /// Downcasts to the concrete [`ShrinkwrapModifier`], erroring if this modifier is not a shrinkwrap.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this modifier is not a
    /// `ShrinkwrapModifier`. Python errors from resolving the class or from the `isinstance` check
    /// are propagated.
    fn as_shrinkwrap(&self, access: SessionAccess<'_, '_>) -> Result<ShrinkwrapModifier>;
    /// Downcasts to the concrete [`DisplaceModifier`], erroring if this modifier is not a displace.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this modifier is not a
    /// `DisplaceModifier`. Python errors from resolving the class or from the `isinstance` check
    /// are propagated.
    fn as_displace(&self, access: SessionAccess<'_, '_>) -> Result<DisplaceModifier>;
    /// Downcasts to the concrete [`WeldModifier`], erroring if this modifier is not a weld.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this modifier is not a
    /// `WeldModifier`. Python errors from resolving the class or from the `isinstance` check are
    /// propagated.
    fn as_weld(&self, access: SessionAccess<'_, '_>) -> Result<WeldModifier>;
    /// Downcasts to the concrete [`CastModifier`], erroring if this modifier is not a cast.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this modifier is not a
    /// `CastModifier`. Python errors from resolving the class or from the `isinstance` check are
    /// propagated.
    fn as_cast(&self, access: SessionAccess<'_, '_>) -> Result<CastModifier>;
    /// Downcasts to the concrete [`WaveModifier`], erroring if this modifier is not a wave.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this modifier is not a
    /// `WaveModifier`. Python errors from resolving the class or from the `isinstance` check are
    /// propagated.
    fn as_wave(&self, access: SessionAccess<'_, '_>) -> Result<WaveModifier>;
    /// Downcasts to the concrete [`WireframeModifier`], erroring if this modifier is not a wireframe.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this modifier is not a
    /// `WireframeModifier`. Python errors from resolving the class or from the `isinstance` check
    /// are propagated.
    fn as_wireframe(&self, access: SessionAccess<'_, '_>) -> Result<WireframeModifier>;
    /// Downcasts to the concrete [`SimpleDeformModifier`], erroring if this modifier is not a simple-deform.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this modifier is not a
    /// `SimpleDeformModifier`. Python errors from resolving the class or from the `isinstance`
    /// check are propagated.
    fn as_simple_deform(&self, access: SessionAccess<'_, '_>) -> Result<SimpleDeformModifier>;
    /// Downcasts to the concrete [`FluidModifier`], erroring if this modifier is not a fluid.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this modifier is not a
    /// `FluidModifier`. Python errors from resolving the class or from the `isinstance` check are
    /// propagated.
    fn as_fluid(&self, access: SessionAccess<'_, '_>) -> Result<FluidModifier>;
    /// Checked downcast to a geometry-nodes modifier (`type == 'NODES'`).
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this modifier is not a
    /// `NodesModifier`. Python errors from resolving the class or from the `isinstance` check are
    /// propagated.
    fn as_nodes(&self, access: SessionAccess<'_, '_>) -> Result<NodesModifier>;
}

impl ModifierExt for Modifier {
    fn as_cloth(&self, access: SessionAccess<'_, '_>) -> Result<ClothModifier> {
        Ok(self.downcast::<ClothModifier>(access.checked_python()?)?)
    }

    fn as_subsurf(&self, access: SessionAccess<'_, '_>) -> Result<SubsurfModifier> {
        Ok(self.downcast::<SubsurfModifier>(access.checked_python()?)?)
    }

    fn as_mirror(&self, access: SessionAccess<'_, '_>) -> Result<MirrorModifier> {
        Ok(self.downcast::<MirrorModifier>(access.checked_python()?)?)
    }

    fn as_array(&self, access: SessionAccess<'_, '_>) -> Result<ArrayModifier> {
        Ok(self.downcast::<ArrayModifier>(access.checked_python()?)?)
    }

    fn as_solidify(&self, access: SessionAccess<'_, '_>) -> Result<SolidifyModifier> {
        Ok(self.downcast::<SolidifyModifier>(access.checked_python()?)?)
    }

    fn as_bevel(&self, access: SessionAccess<'_, '_>) -> Result<BevelModifier> {
        Ok(self.downcast::<BevelModifier>(access.checked_python()?)?)
    }

    fn as_boolean(&self, access: SessionAccess<'_, '_>) -> Result<BooleanModifier> {
        Ok(self.downcast::<BooleanModifier>(access.checked_python()?)?)
    }

    fn as_decimate(&self, access: SessionAccess<'_, '_>) -> Result<DecimateModifier> {
        Ok(self.downcast::<DecimateModifier>(access.checked_python()?)?)
    }

    fn as_remesh(&self, access: SessionAccess<'_, '_>) -> Result<RemeshModifier> {
        Ok(self.downcast::<RemeshModifier>(access.checked_python()?)?)
    }

    fn as_shrinkwrap(&self, access: SessionAccess<'_, '_>) -> Result<ShrinkwrapModifier> {
        Ok(self.downcast::<ShrinkwrapModifier>(access.checked_python()?)?)
    }

    fn as_displace(&self, access: SessionAccess<'_, '_>) -> Result<DisplaceModifier> {
        Ok(self.downcast::<DisplaceModifier>(access.checked_python()?)?)
    }

    fn as_weld(&self, access: SessionAccess<'_, '_>) -> Result<WeldModifier> {
        Ok(self.downcast::<WeldModifier>(access.checked_python()?)?)
    }

    fn as_cast(&self, access: SessionAccess<'_, '_>) -> Result<CastModifier> {
        Ok(self.downcast::<CastModifier>(access.checked_python()?)?)
    }

    fn as_wave(&self, access: SessionAccess<'_, '_>) -> Result<WaveModifier> {
        Ok(self.downcast::<WaveModifier>(access.checked_python()?)?)
    }

    fn as_wireframe(&self, access: SessionAccess<'_, '_>) -> Result<WireframeModifier> {
        Ok(self.downcast::<WireframeModifier>(access.checked_python()?)?)
    }

    fn as_simple_deform(&self, access: SessionAccess<'_, '_>) -> Result<SimpleDeformModifier> {
        Ok(self.downcast::<SimpleDeformModifier>(access.checked_python()?)?)
    }

    fn as_fluid(&self, access: SessionAccess<'_, '_>) -> Result<FluidModifier> {
        Ok(self.downcast::<FluidModifier>(access.checked_python()?)?)
    }

    fn as_nodes(&self, access: SessionAccess<'_, '_>) -> Result<NodesModifier> {
        Ok(self.downcast::<NodesModifier>(access.checked_python()?)?)
    }
}
