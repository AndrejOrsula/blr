//! Ergonomics for the generated [`Scene`] newtype — the build-scene → render-to-file workflow.
//!
//! These helpers drive `scene.render` (a [`RenderSettings`](blr_sys::bpy::types::RenderSettings))
//! and the `bpy.ops.render.render` operator so callers can configure output and produce image
//! files in a few typed calls, e.g. for capturing renders as observations.
use crate::types::nodes::{CompositorNodeTree, NodeTreeNewExt};
use crate::types::TempOverride;
use crate::utils::pyx::finish_with_cleanup;
use crate::{bpy, error::BlError, result::Result, runtime::SessionAccess};
use blr_sys::bpy::types::{
    ImageFormatSettingsMethods, NodeTree, RenderSettingsMethods, RigidBodyWorld, Scene,
    SceneMethods, World, WorldMethods,
};
use blr_sys::{PyObjectBase, PyTypeMarker};
use pyo3::{intern, prelude::*, types::PyDict};
use std::path::Path;

// Re-exported so callers can name the (statically complete) image-format enum without reaching
// into `blr_sys`: `use blr::types::ImageFormatSettings_file_format;`.
pub use blr_sys::bpy::types::ImageFormatSettings_file_format;

/// Ergonomic extension methods for the generated [`Scene`] newtype.
///
/// Bring this trait into scope to drive the render pipeline, e.g. `use blr::types::SceneExt;`
/// then `scene.render_to_file(access, Path::new("/tmp/frame.png"))`.
pub trait SceneExt: Sized {
    /// Sets the output path and renders the current frame to it (`render(write_still=True)`).
    fn render_to_file(&self, access: SessionAccess<'_, '_>, filepath: &Path) -> Result<()>;
    /// Renders the current frame to the already-configured output path (`render(write_still=True)`).
    fn render_still(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Renders the full frame range to the configured output path (`render(animation=True)`).
    fn render_animation(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Sets the render output filepath (`scene.render.filepath`).
    fn set_render_filepath(&self, access: SessionAccess<'_, '_>, filepath: &Path) -> Result<()>;
    /// Sets the output resolution and forces 100% render scale
    /// (`resolution_x`, `resolution_y`, `resolution_percentage`).
    fn set_render_resolution(&self, access: SessionAccess<'_, '_>, x: u32, y: u32) -> Result<()>;
    /// Sets the render engine by identifier (e.g. `"BLENDER_EEVEE"`, `"CYCLES"`).
    ///
    /// Takes a string rather than the generated `RenderSettings_engine` enum because the engine
    /// property is populated dynamically at runtime — external engines register themselves — so
    /// the statically generated enum only carries the members known at schema-dump time.
    fn set_render_engine(&self, access: SessionAccess<'_, '_>, engine: &str) -> Result<()>;
    /// Sets the output image file format (`scene.render.image_settings.file_format`).
    fn set_render_format(
        &self,
        access: SessionAccess<'_, '_>,
        format: ImageFormatSettings_file_format,
    ) -> Result<()>;
    /// Toggles a transparent film background (`scene.render.film_transparent`); useful for
    /// capturing renders with an alpha channel (e.g. as segmentation masks).
    fn set_render_film_transparent(&self, access: SessionAccess<'_, '_>, value: bool)
        -> Result<()>;
    /// Sets the current frame and updates the dependency graph (`scene.frame_set`), so animated
    /// values are evaluated for that frame. Prefer this over writing `frame_current` directly,
    /// which does not re-evaluate the scene.
    fn set_frame(&self, access: SessionAccess<'_, '_>, frame: i32) -> Result<()>;
    /// Sets the scene's playback/render frame range (`frame_start`, `frame_end`).
    fn set_frame_range(&self, access: SessionAccess<'_, '_>, start: i32, end: i32) -> Result<()>;
    /// Returns the scene's [`World`], creating a new node-based one and assigning it if the scene
    /// has none (factory-empty scenes have no world). Useful before configuring the environment.
    ///
    /// To assign the scene's active (rendered) camera, use the generated
    /// [`SceneMethods::set_camera`] (in the prelude).
    fn ensure_world(&self, access: SessionAccess<'_, '_>) -> Result<World>;
    /// Assigns `tree` as this scene's compositor node group (`scene.compositing_node_group`).
    /// In Blender 5.x the compositor is a node group; assigning one enables compositing without
    /// touching the deprecated `scene.use_nodes`.
    fn set_compositor(
        &self,
        access: SessionAccess<'_, '_>,
        tree: &CompositorNodeTree,
    ) -> Result<()>;
    /// Returns this scene's compositor node group typed as a [`CompositorNodeTree`], or `None`
    /// if the scene has no compositor group assigned.
    fn compositor(&self, access: SessionAccess<'_, '_>) -> Result<Option<CompositorNodeTree>>;
    /// Returns the scene's compositor node group (typed), creating and assigning a new
    /// `CompositorNodeTree` named `name` if the scene has none.
    fn ensure_compositor(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
    ) -> Result<CompositorNodeTree>;
    /// Ensures the scene has a rigid-body world (creating one via `rigidbody.world_add` if
    /// absent) and returns it.
    fn ensure_rigidbody_world(&self, access: SessionAccess<'_, '_>) -> Result<RigidBodyWorld>;
}

impl SceneExt for Scene {
    fn render_to_file(&self, access: SessionAccess<'_, '_>, filepath: &Path) -> Result<()> {
        self.set_render_filepath(access, filepath)?;
        self.render_still(access)
    }

    fn render_still(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.raw_python();
        let overrides = PyDict::new(py);
        overrides.set_item(intern!(py, "scene"), self.bind(py))?;
        let mut guard = TempOverride::new(access, &overrides)?;
        let primary = (|| {
            let kwargs = PyDict::new(py);
            kwargs.set_item(intern!(py, "write_still"), true)?;
            bpy::ops_call(py, "render", "render", &kwargs).map(|_| ())
        })();
        finish_with_cleanup(primary, guard.close(access))
    }

    fn render_animation(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.raw_python();
        let overrides = PyDict::new(py);
        overrides.set_item(intern!(py, "scene"), self.bind(py))?;
        let mut guard = TempOverride::new(access, &overrides)?;
        let primary = (|| {
            let kwargs = PyDict::new(py);
            kwargs.set_item(intern!(py, "animation"), true)?;
            bpy::ops_call(py, "render", "render", &kwargs).map(|_| ())
        })();
        finish_with_cleanup(primary, guard.close(access))
    }

    fn set_render_filepath(&self, access: SessionAccess<'_, '_>, filepath: &Path) -> Result<()> {
        let py = access.raw_python();
        let path = filepath.to_str().ok_or_else(|| {
            BlError::ValueError(format!(
                "Render filepath is not valid UTF-8: {}",
                filepath.display()
            ))
        })?;
        self.render(py)?.set_filepath(py, path)?;
        Ok(())
    }

    fn set_render_resolution(&self, access: SessionAccess<'_, '_>, x: u32, y: u32) -> Result<()> {
        let py = access.raw_python();
        let render = self.render(py)?;
        render.set_resolution_x(py, i64::from(x))?;
        render.set_resolution_y(py, i64::from(y))?;
        render.set_resolution_percentage(py, 100)?;
        Ok(())
    }

    fn set_render_engine(&self, access: SessionAccess<'_, '_>, engine: &str) -> Result<()> {
        let py = access.raw_python();
        self.render(py)?
            .bind(py)
            .setattr(intern!(py, "engine"), engine)?;
        Ok(())
    }

    fn set_render_format(
        &self,
        access: SessionAccess<'_, '_>,
        format: ImageFormatSettings_file_format,
    ) -> Result<()> {
        let py = access.raw_python();
        self.render(py)?
            .image_settings(py)?
            .set_file_format(py, &format)?;
        Ok(())
    }

    fn set_render_film_transparent(
        &self,
        access: SessionAccess<'_, '_>,
        value: bool,
    ) -> Result<()> {
        let py = access.raw_python();
        self.render(py)?.set_film_transparent(py, value)?;
        Ok(())
    }

    fn set_frame(&self, access: SessionAccess<'_, '_>, frame: i32) -> Result<()> {
        let py = access.raw_python();
        // Bypass the generated `frame_set`: Blender 5.2 made `subframe` keyword-only, so the
        // generated 2-positional-arg call raises `TypeError`. Omitting it entirely lets Python
        // default it to `0.0` (the value this used to pass explicitly), so behavior is unchanged.
        self.bind(py)
            .call_method1(intern!(py, "frame_set"), (i64::from(frame),))?;
        Ok(())
    }

    fn set_frame_range(&self, access: SessionAccess<'_, '_>, start: i32, end: i32) -> Result<()> {
        let py = access.raw_python();
        self.set_frame_start(py, i64::from(start))?;
        self.set_frame_end(py, i64::from(end))?;
        Ok(())
    }

    fn ensure_world(&self, access: SessionAccess<'_, '_>) -> Result<World> {
        let py = access.raw_python();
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
        self.set_world(py, Some(world.clone_ref(py)))?;
        Ok(world)
    }

    fn set_compositor(
        &self,
        access: SessionAccess<'_, '_>,
        tree: &CompositorNodeTree,
    ) -> Result<()> {
        let py = access.raw_python();
        let tree: &NodeTree = tree.as_ref();
        Ok(self.set_compositing_node_group(py, Some(tree.clone_ref(py)))?)
    }

    fn compositor(&self, access: SessionAccess<'_, '_>) -> Result<Option<CompositorNodeTree>> {
        let py = access.raw_python();
        let group = self
            .bind(py)
            .getattr(intern!(py, "compositing_node_group"))?;
        if group.is_none() {
            Ok(None)
        } else {
            Ok(Some(group.extract()?))
        }
    }

    fn ensure_compositor(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
    ) -> Result<CompositorNodeTree> {
        if let Some(existing) = self.compositor(access)? {
            return Ok(existing);
        }
        let tree = CompositorNodeTree::new(access, name)?;
        self.set_compositor(access, &tree)?;
        Ok(tree)
    }

    fn ensure_rigidbody_world(&self, access: SessionAccess<'_, '_>) -> Result<RigidBodyWorld> {
        let py = access.raw_python();
        let scene = self.bind(py);
        if scene.getattr(intern!(py, "rigidbody_world"))?.is_none() {
            let overrides = PyDict::new(py);
            overrides.set_item(intern!(py, "scene"), self.bind(py))?;
            let mut guard = TempOverride::new(access, &overrides)?;
            let primary = bpy::ops_call(py, "rigidbody", "world_add", &PyDict::new(py)).map(|_| ());
            finish_with_cleanup(primary, guard.close(access))?;
        }
        Ok(scene.getattr(intern!(py, "rigidbody_world"))?.extract()?)
    }
}
