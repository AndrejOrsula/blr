//! Ergonomics for the generated [`Image`] newtype — create/load images, read/write pixels, save.
//!
//! Images live in `bpy.data.images` (not on any object), so the constructors are associated
//! functions ([`Image::new`]/[`Image::load`]), following the [`crate::MaterialExt`] pattern. They
//! use raw pyo3 on the `bpy.data.images` attribute (like `material.rs`), passing only the required
//! arguments so Blender fills its own defaults.
//!
//! Pixels are read/written in bulk through `image.pixels.foreach_get`/`foreach_set`. `image.pixels`
//! is a flat float buffer in Blender's pixel-buffer order; `ImageExt` passes its components
//! through without channel or color-space conversion. Its current channel count is available from
//! [`ImageMethods::channels`](blr_sys::bpy::types::ImageMethods::channels), and the buffer length is
//! `width * height * channels`. These methods
//! take a *single* sequence argument (unlike the mesh `data.foreach_set("co", …)`). `size`,
//! `filepath`, `pack`, `file_format`, `colorspace_settings`, … are the generated
//! [`ImageMethods`](blr_sys::bpy::types::ImageMethods) (in the prelude).
//!
//! # Example
//!
//! ```no_run
//! use blr::prelude::*;
//!
//! fn main() -> BlResult<()> {
//!     let session = BlenderSession::initialize()?;
//!     let _blend = BlendProject::empty(&session)?;
//!     session.with_python(|access| {
//!         let image = Image::new(access, "Tex", 4, 4)?;
//!         let mut pixels = image.read_pixels(access)?;
//!         pixels.fill(0.5);
//!         image.write_pixels(access, &pixels)?;
//!         let _pixels = image.read_pixels(access)?;
//!         Ok(())
//!     })?;
//!     Ok(())
//! }
//! ```
use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use blr_sys::PyObjectBase;
use pyo3::intern;
use pyo3::types::PyAnyMethods;
use pyo3::types::PyDict;
use std::path::Path;

// Re-exported (publicly) so callers can name the type via `blr::types::Image`; the `pub use` also
// brings `Image` into scope for use within this module.
pub use blr_sys::bpy::types::Image;

/// Ergonomic extension methods for the generated [`Image`] newtype.
pub trait ImageExt: Sized {
    /// Creates a blank image named `name` in `bpy.data.images` (alpha disabled, 32-bit-float,
    /// non-data, non-tiled). Float-buffered so [`ImageExt::write_pixels`]/[`ImageExt::read_pixels`]
    /// round-trip exactly — Blender's own `float_buffer=False` default is an 8-bit/channel
    /// buffer, which quantizes `foreach_set` values (e.g. `0.5` comes back as `0.50196078...`,
    /// the nearest `n/255`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::PyError`] if `bpy.data.images.new` cannot be reached, Blender rejects
    /// the name or dimensions, or the result is not an `Image`.
    fn new(access: SessionAccess<'_, '_>, name: &str, width: u32, height: u32) -> Result<Self>;

    /// Loads an image from disk (`bpy.data.images.load`, `check_existing = true`).
    ///
    /// Blender may return an existing image datablock for this path. Changes through the returned
    /// handle then affect every user of that datablock; this operation does not promise an
    /// independent editable copy.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `filepath` is not valid UTF-8, and
    /// [`BlError::PyError`] if `bpy.data.images.load` cannot be reached, Blender cannot read the
    /// file, or the result is not an `Image`.
    fn load(access: SessionAccess<'_, '_>, filepath: impl AsRef<Path>) -> Result<Self>;

    /// Returns the image named `name`, or `None` if there is none such (`bpy.data.images.get`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::PyError`] if `bpy.data.images` cannot be reached, the lookup raises, or
    /// the found value is not an `Image`. A missing name is `Ok(None)`, not an error.
    fn try_from_name(access: SessionAccess<'_, '_>, name: &str) -> Result<Option<Self>>;

    /// Reads the flat float pixel buffer (`image.pixels.foreach_get`) in Blender's pixel-buffer
    /// order, with the current channel count reported by
    /// [`ImageMethods::channels`](blr_sys::bpy::types::ImageMethods::channels). No channel or
    /// color-space conversion is applied by this method.
    ///
    /// Copies the complete current buffer and uses temporary Python transfer storage. Callers
    /// must bound image dimensions and channels for their own memory budget. Fallible Rust
    /// allocation does not impose a process-memory quota or cover every Python/native allocation.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if the buffer byte length overflows or exceeds Python's
    /// maximum size, the result cannot be allocated, or Blender fills a buffer of unexpected
    /// length. Returns [`BlError::PyError`] if the image is stale or `pixels.foreach_get` raises.
    fn read_pixels(&self, access: SessionAccess<'_, '_>) -> Result<Vec<f32>>;

    /// Writes the flat float pixel buffer (`image.pixels.foreach_set`) in Blender's pixel-buffer
    /// order, with the current channel count reported by
    /// [`ImageMethods::channels`](blr_sys::bpy::types::ImageMethods::channels). Values are passed
    /// through without channel or color-space conversion. `pixels.len()` must equal the
    /// current buffer length (`width * height * channels`); a mismatch returns
    /// [`BlError::ValueError`].
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `pixels.len()` differs from the current buffer length or
    /// the staging buffer cannot be allocated, both before any write. Returns [`BlError::PyError`]
    /// if the image is stale or `pixels.foreach_set` raises.
    fn write_pixels(&self, access: SessionAccess<'_, '_>, pixels: &[f32]) -> Result<()>;

    /// Packs this image's data into the current Blender project (`Image.pack()` with no arguments).
    /// The packed data can travel with a later saved `.blend`; this method does not save a `.blend`
    /// file or write an external image file, and does not assign or save a path. To change stored
    /// path metadata afterward without refreshing image pixels, use the generated
    /// [`ImageMethods::set_filepath_raw`](blr_sys::bpy::types::ImageMethods::set_filepath_raw);
    /// `ImageMethods::set_filepath` may refresh image data.
    ///
    /// # Errors
    ///
    /// Session access and method lookup errors are returned before dispatch. If Blender reports an
    /// error after the pack call is attempted, the result is [`BlError::PartialMutation`] with zero
    /// confirmed steps and the original cause. No rollback is promised.
    fn pack_into_blend(&self, access: SessionAccess<'_, '_>) -> Result<()>
    where
        Self: PyObjectBase,
    {
        let py = access.checked_python()?;
        let pack = self.bind(py).getattr(intern!(py, "pack"))?;
        pack.call0().map_err(|source| BlError::PartialMutation {
            operation: "ImageExt::pack_into_blend",
            completed_steps: 0,
            source: Box::new(source.into()),
        })?;
        Ok(())
    }

    // Named save_as/resize (not save/scale) to avoid shadowing the generated ImageMethods::save/scale in the prelude.
    /// Saves the image to disk at `filepath` using the image's current `file_format` setting.
    /// The filename extension does not select the encoding; set
    /// [`ImageMethods::file_format`](blr_sys::bpy::types::ImageMethods::file_format) before calling
    /// if a particular format is required. This wraps `save` with `save_copy=True`,
    /// so this image's own source is left intact and it stays usable — e.g. resizable — after
    /// saving.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `filepath` is not valid UTF-8, before any save. Returns
    /// [`BlError::PyError`] if the image is stale or Blender's `save` raises, for example when the
    /// image has no pixel data or the file cannot be written.
    fn save_as(&self, access: SessionAccess<'_, '_>, filepath: impl AsRef<Path>) -> Result<()>;

    // Named save_as/resize (not save/scale) to avoid shadowing the generated ImageMethods::save/scale in the prelude.
    /// Resizes the image (wraps `scale`; Blender's frame/tile defaults).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::PyError`] if the image is stale or Blender's `scale` raises, for example
    /// when the image buffer cannot be loaded.
    fn resize(&self, access: SessionAccess<'_, '_>, width: u32, height: u32) -> Result<()>;
}

/// Measurement seam for the `BLR-PERF-01` write path.
///
/// Compiled only under `--cfg blr_perf_probe`. Image pixels are the largest bulk write the crate
/// performs, so this is where the `foreach_set` argument shape is cheapest to compare honestly.
#[cfg(blr_perf_probe)]
#[doc(hidden)]
pub mod perf_probe {
    use super::{BlError, Image, ImageExt, Result, SessionAccess};
    use blr_sys::PyObjectBase;
    use pyo3::intern;
    use pyo3::types::PyAnyMethods;

    /// The production write, reached through its real entry point.
    pub fn production_write_pixels(
        image: &Image,
        access: SessionAccess<'_, '_>,
        pixels: &[f32],
    ) -> Result<()> {
        image.write_pixels(access, pixels)
    }

    /// Candidate: hand `foreach_set` a native `array.array` instead of a Python list.
    ///
    /// The length precondition and error text are the production ones; only the argument shape
    /// differs, so a measured difference is attributable to that shape alone.
    /// The list-argument shape production used before the 2026-09-03 baseline replaced it.
    ///
    pub fn prior_list_write_pixels(
        image: &Image,
        access: SessionAccess<'_, '_>,
        pixels: &[f32],
    ) -> Result<()> {
        let py = access.checked_python()?;
        let pixel_array = image.bind(py).getattr(intern!(py, "pixels"))?;
        let expected = pixel_array.len()?;
        if pixels.len() != expected {
            return Err(BlError::ValueError(format!(
                "expected {expected} pixel value(s) (width*height*channels), got {}",
                pixels.len()
            )));
        }
        pixel_array.call_method1(intern!(py, "foreach_set"), (pixels,))?;
        Ok(())
    }
}

impl ImageExt for Image {
    fn new(access: SessionAccess<'_, '_>, name: &str, width: u32, height: u32) -> Result<Image> {
        use pyo3::types::PyDictMethods;

        let py = access.checked_python()?;
        // Blender 5.2 made `alpha` / `float_buffer` keyword-only on `BlendDataImages.new`.
        // `float_buffer=True` gives a 32-bit-float buffer so `foreach_set`/`foreach_get` round-trip
        // exactly; Blender's default (`float_buffer=False`) is an 8-bit/channel buffer that
        // quantizes values (e.g. `0.5` reads back as `0.50196...`, the nearest `n/255`).
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "alpha"), false)?;
        kwargs.set_item(intern!(py, "float_buffer"), true)?;
        Ok(py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "images"))?
            .call_method(
                intern!(py, "new"),
                (name, i64::from(width), i64::from(height)),
                Some(&kwargs),
            )?
            .extract()?)
    }

    fn load(access: SessionAccess<'_, '_>, filepath: impl AsRef<Path>) -> Result<Image> {
        use pyo3::types::PyDictMethods;

        let py = access.checked_python()?;
        // Blender 5.2 made `check_existing` keyword-only on `BlendDataImages.load()`.
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "check_existing"), true)?;
        Ok(py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "images"))?
            .call_method(
                intern!(py, "load"),
                (crate::bpy::filepath_arg(filepath.as_ref())?,),
                Some(&kwargs),
            )?
            .extract()?)
    }

    fn try_from_name(access: SessionAccess<'_, '_>, name: &str) -> Result<Option<Image>> {
        let py = access.checked_python()?;
        let images = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "images"))?;
        crate::utils::python_helpers::get_opt(&images, py, name)
    }

    fn read_pixels(&self, access: SessionAccess<'_, '_>) -> Result<Vec<f32>> {
        let py = access.checked_python()?;
        let pixels = self.bind(py).getattr(intern!(py, "pixels"))?;
        let n = pixels.len()?;
        crate::utils::python_helpers::foreach_get_f32(&pixels, py, None, n)
    }

    fn write_pixels(&self, access: SessionAccess<'_, '_>, pixels: &[f32]) -> Result<()> {
        let py = access.checked_python()?;
        let pixel_array = self.bind(py).getattr(intern!(py, "pixels"))?;
        let expected = pixel_array.len()?;
        if pixels.len() != expected {
            return Err(BlError::ValueError(format!(
                "expected {expected} pixel value(s) (width*height*channels), got {}",
                pixels.len()
            )));
        }
        let values = crate::utils::python_helpers::native_f32_array(py, pixels)?;
        pixel_array.call_method1(intern!(py, "foreach_set"), (values,))?;
        Ok(())
    }

    fn save_as(&self, access: SessionAccess<'_, '_>, filepath: impl AsRef<Path>) -> Result<()> {
        use pyo3::types::PyDictMethods;

        let py = access.checked_python()?;
        // Blender 5.2 made `filepath` keyword-only on `Image.save()`. `save_copy=True` writes a
        // copy to `filepath` WITHOUT re-pointing this image's own source at the saved file — the
        // default (`save_copy=False`) turns a generated image into a file-backed one and drops its
        // in-memory buffer, so a subsequent operation (e.g. `resize`) fails with
        // "failed to load image buffer".
        let kwargs = PyDict::new(py);
        kwargs.set_item(
            intern!(py, "filepath"),
            crate::bpy::filepath_arg(filepath.as_ref())?,
        )?;
        kwargs.set_item(intern!(py, "save_copy"), true)?;
        self.bind(py)
            .call_method(intern!(py, "save"), (), Some(&kwargs))?;
        Ok(())
    }

    fn resize(&self, access: SessionAccess<'_, '_>, width: u32, height: u32) -> Result<()> {
        let py = access.checked_python()?;
        self.bind(py)
            .call_method1(intern!(py, "scale"), (i64::from(width), i64::from(height)))?;
        Ok(())
    }
}
