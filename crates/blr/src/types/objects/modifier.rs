//! Checked downcasts for the generated [`Modifier`] newtype.
//!
//! [`ObjectExt::add_modifier`](super::object::ObjectExt::add_modifier) returns a wrapper around the
//! concrete modifier subtype. Downcast it to call subtype setters, for example
//! `m.as_subsurf(access)?.set_levels(py, 3)?`. Downcasts use checked [`SessionAccess`]. Generated
//! setters take `PyO3`'s Python token, and subtype method traits are in the prelude. A downcast to the
//! wrong subtype returns an error without panicking.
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
///
/// # Downcast errors
///
/// Each method checks that the wrapped Python object is an instance of its named concrete
/// modifier type. A mismatch raises Python `TypeError`, returned as [`crate::BlError::PyError`];
/// other Python errors while resolving the type or checking the instance also propagate as
/// `PyError`. Checked [`SessionAccess`] failures propagate as [`crate::BlError::ValueError`] when
/// called off the owner thread or [`crate::BlError::DependencyError`] after terminal runtime
/// invalidation. A failed cast returns an error and does not panic or change the wrapped object.
pub trait ModifierExt: Sized {
    /// Downcasts to [`ClothModifier`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ModifierExt#downcast-errors).
    fn as_cloth(&self, access: SessionAccess<'_, '_>) -> Result<ClothModifier>;
    /// Downcasts to [`SubsurfModifier`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ModifierExt#downcast-errors).
    fn as_subsurf(&self, access: SessionAccess<'_, '_>) -> Result<SubsurfModifier>;
    /// Downcasts to [`MirrorModifier`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ModifierExt#downcast-errors).
    fn as_mirror(&self, access: SessionAccess<'_, '_>) -> Result<MirrorModifier>;
    /// Downcasts to [`ArrayModifier`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ModifierExt#downcast-errors).
    fn as_array(&self, access: SessionAccess<'_, '_>) -> Result<ArrayModifier>;
    /// Downcasts to [`SolidifyModifier`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ModifierExt#downcast-errors).
    fn as_solidify(&self, access: SessionAccess<'_, '_>) -> Result<SolidifyModifier>;
    /// Downcasts to [`BevelModifier`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ModifierExt#downcast-errors).
    fn as_bevel(&self, access: SessionAccess<'_, '_>) -> Result<BevelModifier>;
    /// Downcasts to [`BooleanModifier`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ModifierExt#downcast-errors).
    fn as_boolean(&self, access: SessionAccess<'_, '_>) -> Result<BooleanModifier>;
    /// Downcasts to [`DecimateModifier`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ModifierExt#downcast-errors).
    fn as_decimate(&self, access: SessionAccess<'_, '_>) -> Result<DecimateModifier>;
    /// Downcasts to [`RemeshModifier`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ModifierExt#downcast-errors).
    fn as_remesh(&self, access: SessionAccess<'_, '_>) -> Result<RemeshModifier>;
    /// Downcasts to [`ShrinkwrapModifier`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ModifierExt#downcast-errors).
    fn as_shrinkwrap(&self, access: SessionAccess<'_, '_>) -> Result<ShrinkwrapModifier>;
    /// Downcasts to [`DisplaceModifier`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ModifierExt#downcast-errors).
    fn as_displace(&self, access: SessionAccess<'_, '_>) -> Result<DisplaceModifier>;
    /// Downcasts to [`WeldModifier`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ModifierExt#downcast-errors).
    fn as_weld(&self, access: SessionAccess<'_, '_>) -> Result<WeldModifier>;
    /// Downcasts to [`CastModifier`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ModifierExt#downcast-errors).
    fn as_cast(&self, access: SessionAccess<'_, '_>) -> Result<CastModifier>;
    /// Downcasts to [`WaveModifier`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ModifierExt#downcast-errors).
    fn as_wave(&self, access: SessionAccess<'_, '_>) -> Result<WaveModifier>;
    /// Downcasts to [`WireframeModifier`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ModifierExt#downcast-errors).
    fn as_wireframe(&self, access: SessionAccess<'_, '_>) -> Result<WireframeModifier>;
    /// Downcasts to [`SimpleDeformModifier`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ModifierExt#downcast-errors).
    fn as_simple_deform(&self, access: SessionAccess<'_, '_>) -> Result<SimpleDeformModifier>;
    /// Downcasts to [`FluidModifier`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ModifierExt#downcast-errors).
    fn as_fluid(&self, access: SessionAccess<'_, '_>) -> Result<FluidModifier>;
    /// Checked downcast to a geometry-nodes modifier (`type == 'NODES'`).
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ModifierExt#downcast-errors).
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
