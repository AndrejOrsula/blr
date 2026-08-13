//! Ergonomics for the generated [`Camera`] data-block newtype — paired-axis intrinsic combos.
//!
//! Most camera intrinsics are single generated setters on [`CameraMethods`] (`set_lens`,
//! `set_angle`, `set_type`, ...), so this trait only adds the paired-axis combos that would
//! otherwise need two calls. Obtain a [`Camera`] from a camera object via
//! [`ObjectExt::camera_data`](super::object::ObjectExt::camera_data).
use crate::result::Result;
use crate::runtime::SessionAccess;

// Re-exported (publicly) so callers can name the type / enum and reach the generated intrinsic
// setters via `blr::types::*` without importing from `blr_sys`; the `pub use` of `CameraMethods`
// also brings its setters into scope for the combos below.
pub use blr_sys::bpy::types::{Camera, CameraMethods, Camera_type};

/// Ergonomic extension methods for the generated [`Camera`] data-block newtype.
pub trait CameraExt: Sized {
    /// Sets both near and far clipping distances (`clip_start`, `clip_end`).
    fn set_clip(&self, access: SessionAccess<'_, '_>, start: f64, end: f64) -> Result<()>;
    /// Sets both sensor dimensions in millimetres (`sensor_width`, `sensor_height`).
    fn set_sensor(&self, access: SessionAccess<'_, '_>, width: f64, height: f64) -> Result<()>;
}

impl CameraExt for Camera {
    fn set_clip(&self, access: SessionAccess<'_, '_>, start: f64, end: f64) -> Result<()> {
        let py = access.raw_python();
        self.set_clip_start(py, start)?;
        self.set_clip_end(py, end)?;
        Ok(())
    }

    fn set_sensor(&self, access: SessionAccess<'_, '_>, width: f64, height: f64) -> Result<()> {
        let py = access.raw_python();
        self.set_sensor_width(py, width)?;
        self.set_sensor_height(py, height)?;
        Ok(())
    }
}
