//! Ergonomics for the generated [`Light`] data-block newtype.
//!
//! `color` and `specular_factor` are single generated setters on [`LightMethods`] (re-exported
//! here); this trait only adds `set_energy`, which the generated base trait lacks because `energy`
//! is declared on each light *subtype* (point/sun/spot/area) rather than the shared base. Obtain a
//! [`Light`] from a light object via
//! [`ObjectExt::light_data`](super::object::ObjectExt::light_data).
use crate::result::Result;
use crate::runtime::SessionAccess;
use blr_sys::PyObjectBase;
use pyo3::intern;

// Re-exported (publicly) so callers can name the base + subtype types and reach the generated
// `color`/`specular_factor` (base) and subtype setters via `blr::types::*` without importing from
// `blr_sys`. The subtype method traits (SunLightMethods, ...) are in the prelude.
pub use blr_sys::bpy::types::{AreaLight, Light, LightMethods, PointLight, SpotLight, SunLight};

/// Ergonomic extension methods for the generated [`Light`] data-block newtype.
///
/// The `as_*_light` accessors checked-downcast to a concrete subtype so its subtype-specific
/// generated setters (e.g. `SunLight::set_angle`, `SpotLight::set_spot_size`) become reachable.
pub trait LightExt: Sized {
    /// Sets the light's power (watts; irradiance in W/m² for sun lamps).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`](crate::BlError::ValueError) off the owner thread and
    /// [`BlError::DependencyError`](crate::BlError::DependencyError) after terminal runtime
    /// invalidation. Propagates the Python exception if assigning `energy` on the underlying light
    /// subtype raises.
    fn set_energy(&self, access: SessionAccess<'_, '_>, energy: f64) -> Result<()>;
    /// Downcasts to the concrete [`SunLight`], erroring if this light is not a sun.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, wrapped as [`BlError::PyError`](crate::BlError::PyError), if
    /// this light is not a sun, and propagates exceptions from the type check. Also returns
    /// [`BlError::ValueError`](crate::BlError::ValueError) off the owner thread and
    /// [`BlError::DependencyError`](crate::BlError::DependencyError) after terminal runtime
    /// invalidation.
    fn as_sun_light(&self, access: SessionAccess<'_, '_>) -> Result<SunLight>;
    /// Downcasts to the concrete [`SpotLight`], erroring if this light is not a spot.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, wrapped as [`BlError::PyError`](crate::BlError::PyError), if
    /// this light is not a spot, and propagates exceptions from the type check. Also returns
    /// [`BlError::ValueError`](crate::BlError::ValueError) off the owner thread and
    /// [`BlError::DependencyError`](crate::BlError::DependencyError) after terminal runtime
    /// invalidation.
    fn as_spot_light(&self, access: SessionAccess<'_, '_>) -> Result<SpotLight>;
    /// Downcasts to the concrete [`AreaLight`], erroring if this light is not an area light.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, wrapped as [`BlError::PyError`](crate::BlError::PyError), if
    /// this light is not an area light, and propagates exceptions from the type check. Also returns
    /// [`BlError::ValueError`](crate::BlError::ValueError) off the owner thread and
    /// [`BlError::DependencyError`](crate::BlError::DependencyError) after terminal runtime
    /// invalidation.
    fn as_area_light(&self, access: SessionAccess<'_, '_>) -> Result<AreaLight>;
    /// Downcasts to the concrete [`PointLight`], erroring if this light is not a point light.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, wrapped as [`BlError::PyError`](crate::BlError::PyError), if
    /// this light is not a point light, and propagates exceptions from the type check. Also returns
    /// [`BlError::ValueError`](crate::BlError::ValueError) off the owner thread and
    /// [`BlError::DependencyError`](crate::BlError::DependencyError) after terminal runtime
    /// invalidation.
    fn as_point_light(&self, access: SessionAccess<'_, '_>) -> Result<PointLight>;
}

impl LightExt for Light {
    fn set_energy(&self, access: SessionAccess<'_, '_>, energy: f64) -> Result<()> {
        use pyo3::types::PyAnyMethods;

        let py = access.checked_python()?;
        // `energy` is defined on each light subtype's RNA (PointLight/SunLight/...), not the shared
        // `Light` base, so it is absent from the generated base trait. The wrapped data-block is a
        // concrete subtype at runtime, so set it dynamically.
        self.bind(py).setattr(intern!(py, "energy"), energy)?;
        Ok(())
    }

    fn as_sun_light(&self, access: SessionAccess<'_, '_>) -> Result<SunLight> {
        Ok(self.downcast::<SunLight>(access.checked_python()?)?)
    }

    fn as_spot_light(&self, access: SessionAccess<'_, '_>) -> Result<SpotLight> {
        Ok(self.downcast::<SpotLight>(access.checked_python()?)?)
    }

    fn as_area_light(&self, access: SessionAccess<'_, '_>) -> Result<AreaLight> {
        Ok(self.downcast::<AreaLight>(access.checked_python()?)?)
    }

    fn as_point_light(&self, access: SessionAccess<'_, '_>) -> Result<PointLight> {
        Ok(self.downcast::<PointLight>(access.checked_python()?)?)
    }
}
