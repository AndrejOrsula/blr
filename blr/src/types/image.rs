//! Ergonomics for the generated [`Image`] newtype — create/load images, read/write pixels, save.
//!
//! Images live in `bpy.data.images` (not on any object), so the constructors are associated
//! functions ([`Image::new`]/[`Image::load`]), following the [`crate::MaterialExt`] pattern. They
//! use raw pyo3 on the `bpy.data.images` attribute (like `material.rs`), passing only the required
//! arguments so Blender fills its own defaults.
//!
//! Pixels are read/written in bulk through `image.pixels.foreach_get`/`foreach_set`. `image.pixels`
//! is a flat float array (RGBA, row-major, bottom-to-top), so those methods take a *single*
//! sequence argument (unlike the mesh `data.foreach_set("co", …)`). `size`, `filepath`, `pack`,
//! `file_format`, `colorspace_settings`, … are the generated
//! [`ImageMethods`](blr_sys::bpy::types::ImageMethods) (in the prelude).
//!
//! # Example
//!
//! ```no_run
//! use blr::prelude::*;
//!
//! pyo3::Python::initialize();
//! pyo3::Python::attach(|py| -> BlResult<()> {
//!     let _blend = BlendProject::empty(py)?;
//!     let image = Image::new(py, "Tex", 4, 4)?;
//!     image.write_pixels(py, &vec![0.5_f32; 4 * 4 * 4])?; // flat RGBA
//!     let _pixels = image.read_pixels(py)?;
//!     Ok(())
//! })
//! .unwrap();
//! ```
use crate::{error::BlError, result::Result};
use pyo3::{intern, prelude::*};
use std::path::Path;

// Re-exported (publicly) so callers can name the type via `blr::types::Image`; the `pub use` also
// brings `Image` into scope for use within this module.
pub use blr_sys::bpy::types::Image;

/// Ergonomic extension methods for the generated [`Image`] newtype.
pub trait ImageExt: Sized {
    /// Creates a blank RGBA image named `name` in `bpy.data.images` (Blender's `alpha`/8-bit/
    /// non-data/non-tiled defaults). Returns it.
    fn new(py: Python, name: &str, width: u32, height: u32) -> Result<Self>;

    /// Loads an image from disk (`bpy.data.images.load`, `check_existing = true`).
    fn load(py: Python, filepath: impl AsRef<Path>) -> Result<Self>;

    /// Returns the image named `name`, or `None` if there is none such (`bpy.data.images.get`).
    fn try_from_name(py: Python, name: &str) -> Result<Option<Self>>;

    /// Reads the flat pixel buffer (`image.pixels.foreach_get`) — RGBA float, row-major,
    /// bottom-to-top, length `width * height * channels`.
    fn read_pixels(&self, py: Python) -> Result<Vec<f32>>;

    /// Writes the flat pixel buffer (`image.pixels.foreach_set`). `pixels.len()` must equal the
    /// image's pixel count (`width * height * channels`); a mismatch returns [`BlError::ValueError`].
    fn write_pixels(&self, py: Python, pixels: &[f32]) -> Result<()>;

    /// Saves the image to disk at `filepath` (wraps `save`; Blender's quality/no-copy defaults).
    fn save_as(&self, py: Python, filepath: impl AsRef<Path>) -> Result<()>;

    /// Resizes the image (wraps `scale`; Blender's frame/tile defaults).
    fn resize(&self, py: Python, width: u32, height: u32) -> Result<()>;
}

impl ImageExt for Image {
    fn new(py: Python, name: &str, width: u32, height: u32) -> Result<Image> {
        Ok(py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "images"))?
            .call_method1(intern!(py, "new"), (name, width as i64, height as i64))?
            .extract()?)
    }

    fn load(py: Python, filepath: impl AsRef<Path>) -> Result<Image> {
        Ok(py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "images"))?
            .call_method1(intern!(py, "load"), (filepath.as_ref(), true))?
            .extract()?)
    }

    fn try_from_name(py: Python, name: &str) -> Result<Option<Image>> {
        let existing = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "images"))?
            .call_method1(intern!(py, "get"), (name,))?;
        if existing.is_none() {
            Ok(None)
        } else {
            Ok(Some(existing.extract::<Image>()?))
        }
    }

    fn read_pixels(&self, py: Python) -> Result<Vec<f32>> {
        let pixels = self.bind(py).getattr(intern!(py, "pixels"))?;
        let n = pixels.len()?;
        let buf = py
            .import(intern!(py, "array"))?
            .call_method1(intern!(py, "array"), ("f", vec![0.0f32; n]))?;
        pixels.call_method1(intern!(py, "foreach_get"), (&buf,))?;
        Ok(buf.extract::<Vec<f32>>()?)
    }

    fn write_pixels(&self, py: Python, pixels: &[f32]) -> Result<()> {
        let pixel_array = self.bind(py).getattr(intern!(py, "pixels"))?;
        let expected = pixel_array.len()?;
        if pixels.len() != expected {
            return Err(BlError::ValueError(format!(
                "expected {expected} pixel value(s) (width*height*channels), got {}",
                pixels.len()
            )));
        }
        pixel_array.call_method1(intern!(py, "foreach_set"), (pixels.to_vec(),))?;
        Ok(())
    }

    fn save_as(&self, py: Python, filepath: impl AsRef<Path>) -> Result<()> {
        self.bind(py)
            .call_method1(intern!(py, "save"), (filepath.as_ref(),))?;
        Ok(())
    }

    fn resize(&self, py: Python, width: u32, height: u32) -> Result<()> {
        self.bind(py)
            .call_method1(intern!(py, "scale"), (width as i64, height as i64))?;
        Ok(())
    }
}
