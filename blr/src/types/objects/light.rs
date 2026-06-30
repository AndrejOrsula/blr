//! Ergonomics for the generated [`Light`] data-block newtype.
//!
//! `color` and `specular_factor` are single generated setters on [`LightMethods`] (re-exported
//! here); this trait only adds `set_energy`, which the generated base trait lacks because `energy`
//! is declared on each light *subtype* (point/sun/spot/area) rather than the shared base. Obtain a
//! [`Light`] from a light object via
//! [`ObjectExt::light_data`](super::object::ObjectExt::light_data).
use crate::result::Result;
use pyo3::{intern, prelude::*};

// Re-exported (publicly) so callers can name the type and reach the generated `color` /
// `specular_factor` setters via `blr::types::*` without importing from `blr_sys`.
pub use blr_sys::bpy::types::{Light, LightMethods};

/// Ergonomic extension methods for the generated [`Light`] data-block newtype.
pub trait LightExt: Sized {
    /// Sets the light's power (watts; irradiance in W/m² for sun lamps).
    fn set_energy(&self, py: Python, energy: f64) -> Result<()>;
}

impl LightExt for Light {
    fn set_energy(&self, py: Python, energy: f64) -> Result<()> {
        // `energy` is defined on each light subtype's RNA (PointLight/SunLight/...), not the shared
        // `Light` base, so it is absent from the generated base trait. The wrapped data-block is a
        // concrete subtype at runtime, so set it dynamically.
        self.bind(py).setattr(intern!(py, "energy"), energy)?;
        Ok(())
    }
}
