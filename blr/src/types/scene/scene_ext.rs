//! Ergonomics for the generated [`Scene`] newtype — the build-scene → render-to-file workflow.
//!
//! These helpers drive `scene.render` (a [`RenderSettings`](blr_sys::bpy::types::RenderSettings))
//! and the `bpy.ops.render.render` operator so callers can configure output and produce image
//! files in a few typed calls, e.g. for capturing renders as observations.
use crate::{bpy, error::BlError, result::Result};
use blr_sys::bpy::types::{
    ImageFormatSettingsMethods, Object, RenderSettingsMethods, Scene, SceneMethods, World,
    WorldMethods,
};
use pyo3::{intern, prelude::*, types::PyDict};
use std::path::Path;

// Re-exported so callers can name the (statically complete) image-format enum without reaching
// into `blr_sys`: `use blr::types::ImageFormatSettings_file_format;`.
pub use blr_sys::bpy::types::ImageFormatSettings_file_format;

/// Ergonomic extension methods for the generated [`Scene`] newtype.
///
/// Bring this trait into scope to drive the render pipeline, e.g. `use blr::types::SceneExt;`
/// then `scene.render_to_file(py, Path::new("/tmp/frame.png"))`.
pub trait SceneExt: Sized {
    /// Sets the output path and renders the current frame to it (`render(write_still=True)`).
    fn render_to_file(&self, py: Python, filepath: &Path) -> Result<()>;
    /// Renders the current frame to the already-configured output path (`render(write_still=True)`).
    fn render_still(&self, py: Python) -> Result<()>;
    /// Renders the full frame range to the configured output path (`render(animation=True)`).
    fn render_animation(&self, py: Python) -> Result<()>;
    /// Sets the render output filepath (`scene.render.filepath`).
    fn set_render_filepath(&self, py: Python, filepath: &Path) -> Result<()>;
    /// Sets the output resolution and forces 100% render scale
    /// (`resolution_x`, `resolution_y`, `resolution_percentage`).
    fn set_render_resolution(&self, py: Python, x: u32, y: u32) -> Result<()>;
    /// Sets the render engine by identifier (e.g. `"BLENDER_EEVEE"`, `"CYCLES"`).
    ///
    /// Takes a string rather than the generated `RenderSettings_engine` enum because the engine
    /// property is populated dynamically at runtime — external engines register themselves — so
    /// the statically generated enum only carries the members known at schema-dump time.
    fn set_render_engine(&self, py: Python, engine: &str) -> Result<()>;
    /// Sets the output image file format (`scene.render.image_settings.file_format`).
    fn set_render_format(&self, py: Python, format: ImageFormatSettings_file_format) -> Result<()>;
    /// Toggles a transparent film background (`scene.render.film_transparent`); useful for
    /// capturing renders with an alpha channel (e.g. as segmentation masks).
    fn set_render_film_transparent(&self, py: Python, value: bool) -> Result<()>;
    /// Sets the current frame and updates the dependency graph (`scene.frame_set`), so animated
    /// values are evaluated for that frame. Prefer this over writing `frame_current` directly,
    /// which does not re-evaluate the scene.
    fn set_frame(&self, py: Python, frame: i32) -> Result<()>;
    /// Sets the scene's playback/render frame range (`frame_start`, `frame_end`).
    fn set_frame_range(&self, py: Python, start: i32, end: i32) -> Result<()>;
    /// Returns the scene's [`World`], creating a new node-based one and assigning it if the scene
    /// has none (factory-empty scenes have no world). Useful before configuring the environment.
    fn ensure_world(&self, py: Python) -> Result<World>;
    /// Sets the scene's active camera (`scene.camera`) — the camera rendered by `render_to_file`.
    fn set_camera(&self, py: Python, camera: &Object) -> Result<()>;
}

impl SceneExt for Scene {
    fn render_to_file(&self, py: Python, filepath: &Path) -> Result<()> {
        self.set_render_filepath(py, filepath)?;
        self.render_still(py)
    }

    fn render_still(&self, py: Python) -> Result<()> {
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "write_still"), true)?;
        bpy::ops_call(py, "render", "render", &kwargs)?;
        Ok(())
    }

    fn render_animation(&self, py: Python) -> Result<()> {
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "animation"), true)?;
        bpy::ops_call(py, "render", "render", &kwargs)?;
        Ok(())
    }

    fn set_render_filepath(&self, py: Python, filepath: &Path) -> Result<()> {
        let path = filepath.to_str().ok_or_else(|| {
            BlError::ValueError(format!(
                "Render filepath is not valid UTF-8: {}",
                filepath.display()
            ))
        })?;
        self.render(py)?.set_filepath(py, path)?;
        Ok(())
    }

    fn set_render_resolution(&self, py: Python, x: u32, y: u32) -> Result<()> {
        let render = self.render(py)?;
        render.set_resolution_x(py, i64::from(x))?;
        render.set_resolution_y(py, i64::from(y))?;
        render.set_resolution_percentage(py, 100)?;
        Ok(())
    }

    fn set_render_engine(&self, py: Python, engine: &str) -> Result<()> {
        self.render(py)?
            .bind(py)
            .setattr(intern!(py, "engine"), engine)?;
        Ok(())
    }

    fn set_render_format(&self, py: Python, format: ImageFormatSettings_file_format) -> Result<()> {
        self.render(py)?
            .image_settings(py)?
            .set_file_format(py, &format)?;
        Ok(())
    }

    fn set_render_film_transparent(&self, py: Python, value: bool) -> Result<()> {
        self.render(py)?.set_film_transparent(py, value)?;
        Ok(())
    }

    fn set_frame(&self, py: Python, frame: i32) -> Result<()> {
        self.frame_set(py, i64::from(frame), 0.0)?;
        Ok(())
    }

    fn set_frame_range(&self, py: Python, start: i32, end: i32) -> Result<()> {
        self.set_frame_start(py, i64::from(start))?;
        self.set_frame_end(py, i64::from(end))?;
        Ok(())
    }

    fn ensure_world(&self, py: Python) -> Result<World> {
        let existing = self.bind(py).getattr(intern!(py, "world"))?;
        if !existing.is_none() {
            return Ok(existing.extract()?);
        }
        let world: World = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "worlds"))?
            .call_method1(intern!(py, "new"), ("World",))?
            .extract()?;
        world.set_use_nodes(py, true)?;
        self.set_world(py, &world)?;
        Ok(world)
    }

    fn set_camera(&self, py: Python, camera: &Object) -> Result<()> {
        self.bind(py)
            .setattr(intern!(py, "camera"), camera.bind(py))?;
        Ok(())
    }
}
