//! Ergonomics for the generated [`Scene`] newtype — the build-scene → render-to-file workflow.
//!
//! These helpers drive `scene.render` (a [`RenderSettings`](blr_sys::bpy::types::RenderSettings))
//! and the `bpy.ops.render.render` operator so callers can configure output and produce image
//! files in a few typed calls, e.g. for capturing renders as observations.
use crate::observation::{RenderObservation, RenderObservationOptions};
use crate::types::TempOverride;
use crate::types::nodes::{CompositorNodeTree, bl_idname};
use crate::utils::pyx::{finish_with_cleanup, rna_pointer};
use crate::utils::transaction;
use crate::{bpy, error::BlError, result::Result, runtime::SessionAccess};
use blr_sys::bpy::types::{
    ImageFormatSettingsMethods, NodeTree, RenderSettingsMethods, RigidBodyWorld, Scene,
    SceneMethods, World, WorldMethods,
};
use blr_sys::{PyObjectBase, PyTypeMarker};
use pyo3::{intern, prelude::*, types::PyDict};
use std::path::Path;

fn collection_pointers(collection: &Bound<'_, PyAny>) -> Result<Vec<usize>> {
    collection
        .try_iter()?
        .map(|value| rna_pointer(&value?))
        .collect()
}

fn validate_removed_datablock(
    kind: &'static str,
    pointer: usize,
    before: &[usize],
    after: &[usize],
) -> Result<()> {
    let mut expected = before.to_vec();
    let Some(position) = expected.iter().position(|candidate| *candidate == pointer) else {
        return Err(BlError::ValueError(format!(
            "{kind} rollback target {pointer} was absent before removal"
        )));
    };
    expected.remove(position);
    if after == expected {
        Ok(())
    } else {
        Err(BlError::ValueError(format!(
            "{kind} rollback changed collection identity/order: expected {expected:?}, got {after:?}"
        )))
    }
}

/// Removes one exact datablock handle from a Blender collection and proves the collection delta.
///
/// The handle comes from the collection's own creation result.  In particular, this helper never
/// resolves a name during rollback: Blender may have uniquified the requested name, and a later
/// lookup by that name could select an unrelated datablock. A no-op or collateral removal is a
/// cleanup failure so the transaction retains the residual state in its error.
fn remove_datablock(
    py: Python<'_>,
    collection: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> Result<()> {
    let pointer = rna_pointer(value)?;
    let before = collection_pointers(collection)?;
    if !before.contains(&pointer) {
        return Err(BlError::ValueError(format!(
            "datablock rollback target {pointer} was absent before removal"
        )));
    }
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "do_unlink"), true)?;
    collection.call_method(intern!(py, "remove"), (value,), Some(&kwargs))?;
    let after = collection_pointers(collection)?;
    validate_removed_datablock("datablock", pointer, &before, &after)
}

/// Removes the rigid-body world only when the scene still owns the exact RNA value that was
/// created by the operation.  `world_remove` is an operator, so the scene override established by
/// the caller remains active while this inverse runs.
fn remove_rigidbody_world(py: Python<'_>, scene: &Scene, expected_pointer: usize) -> Result<()> {
    let current = scene.bind(py).getattr(intern!(py, "rigidbody_world"))?;
    if current.is_none() {
        return Ok(());
    }
    let current_pointer = rna_pointer(current.as_any())?;
    if current_pointer != expected_pointer {
        return Err(BlError::ValueError(
            "refusing to remove a different rigid-body world during rollback".to_owned(),
        ));
    }
    let operator = bpy::ops_call(py, "rigidbody", "world_remove", &PyDict::new(py)).map(|_| ());
    crate::types::objects::mesh_geometry::invalidate_all_evaluated_mesh_slots();
    let after = rigidbody_world_pointer(scene, py);
    match (operator, after) {
        (Err(source), Err(probe)) => Err(BlError::PartialMutation {
            operation: "remove rigid-body world",
            completed_steps: 0,
            source: Box::new(with_secondary(source, probe)),
        }),
        (Err(source), Ok(_)) => Err(BlError::PartialMutation {
            operation: "remove rigid-body world",
            completed_steps: 0,
            source: Box::new(source),
        }),
        (Ok(()), Err(probe)) => Err(BlError::PartialMutation {
            operation: "remove rigid-body world",
            completed_steps: 0,
            source: Box::new(probe),
        }),
        (Ok(()), Ok(None)) => Ok(()),
        (Ok(()), Ok(Some(pointer))) => Err(BlError::PartialMutation {
            operation: "remove rigid-body world",
            completed_steps: 0,
            source: Box::new(BlError::ValueError(format!(
                "world_remove did not remove the expected world {expected_pointer}; found {pointer}"
            ))),
        }),
    }
}

fn classify_rigidbody_world_add<Cleanup>(
    operator_result: Result<()>,
    after: Result<Option<usize>>,
    cleanup: Cleanup,
) -> Result<usize>
where
    Cleanup: FnOnce(usize) -> Result<()>,
{
    match (operator_result, after) {
        (Err(source), Err(probe)) => Err(partial(
            "ensure rigid-body world",
            0,
            with_secondary(source, probe),
        )),
        (Err(source), Ok(None)) => Err(partial("ensure rigid-body world", 0, source)),
        (Err(source), Ok(Some(pointer))) => {
            let source = partial("ensure rigid-body world", 0, source);
            match cleanup(pointer) {
                Ok(()) => Err(source),
                Err(cleanup) => Err(with_secondary(source, cleanup)),
            }
        }
        (Ok(()), Err(probe)) => Err(partial("ensure rigid-body world", 0, probe)),
        (Ok(()), Ok(Some(pointer))) => Ok(pointer),
        (Ok(()), Ok(None)) => Err(partial(
            "ensure rigid-body world",
            0,
            BlError::ValueError("rigidbody.world_add did not create a world".to_owned()),
        )),
    }
}

fn rigidbody_world_pointer(scene: &Scene, py: Python<'_>) -> Result<Option<usize>> {
    let value = scene.bind(py).getattr(intern!(py, "rigidbody_world"))?;
    if value.is_none() {
        Ok(None)
    } else {
        Ok(Some(rna_pointer(value.as_any())?))
    }
}

fn partial(operation: &'static str, completed_steps: usize, source: BlError) -> BlError {
    BlError::PartialMutation {
        operation,
        completed_steps,
        source: Box::new(source),
    }
}

fn with_secondary(primary: BlError, secondary: BlError) -> BlError {
    BlError::PrimaryAndCleanup {
        primary: Box::new(primary),
        cleanup: Box::new(secondary),
    }
}

/// Completes an operation which mutated Blender while a temporary context override was active.
///
/// A failed `TempOverride::close` after a successful mutation is itself a partial outcome: the
/// mutation cannot be undone after the transaction has committed, and returning the cleanup error
/// as an ordinary failure would falsely imply that Blender is unchanged.
fn finish_mutation_with_cleanup<T>(
    operation: &'static str,
    completed_steps: usize,
    primary: Result<T>,
    cleanup: Result<()>,
) -> Result<T> {
    match primary {
        Ok(value) => match cleanup {
            Ok(()) => Ok(value),
            Err(cleanup) => Err(partial(operation, completed_steps, cleanup)),
        },
        Err(primary) => finish_with_cleanup(Err(primary), cleanup),
    }
}

/// One scene property write with the exact value restoration required if a later write fails.
///
/// Property assignment can report an error after changing the RNA value. The write therefore
/// registers its inverse before dispatch, and its apply/rollback closures both read the exact
/// property back so a silent setter cannot be reported as success.
struct ScenePropertyWrite<'a> {
    apply: Box<dyn FnOnce() -> Result<()> + 'a>,
    rollback: Box<dyn FnOnce() -> Result<()> + 'a>,
}

impl<'a> ScenePropertyWrite<'a> {
    fn new(
        apply: impl FnOnce() -> Result<()> + 'a,
        rollback: impl FnOnce() -> Result<()> + 'a,
    ) -> Self {
        Self {
            apply: Box::new(apply),
            rollback: Box::new(rollback),
        }
    }
}

fn execute_scene_property_writes<'a>(
    operation: &'static str,
    writes: impl IntoIterator<Item = ScenePropertyWrite<'a>>,
) -> Result<()> {
    execute_scene_property_writes_with_final_readback(operation, writes, || Ok(()), || Ok(()))
}

fn execute_scene_property_writes_with_final_readback<'a>(
    operation: &'static str,
    writes: impl IntoIterator<Item = ScenePropertyWrite<'a>>,
    final_readback: impl FnOnce() -> Result<()> + 'a,
    rollback_final_readback: impl FnOnce() -> Result<()> + 'a,
) -> Result<()> {
    transaction::run(operation, |runner| {
        // This action is registered first so it runs last, after every property inverse. It proves
        // that coupled setters restored the complete pre-operation state rather than only each
        // field in isolation.
        runner.register_rollback(rollback_final_readback);
        for write in writes {
            runner.register_rollback(write.rollback);
            runner.non_restorable_step(write.apply)?;
        }
        runner.non_restorable_step(final_readback)?;
        Ok(())
    })
}

fn validate_i64_property(
    operation: &'static str,
    property: &'static str,
    expected: i64,
    actual: i64,
) -> Result<()> {
    if actual == expected {
        Ok(())
    } else {
        Err(BlError::ValueError(format!(
            "{operation} {property} readback mismatch: expected {expected}, got {actual}"
        )))
    }
}

fn validate_optional_pointer(
    operation: &'static str,
    property: &'static str,
    expected: Option<usize>,
    actual: Option<usize>,
) -> Result<()> {
    if actual == expected {
        Ok(())
    } else {
        Err(BlError::ValueError(format!(
            "{operation} {property} readback mismatch: expected {expected:?}, got {actual:?}"
        )))
    }
}

fn validate_filepath(expected: &str, actual: &str) -> Result<()> {
    if actual == expected {
        Ok(())
    } else {
        Err(BlError::ValueError(format!(
            "render filepath readback mismatch: requested {} byte(s), Blender stored {} byte(s)",
            expected.len(),
            actual.len(),
        )))
    }
}

fn validate_frame_range(
    operation: &'static str,
    expected_start: i64,
    expected_end: i64,
    actual_start: i64,
    actual_end: i64,
) -> Result<()> {
    if actual_start == expected_start && actual_end == expected_end {
        Ok(())
    } else {
        Err(BlError::ValueError(format!(
            "{operation} frame range readback mismatch: requested ({expected_start}, {expected_end}), got ({actual_start}, {actual_end})"
        )))
    }
}

fn validate_pointer_postcondition(
    operation: &'static str,
    expected: usize,
    actual: Option<usize>,
) -> Result<()> {
    if actual == Some(expected) {
        Ok(())
    } else {
        Err(BlError::ValueError(format!(
            "{operation} did not retain the created RNA identity: expected pointer {expected}, got {actual:?}"
        )))
    }
}

fn validate_scene_clear(operation: &'static str, actual: Option<usize>) -> Result<()> {
    if actual.is_none() {
        Ok(())
    } else {
        Err(BlError::ValueError(format!(
            "{operation} did not clear the scene assignment: found {actual:?}"
        )))
    }
}

fn scene_world_pointer(scene: &Scene, py: Python<'_>) -> Result<Option<usize>> {
    let value = scene.bind(py).getattr(intern!(py, "world"))?;
    if value.is_none() {
        Ok(None)
    } else {
        Ok(Some(rna_pointer(value.as_any())?))
    }
}

fn clear_scene_world(py: Python<'_>, scene: &Scene) -> Result<()> {
    scene.set_world(py, None)?;
    validate_scene_clear("scene world rollback", scene_world_pointer(scene, py)?)
}

fn scene_compositor_pointer(scene: &Scene, py: Python<'_>) -> Result<Option<usize>> {
    let value = scene
        .bind(py)
        .getattr(intern!(py, "compositing_node_group"))?;
    if value.is_none() {
        Ok(None)
    } else {
        Ok(Some(rna_pointer(value.as_any())?))
    }
}

fn clear_scene_compositor(py: Python<'_>, scene: &Scene) -> Result<()> {
    scene.set_compositing_node_group(py, None)?;
    validate_scene_clear(
        "scene compositor rollback",
        scene_compositor_pointer(scene, py)?,
    )
}

fn validate_world_use_nodes(use_nodes: bool) -> Result<()> {
    if use_nodes {
        Ok(())
    } else {
        Err(BlError::ValueError(
            "scene world was created without use_nodes enabled".to_owned(),
        ))
    }
}

// Re-exported so callers can name the (statically complete) image-format enum without reaching
// into `blr_sys`: `use blr::types::ImageFormatSettings_file_format;`.
pub use blr_sys::bpy::types::ImageFormatSettings_file_format;

/// Ergonomic extension methods for the generated [`Scene`] newtype.
///
/// Bring this trait into scope to drive the render pipeline, e.g. `use blr::types::SceneExt;`
/// then `scene.render_to_file(access, Path::new("/tmp/frame.png"))`.
pub trait SceneExt: Sized {
    /// Renders selected passes once and copies them into owned Rust buffers.
    fn render_observation(
        &self,
        access: SessionAccess<'_, '_>,
        options: &RenderObservationOptions,
    ) -> Result<RenderObservation>;
    /// Sets the output path and renders the current frame to it (`render(write_still=True)`).
    fn render_to_file(&self, access: SessionAccess<'_, '_>, filepath: &Path) -> Result<()>;
    /// Renders the current frame to the already-configured output path (`render(write_still=True)`).
    fn render_still(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Renders the full frame range to the configured output path (`render(animation=True)`).
    fn render_animation(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Sets the render output filepath (`scene.render.filepath`) and verifies the exact readback.
    /// A setter error or readback mismatch is reported as [`BlError::PartialMutation`] because
    /// Blender may have changed the property before reporting the failure.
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
    /// Descending ranges are rejected before mutation; coupled setter effects are checked against
    /// the complete requested pair before success is returned.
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
    /// absent) and returns it. Creation identity and typed extraction are validated inside the
    /// rollback boundary; a failed override cleanup after a successful creation is reported as
    /// [`BlError::PartialMutation`].
    fn ensure_rigidbody_world(&self, access: SessionAccess<'_, '_>) -> Result<RigidBodyWorld>;
}

impl SceneExt for Scene {
    fn render_observation(
        &self,
        access: SessionAccess<'_, '_>,
        options: &RenderObservationOptions,
    ) -> Result<RenderObservation> {
        crate::observation::capture_scene(self, access, options)
    }

    fn render_to_file(&self, access: SessionAccess<'_, '_>, filepath: &Path) -> Result<()> {
        // Validate the path before entering the mutation plan. This is a pure caller error and
        // must remain an ordinary value error rather than being mislabeled as a partial render.
        filepath.to_str().ok_or_else(|| {
            BlError::ValueError(format!(
                "Render filepath is not valid UTF-8: {}",
                filepath.display()
            ))
        })?;
        transaction::run("render to file", |runner| {
            // The path assignment is part of this operation's confirmed mutation history. The
            // rendered file is external state and has no safe inverse, so it is deliberately left
            // in place when the later render dispatch fails.
            runner.non_restorable_step(|| self.set_render_filepath(access, filepath))?;
            runner.non_restorable_step(|| self.render_still(access))?;
            Ok(())
        })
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
        finish_mutation_with_cleanup("render still", 1, primary, guard.close(access))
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
        finish_mutation_with_cleanup("render animation", 1, primary, guard.close(access))
    }

    fn set_render_filepath(&self, access: SessionAccess<'_, '_>, filepath: &Path) -> Result<()> {
        let py = access.raw_python();
        let path = filepath.to_str().ok_or_else(|| {
            BlError::ValueError(format!(
                "Render filepath is not valid UTF-8: {}",
                filepath.display()
            ))
        })?;
        let render = self.render(py)?;
        transaction::run("set render filepath", |runner| {
            runner.non_restorable_step(|| {
                render.set_filepath(py, path)?;
                let actual = render.filepath(py)?;
                validate_filepath(path, &actual)
            })
        })
    }

    fn set_render_resolution(&self, access: SessionAccess<'_, '_>, x: u32, y: u32) -> Result<()> {
        let py = access.raw_python();
        let render = self.render(py)?;
        let previous_x = render.resolution_x(py)?;
        let previous_y = render.resolution_y(py)?;
        let previous_percentage = render.resolution_percentage(py)?;
        let apply_render = render.clone_ref(py);
        let rollback_render = render.clone_ref(py);
        let requested_x = i64::from(x);
        let requested_y = i64::from(y);
        execute_scene_property_writes(
            "set render resolution",
            [
                ScenePropertyWrite::new(
                    move || {
                        apply_render.set_resolution_x(py, requested_x)?;
                        validate_i64_property(
                            "set render resolution",
                            "resolution_x",
                            requested_x,
                            apply_render.resolution_x(py)?,
                        )
                    },
                    move || {
                        rollback_render.set_resolution_x(py, previous_x)?;
                        validate_i64_property(
                            "restore render resolution",
                            "resolution_x",
                            previous_x,
                            rollback_render.resolution_x(py)?,
                        )
                    },
                ),
                {
                    let apply_render = render.clone_ref(py);
                    let rollback_render = render.clone_ref(py);
                    ScenePropertyWrite::new(
                        move || {
                            apply_render.set_resolution_y(py, requested_y)?;
                            validate_i64_property(
                                "set render resolution",
                                "resolution_y",
                                requested_y,
                                apply_render.resolution_y(py)?,
                            )
                        },
                        move || {
                            rollback_render.set_resolution_y(py, previous_y)?;
                            validate_i64_property(
                                "restore render resolution",
                                "resolution_y",
                                previous_y,
                                rollback_render.resolution_y(py)?,
                            )
                        },
                    )
                },
                {
                    let apply_render = render.clone_ref(py);
                    let rollback_render = render.clone_ref(py);
                    ScenePropertyWrite::new(
                        move || {
                            apply_render.set_resolution_percentage(py, 100)?;
                            validate_i64_property(
                                "set render resolution",
                                "resolution_percentage",
                                100,
                                apply_render.resolution_percentage(py)?,
                            )
                        },
                        move || {
                            rollback_render.set_resolution_percentage(py, previous_percentage)?;
                            validate_i64_property(
                                "restore render resolution",
                                "resolution_percentage",
                                previous_percentage,
                                rollback_render.resolution_percentage(py)?,
                            )
                        },
                    )
                },
            ],
        )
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
        let result = self
            .bind(py)
            .call_method1(intern!(py, "frame_set"), (i64::from(frame),));
        crate::types::objects::mesh_geometry::invalidate_after_dispatch(result)?;
        Ok(())
    }

    fn set_frame_range(&self, access: SessionAccess<'_, '_>, start: i32, end: i32) -> Result<()> {
        if start > end {
            return Err(BlError::ValueError(format!(
                "frame range start {start} must not exceed end {end}"
            )));
        }
        let py = access.raw_python();
        let previous_start = self.frame_start(py)?;
        let previous_end = self.frame_end(py)?;
        let requested_start = i64::from(start);
        let requested_end = i64::from(end);
        let start_write = {
            let apply_scene = self.clone_ref(py);
            let rollback_scene = self.clone_ref(py);
            ScenePropertyWrite::new(
                move || {
                    apply_scene.set_frame_start(py, requested_start)?;
                    validate_i64_property(
                        "set frame range",
                        "frame_start",
                        requested_start,
                        apply_scene.frame_start(py)?,
                    )
                },
                move || {
                    rollback_scene.set_frame_start(py, previous_start)?;
                    validate_i64_property(
                        "restore frame range",
                        "frame_start",
                        previous_start,
                        rollback_scene.frame_start(py)?,
                    )
                },
            )
        };
        let end_write = {
            let apply_scene = self.clone_ref(py);
            let rollback_scene = self.clone_ref(py);
            ScenePropertyWrite::new(
                move || {
                    apply_scene.set_frame_end(py, requested_end)?;
                    validate_i64_property(
                        "set frame range",
                        "frame_end",
                        requested_end,
                        apply_scene.frame_end(py)?,
                    )
                },
                move || {
                    rollback_scene.set_frame_end(py, previous_end)?;
                    validate_i64_property(
                        "restore frame range",
                        "frame_end",
                        previous_end,
                        rollback_scene.frame_end(py)?,
                    )
                },
            )
        };
        let writes = if requested_start > previous_end {
            [end_write, start_write]
        } else {
            [start_write, end_write]
        };
        let final_scene = self.clone_ref(py);
        let rollback_scene = self.clone_ref(py);
        execute_scene_property_writes_with_final_readback(
            "set frame range",
            writes,
            move || {
                validate_frame_range(
                    "set frame range",
                    requested_start,
                    requested_end,
                    final_scene.frame_start(py)?,
                    final_scene.frame_end(py)?,
                )
            },
            move || {
                validate_frame_range(
                    "restore frame range",
                    previous_start,
                    previous_end,
                    rollback_scene.frame_start(py)?,
                    rollback_scene.frame_end(py)?,
                )
            },
        )
    }

    fn ensure_world(&self, access: SessionAccess<'_, '_>) -> Result<World> {
        let py = access.raw_python();
        let existing = self.bind(py).getattr(intern!(py, "world"))?;
        if !existing.is_none() {
            return Ok(existing.extract()?);
        }
        let worlds = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "worlds"))?;

        transaction::run("ensure scene world", |runner| {
            // Keep the raw return value until the inverse is registered.  Extracting a typed
            // wrapper is fallible, while the raw RNA handle is already sufficient for exact
            // cleanup if extraction or a later assignment fails.
            let created = runner
                .non_restorable_step(|| Ok(worlds.call_method1(intern!(py, "new"), ("World",))?))?;
            let rollback_world = created.clone().unbind();
            runner.register_rollback(move || {
                remove_datablock(py, &worlds, rollback_world.bind(py).as_any())
            });
            let world: World = runner.non_restorable_step(|| Ok(created.extract()?))?;

            runner.non_restorable_step(|| {
                world.set_use_nodes(py, true)?;
                Ok(())
            })?;
            runner.non_restorable_step(|| validate_world_use_nodes(world.use_nodes(py)?))?;

            // The scene was known to have no world before creation.  Restore that exact state
            // before removing the newly-created datablock on every later failure.
            let rollback_scene = self.clone_ref(py);
            runner.register_rollback(move || clear_scene_world(py, &rollback_scene));
            runner.non_restorable_step(|| {
                self.set_world(py, Some(world.clone_ref(py)))?;
                Ok(())
            })?;
            runner.non_restorable_step(|| {
                let assigned = self.bind(py).getattr(intern!(py, "world"))?;
                let actual_pointer = if assigned.is_none() {
                    None
                } else {
                    Some(rna_pointer(assigned.as_any())?)
                };
                let expected_pointer = rna_pointer(world.bind(py).as_any())?;
                validate_pointer_postcondition(
                    "scene world assignment",
                    expected_pointer,
                    actual_pointer,
                )
            })?;
            Ok(world)
        })
    }

    fn set_compositor(
        &self,
        access: SessionAccess<'_, '_>,
        tree: &CompositorNodeTree,
    ) -> Result<()> {
        let py = access.raw_python();
        let tree: &NodeTree = tree.as_ref();
        let previous = self.compositing_node_group(py)?;
        let previous_pointer = previous
            .as_ref()
            .map(|value| rna_pointer(value.bind(py).as_any()))
            .transpose()?;
        let expected_pointer = rna_pointer(tree.bind(py).as_any())?;
        let apply_scene = self.clone_ref(py);
        let rollback_scene = self.clone_ref(py);
        execute_scene_property_writes(
            "set scene compositor",
            [ScenePropertyWrite::new(
                move || {
                    apply_scene.set_compositing_node_group(py, Some(tree.clone_ref(py)))?;
                    let actual = scene_compositor_pointer(&apply_scene, py)?;
                    validate_optional_pointer(
                        "set scene compositor",
                        "compositing_node_group",
                        Some(expected_pointer),
                        actual,
                    )
                },
                move || {
                    rollback_scene.set_compositing_node_group(py, previous)?;
                    let actual = scene_compositor_pointer(&rollback_scene, py)?;
                    validate_optional_pointer(
                        "restore scene compositor",
                        "compositing_node_group",
                        previous_pointer,
                        actual,
                    )
                },
            )],
        )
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
        let py = access.raw_python();
        let node_groups = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "node_groups"))?;

        transaction::run("ensure scene compositor", |runner| {
            // Preserve the actual object returned by Blender.  The requested name may be
            // uniquified (for example, to `name.001`), so rollback must never call `get(name)`.
            let created = runner.non_restorable_step(|| {
                Ok(node_groups.call_method1(
                    intern!(py, "new"),
                    (name, bl_idname::<CompositorNodeTree>()),
                )?)
            })?;
            let rollback_tree = created.clone().unbind();
            runner.register_rollback(move || {
                remove_datablock(py, &node_groups, rollback_tree.bind(py).as_any())
            });
            let tree: CompositorNodeTree = runner.non_restorable_step(|| Ok(created.extract()?))?;

            // Creation was performed while the scene had no compositor group.  Restore that
            // pre-state before removing the exact new node tree during rollback.
            let rollback_scene = self.clone_ref(py);
            runner.register_rollback(move || clear_scene_compositor(py, &rollback_scene));
            runner.non_restorable_step(|| {
                let tree: &NodeTree = tree.as_ref();
                self.set_compositing_node_group(py, Some(tree.clone_ref(py)))?;
                Ok(())
            })?;
            runner.non_restorable_step(|| {
                let assigned = self
                    .bind(py)
                    .getattr(intern!(py, "compositing_node_group"))?;
                let actual_pointer = if assigned.is_none() {
                    None
                } else {
                    Some(rna_pointer(assigned.as_any())?)
                };
                let expected_pointer = rna_pointer(tree.bind(py).as_any())?;
                validate_pointer_postcondition(
                    "scene compositor assignment",
                    expected_pointer,
                    actual_pointer,
                )
            })?;
            Ok(tree)
        })
    }

    fn ensure_rigidbody_world(&self, access: SessionAccess<'_, '_>) -> Result<RigidBodyWorld> {
        let py = access.raw_python();
        let scene = self.bind(py);
        if rigidbody_world_pointer(self, py)?.is_none() {
            let overrides = PyDict::new(py);
            overrides.set_item(intern!(py, "scene"), self.bind(py))?;
            let mut guard = TempOverride::new(access, &overrides)?;
            let primary: Result<RigidBodyWorld> = transaction::run(
                "ensure rigid-body world",
                |runner| {
                    let operator =
                        bpy::ops_call(py, "rigidbody", "world_add", &PyDict::new(py)).map(|_| ());
                    crate::types::objects::mesh_geometry::invalidate_all_evaluated_mesh_slots();
                    let current = scene.getattr(intern!(py, "rigidbody_world"));
                    let after = match &current {
                        Ok(current) if current.is_none() => Ok(None),
                        Ok(current) => rna_pointer(current.as_any()).map(Some),
                        Err(error) => Err(BlError::PyError(error.clone_ref(py))),
                    };
                    let created_pointer =
                        classify_rigidbody_world_add(operator, after, |pointer| {
                            remove_rigidbody_world(py, self, pointer)
                        })?;
                    let created = current?;
                    let rollback_scene = self.clone_ref(py);
                    runner.register_rollback(move || {
                        remove_rigidbody_world(py, &rollback_scene, created_pointer)
                    });
                    let created_pointer = runner.non_restorable_step(|| Ok(created_pointer))?;
                    runner.non_restorable_step(|| {
                        let actual = rigidbody_world_pointer(self, py)?;
                        if actual != Some(created_pointer) {
                            return Err(BlError::ValueError(format!(
                                "rigidbody.world_add returned an unexpected world identity: expected {created_pointer}, got {actual:?}"
                            )));
                        }
                        Ok(created.extract()?)
                    })
                },
            );
            // The transaction's value already contains the only fallible post-mutation typed
            // extraction. Do not query `scene.rigidbody_world` again after the transaction: that
            // extraction would run outside rollback and could turn a real mutation into an
            // ordinary error. A close failure after a successful world_add is partial as well.
            return finish_mutation_with_cleanup(
                "ensure rigid-body world",
                2,
                primary,
                guard.close(access),
            );
        }
        Ok(scene.getattr(intern!(py, "rigidbody_world"))?.extract()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    #[derive(Debug, Default, PartialEq, Eq)]
    struct FakeSceneState {
        world: bool,
        use_nodes: bool,
        assigned: bool,
        step: usize,
        fail_at: usize,
        fail_clear: bool,
        noop_clear: bool,
        events: Vec<&'static str>,
    }

    fn fake_clear_scene(state: &mut FakeSceneState) -> Result<()> {
        state.events.push("clear_scene");
        if state.fail_clear {
            return Err(BlError::ValueError(
                "fake scene clear setter failed".to_owned(),
            ));
        }
        if !state.noop_clear {
            state.assigned = false;
        }
        validate_scene_clear("fake scene rollback", state.assigned.then_some(7))
    }

    fn fake_scene_step(
        state: &Rc<RefCell<FakeSceneState>>,
        name: &'static str,
        mutate: impl FnOnce(&mut FakeSceneState),
    ) -> Result<()> {
        let mut state = state.borrow_mut();
        let step = state.step;
        state.step += 1;
        state.events.push(name);
        mutate(&mut state);
        if step == state.fail_at {
            Err(BlError::ValueError(format!(
                "fake scene step {name} failed"
            )))
        } else {
            Ok(())
        }
    }

    fn has_partial(error: &BlError) -> bool {
        match error {
            BlError::PartialMutation { .. } => true,
            BlError::PrimaryAndCleanup { primary, cleanup } => {
                has_partial(primary) || has_partial(cleanup)
            }
            _ => false,
        }
    }

    #[derive(Debug, Default, PartialEq, Eq)]
    struct FakeSceneProperties {
        values: [i64; 3],
        step: usize,
        fail_at: Option<usize>,
        noop_apply_at: Option<usize>,
        fail_restore_at: Option<usize>,
        noop_restore: bool,
        events: Vec<&'static str>,
    }

    fn fake_scene_property_write(
        state: &Rc<RefCell<FakeSceneProperties>>,
        index: usize,
        requested: i64,
        previous: i64,
    ) -> ScenePropertyWrite<'static> {
        let apply_state = Rc::clone(state);
        let rollback_state = Rc::clone(state);
        ScenePropertyWrite::new(
            move || {
                let mut state = apply_state.borrow_mut();
                let step = state.step;
                state.step += 1;
                state.events.push("apply");
                if state.noop_apply_at != Some(index) {
                    state.values[index] = requested;
                }
                if state.fail_at == Some(step) {
                    return Err(BlError::ValueError(format!(
                        "fake scene property {index} failed"
                    )));
                }
                validate_i64_property(
                    "fake scene properties",
                    match index {
                        0 => "resolution_x",
                        1 => "resolution_y",
                        2 => "resolution_percentage",
                        _ => unreachable!(),
                    },
                    requested,
                    state.values[index],
                )
            },
            move || {
                let mut state = rollback_state.borrow_mut();
                state.events.push("restore");
                if state.fail_restore_at == Some(index) {
                    return Err(BlError::ValueError(format!(
                        "fake scene property {index} restore failed"
                    )));
                }
                if !state.noop_restore {
                    state.values[index] = previous;
                }
                validate_i64_property(
                    "restore fake scene properties",
                    match index {
                        0 => "resolution_x",
                        1 => "resolution_y",
                        2 => "resolution_percentage",
                        _ => unreachable!(),
                    },
                    previous,
                    state.values[index],
                )
            },
        )
    }

    fn fake_scene_property_plan(
        fail_at: Option<usize>,
        noop_apply_at: Option<usize>,
        fail_restore_at: Option<usize>,
        noop_restore: bool,
    ) -> (Result<()>, Rc<RefCell<FakeSceneProperties>>) {
        let state = Rc::new(RefCell::new(FakeSceneProperties {
            values: [640, 480, 50],
            fail_at,
            noop_apply_at,
            fail_restore_at,
            noop_restore,
            ..FakeSceneProperties::default()
        }));
        let result = execute_scene_property_writes(
            "fake scene properties",
            [
                fake_scene_property_write(&state, 0, 1920, 640),
                fake_scene_property_write(&state, 1, 1080, 480),
                fake_scene_property_write(&state, 2, 100, 50),
            ],
        );
        (result, state)
    }

    #[test]
    fn scene_property_writes_restore_all_prior_values_after_a_later_failure() {
        let (result, state) = fake_scene_property_plan(Some(1), None, None, false);
        let error = result.expect_err("the second property failure must fail");
        assert!(has_partial(&error));
        assert_eq!(state.borrow().values, [640, 480, 50]);
        assert_eq!(
            state.borrow().events,
            ["apply", "apply", "restore", "restore"]
        );
    }

    #[test]
    fn scene_property_noop_setter_is_detected_and_rolled_back() {
        let (result, state) = fake_scene_property_plan(None, Some(1), None, false);
        let error = result.expect_err("a silent scene property setter must fail readback");
        assert!(has_partial(&error));
        assert_eq!(state.borrow().values, [640, 480, 50]);
    }

    #[test]
    fn scene_property_restore_failure_preserves_the_primary_and_residual_value() {
        let (result, state) = fake_scene_property_plan(Some(1), None, Some(0), false);
        let error = result.expect_err("a failed scene property restore must fail");
        assert!(has_partial(&error));
        assert!(matches!(error, BlError::PrimaryAndCleanup { .. }));
        assert_eq!(state.borrow().values, [1920, 480, 50]);
    }

    fn fake_world_plan(fail_at: usize) -> (Result<()>, Rc<RefCell<FakeSceneState>>) {
        let state = Rc::new(RefCell::new(FakeSceneState {
            fail_at,
            ..FakeSceneState::default()
        }));
        let result = transaction::run("fake scene world", |runner| {
            let create_state = Rc::clone(&state);
            runner.non_restorable_step(|| {
                fake_scene_step(&create_state, "create", |state| state.world = true)
            })?;
            let remove_state = Rc::clone(&state);
            runner.register_rollback(move || {
                let mut state = remove_state.borrow_mut();
                state.events.push("remove_world");
                state.world = false;
                state.use_nodes = false;
                Ok(())
            });

            let extract_state = Rc::clone(&state);
            runner.non_restorable_step(|| fake_scene_step(&extract_state, "extract", |_| {}))?;
            let nodes_state = Rc::clone(&state);
            runner.non_restorable_step(|| {
                fake_scene_step(&nodes_state, "use_nodes", |state| state.use_nodes = true)
            })?;
            let validate_state = Rc::clone(&state);
            runner.non_restorable_step(|| {
                fake_scene_step(&validate_state, "validate_use_nodes", |state| {
                    if !state.use_nodes {
                        state.events.push("bad_use_nodes");
                    }
                })?;
                if !validate_state.borrow().use_nodes {
                    return Err(BlError::ValueError(
                        "fake world was created without use_nodes enabled".to_owned(),
                    ));
                }
                Ok(())
            })?;
            let clear_state = Rc::clone(&state);
            runner.register_rollback(move || {
                let mut state = clear_state.borrow_mut();
                fake_clear_scene(&mut state)
            });

            let assign_state = Rc::clone(&state);
            runner.non_restorable_step(|| {
                fake_scene_step(&assign_state, "assign", |state| state.assigned = true)
            })?;
            let verify_state = Rc::clone(&state);
            runner
                .non_restorable_step(|| fake_scene_step(&verify_state, "postcondition", |_| {}))?;
            Ok(())
        });
        (result, state)
    }

    #[test]
    fn pointer_postcondition_accepts_only_the_created_identity() {
        assert!(validate_pointer_postcondition("scene world", 7, Some(7)).is_ok());
        for actual in [None, Some(3), Some(8)] {
            let error = validate_pointer_postcondition("scene world", 7, actual)
                .expect_err("missing or foreign identity must fail");
            assert!(
                matches!(error, BlError::ValueError(message) if message.contains("scene world"))
            );
        }
    }

    #[test]
    fn datablock_removal_requires_exact_identity_and_no_collateral_delta() {
        assert!(validate_removed_datablock("world", 22, &[11, 22], &[11]).is_ok());
        for after in [vec![11, 22], vec![22], vec![11, 33]] {
            let error = validate_removed_datablock("world", 22, &[11, 22], &after)
                .expect_err("a no-op or collateral removal must fail");
            assert!(error.to_string().contains("collection identity/order"));
        }
        let error = validate_removed_datablock("world", 22, &[11], &[])
            .expect_err("a foreign identity must not be removed");
        assert!(error.to_string().contains("absent before removal"));
    }

    #[test]
    fn scene_clear_readback_rejects_a_noop_setter() {
        assert!(validate_scene_clear("scene world rollback", None).is_ok());
        let error = validate_scene_clear("scene world rollback", Some(22))
            .expect_err("a no-op scene clear must fail readback");
        assert!(error.to_string().contains("did not clear"));
    }

    #[test]
    fn world_postcondition_requires_node_mode() {
        assert!(validate_world_use_nodes(true).is_ok());
        let error = validate_world_use_nodes(false).expect_err("disabled nodes must fail");
        assert!(matches!(error, BlError::ValueError(message) if message.contains("use_nodes")));
    }

    #[test]
    fn rigidbody_world_add_classifier_reports_every_dispatched_failure_structurally() {
        let error = classify_rigidbody_world_add(
            Err(BlError::ValueError("world_add failed".to_owned())),
            Ok(None),
            |_| panic!("no visible world has no cleanup identity"),
        )
        .expect_err("failed world_add without visible world must fail");
        assert!(has_partial(&error));

        let state = Rc::new(RefCell::new(Some(41_usize)));
        let cleanup_state = Rc::clone(&state);
        let error = classify_rigidbody_world_add(
            Err(BlError::ValueError("world_add failed".to_owned())),
            Ok(Some(41)),
            move |pointer| {
                assert_eq!(pointer, 41);
                *cleanup_state.borrow_mut() = None;
                Ok(())
            },
        )
        .expect_err("failed world_add with visible world must fail");
        assert!(has_partial(&error));
        assert_eq!(*state.borrow(), None);

        let state = Rc::new(RefCell::new(Some(42_usize)));
        let cleanup_state = Rc::clone(&state);
        let error = classify_rigidbody_world_add(
            Err(BlError::ValueError("world_add failed".to_owned())),
            Ok(Some(42)),
            move |pointer| {
                assert_eq!(pointer, 42);
                assert_eq!(*cleanup_state.borrow(), Some(42));
                Err(BlError::ValueError("world_remove failed".to_owned()))
            },
        )
        .expect_err("cleanup failure must preserve both structural errors");
        assert!(has_partial(&error));
        assert!(matches!(error, BlError::PrimaryAndCleanup { .. }));
        assert_eq!(*state.borrow(), Some(42));

        let error = classify_rigidbody_world_add(Ok(()), Ok(None), |_| {
            panic!("successful world_add without a world has no cleanup identity")
        })
        .expect_err("successful world_add without visible world must fail");
        assert!(has_partial(&error));

        assert_eq!(
            classify_rigidbody_world_add(Ok(()), Ok(Some(43)), |_| Ok(())).expect("world identity"),
            43
        );
    }

    #[test]
    fn scene_world_plan_reports_partial_and_restores_each_later_failure() {
        for fail_at in 0..=5 {
            let (result, state) = fake_world_plan(fail_at);
            let error = result.expect_err("injected scene failure must fail");
            assert!(
                has_partial(&error),
                "failure {fail_at} must be structural partial"
            );
            let state = state.borrow();
            match fail_at {
                0 => {
                    assert_eq!(state.events, ["create"]);
                    assert!(state.world, "a failed create has no returned identity");
                }
                1 => {
                    assert_eq!(state.events, ["create", "extract", "remove_world"]);
                    assert!(!state.world);
                    assert!(!state.use_nodes);
                }
                2 => {
                    assert_eq!(
                        state.events,
                        ["create", "extract", "use_nodes", "remove_world"]
                    );
                    assert!(!state.world);
                    assert!(!state.use_nodes);
                    assert!(!state.assigned);
                }
                3 => {
                    assert_eq!(
                        state.events,
                        [
                            "create",
                            "extract",
                            "use_nodes",
                            "validate_use_nodes",
                            "remove_world"
                        ]
                    );
                    assert!(!state.world);
                    assert!(!state.use_nodes);
                    assert!(!state.assigned);
                }
                4 => {
                    assert_eq!(
                        state.events,
                        [
                            "create",
                            "extract",
                            "use_nodes",
                            "validate_use_nodes",
                            "assign",
                            "clear_scene",
                            "remove_world"
                        ]
                    );
                    assert!(!state.world);
                    assert!(!state.use_nodes);
                    assert!(!state.assigned);
                }
                5 => {
                    assert_eq!(
                        state.events,
                        [
                            "create",
                            "extract",
                            "use_nodes",
                            "validate_use_nodes",
                            "assign",
                            "postcondition",
                            "clear_scene",
                            "remove_world"
                        ]
                    );
                    assert!(!state.world);
                    assert!(!state.use_nodes);
                    assert!(!state.assigned);
                }
                _ => unreachable!(),
            }
        }
    }

    #[test]
    fn scene_clear_failure_is_paired_and_retains_the_assignment() {
        let state = Rc::new(RefCell::new(FakeSceneState {
            assigned: true,
            fail_clear: true,
            ..FakeSceneState::default()
        }));
        let rollback_state = Rc::clone(&state);
        let error = transaction::run("fake scene clear", |runner| {
            runner.register_rollback(move || {
                let mut state = rollback_state.borrow_mut();
                fake_clear_scene(&mut state)
            });
            runner.non_restorable_step(|| {
                Err::<(), _>(BlError::ValueError("fake scene primary failed".to_owned()))
            })
        })
        .expect_err("primary failure must run scene clear");
        assert!(matches!(error, BlError::PrimaryAndCleanup { .. }));
        assert!(has_partial(&error));
        assert!(state.borrow().assigned);
    }

    #[test]
    fn scene_clear_noop_is_reported_as_cleanup_failure() {
        let state = Rc::new(RefCell::new(FakeSceneState {
            assigned: true,
            noop_clear: true,
            ..FakeSceneState::default()
        }));
        let rollback_state = Rc::clone(&state);
        let error = transaction::run("fake scene clear", |runner| {
            runner.register_rollback(move || {
                let mut state = rollback_state.borrow_mut();
                fake_clear_scene(&mut state)
            });
            runner.non_restorable_step(|| {
                Err::<(), _>(BlError::ValueError("fake scene primary failed".to_owned()))
            })
        })
        .expect_err("primary failure must run scene clear");
        assert!(matches!(error, BlError::PrimaryAndCleanup { .. }));
        assert!(state.borrow().assigned);
    }

    #[derive(Debug, Default, PartialEq, Eq)]
    struct FakeRigidBodyState {
        world: Option<usize>,
        next: usize,
        step: usize,
        fail_at: usize,
        fail_remove: bool,
        events: Vec<&'static str>,
    }

    fn fake_rigidbody_step(
        state: &Rc<RefCell<FakeRigidBodyState>>,
        name: &'static str,
        mutate: impl FnOnce(&mut FakeRigidBodyState),
    ) -> Result<()> {
        let mut state = state.borrow_mut();
        let step = state.step;
        state.step += 1;
        state.events.push(name);
        mutate(&mut state);
        if step == state.fail_at {
            Err(BlError::ValueError(format!(
                "fake rigid-body step {name} failed"
            )))
        } else {
            Ok(())
        }
    }

    fn fake_rigidbody_world_plan(
        fail_at: usize,
        fail_remove: bool,
    ) -> (Result<usize>, Rc<RefCell<FakeRigidBodyState>>) {
        let state = Rc::new(RefCell::new(FakeRigidBodyState {
            next: 41,
            fail_at,
            fail_remove,
            ..FakeRigidBodyState::default()
        }));
        let result = transaction::run("fake ensure rigid-body world", |runner| {
            let create_state = Rc::clone(&state);
            let created = runner.non_restorable_step(|| {
                let mut created = None;
                fake_rigidbody_step(&create_state, "world_add", |state| {
                    let world = state.next;
                    state.next += 1;
                    state.world = Some(world);
                    created = Some(world);
                })?;
                created.ok_or_else(|| {
                    BlError::ValueError("fake world_add returned no identity".to_owned())
                })
            })?;

            let rollback_state = Rc::clone(&state);
            runner.register_rollback(move || {
                let mut state = rollback_state.borrow_mut();
                state.events.push("world_remove");
                if state.fail_remove {
                    return Err(BlError::ValueError(
                        "fake rigid-body world removal failed".to_owned(),
                    ));
                }
                if state.world != Some(created) {
                    return Err(BlError::ValueError(
                        "fake rollback refused a foreign rigid-body world".to_owned(),
                    ));
                }
                state.world = None;
                Ok(())
            });

            let extract_state = Rc::clone(&state);
            runner
                .non_restorable_step(|| fake_rigidbody_step(&extract_state, "extract", |_| {}))?;
            let verify_state = Rc::clone(&state);
            runner.non_restorable_step(|| {
                fake_rigidbody_step(&verify_state, "postcondition", |state| {
                    if state.world != Some(created) {
                        state.events.push("bad_identity");
                    }
                })?;
                if verify_state.borrow().world != Some(created) {
                    return Err(BlError::ValueError(
                        "fake rigid-body world identity readback failed".to_owned(),
                    ));
                }
                Ok(())
            })?;
            Ok(created)
        });
        (result, state)
    }

    #[test]
    fn rigidbody_world_failure_matrix_keeps_identity_truthful() {
        for fail_at in 0..=2 {
            let (result, state) = fake_rigidbody_world_plan(fail_at, false);
            let error = result.expect_err("injected rigid-body failure must fail");
            assert!(
                has_partial(&error),
                "failure {fail_at} must be structural partial"
            );
            let state = state.borrow();
            if fail_at == 0 {
                assert_eq!(state.world, Some(41));
                assert_eq!(state.events, ["world_add"]);
            } else {
                assert_eq!(state.world, None);
                assert_eq!(
                    state.events,
                    if fail_at == 1 {
                        vec!["world_add", "extract", "world_remove"]
                    } else {
                        vec!["world_add", "extract", "postcondition", "world_remove"]
                    }
                );
            }
        }
    }

    #[test]
    fn rigidbody_world_cleanup_failure_after_success_is_partial() {
        let (result, state) = fake_rigidbody_world_plan(2, true);
        let error = result.expect_err("postcondition failure must fail");
        assert!(has_partial(&error));
        assert!(matches!(error, BlError::PrimaryAndCleanup { .. }));
        assert_eq!(state.borrow().world, Some(41));
    }

    #[test]
    fn override_cleanup_failure_after_success_is_partial() {
        let error = finish_mutation_with_cleanup(
            "ensure rigid-body world",
            2,
            Ok(41_usize),
            Err(BlError::ValueError("override exit failed".to_owned())),
        )
        .expect_err("successful mutation with failed override cleanup must fail");
        assert!(matches!(
            error,
            BlError::PartialMutation {
                operation: "ensure rigid-body world",
                completed_steps: 2,
                source,
            } if matches!(&*source, BlError::ValueError(message) if message == "override exit failed")
        ));
    }

    #[derive(Debug, Default, PartialEq, Eq)]
    struct FakeCompositorState {
        datablocks: Vec<(usize, String)>,
        assigned: Option<usize>,
        extracted: Option<usize>,
        next: usize,
        step: usize,
        fail_at: usize,
        fail_clear: bool,
        noop_clear: bool,
        noop_remove: bool,
        collateral_remove: bool,
        events: Vec<&'static str>,
    }

    fn fake_compositor_plan(fail_at: usize) -> (Result<usize>, Rc<RefCell<FakeCompositorState>>) {
        fake_compositor_plan_with_cleanup(fail_at, CompositorCleanupFaults::default())
    }

    #[derive(Default)]
    struct CompositorCleanupFaults {
        fail_clear: bool,
        noop_clear: bool,
        noop_remove: bool,
        collateral_remove: bool,
    }

    fn fake_compositor_plan_with_cleanup(
        fail_at: usize,
        faults: CompositorCleanupFaults,
    ) -> (Result<usize>, Rc<RefCell<FakeCompositorState>>) {
        let state = Rc::new(RefCell::new(FakeCompositorState {
            datablocks: vec![(11, "Comp".to_owned())],
            next: 22,
            fail_at,
            fail_clear: faults.fail_clear,
            noop_clear: faults.noop_clear,
            noop_remove: faults.noop_remove,
            collateral_remove: faults.collateral_remove,
            ..FakeCompositorState::default()
        }));
        let result = transaction::run("fake scene compositor", |runner| {
            let create_state = Rc::clone(&state);
            let created = runner.non_restorable_step(|| {
                let mut state = create_state.borrow_mut();
                let step = state.step;
                state.step += 1;
                state.events.push("create");
                let id = state.next;
                state.next += 1;
                // The requested name collides, so Blender returns a uniquified identity. Cleanup
                // must use that identity rather than resolving the requested name again.
                state.datablocks.push((id, "Comp.001".to_owned()));
                if step == state.fail_at {
                    Err(BlError::ValueError(
                        "fake compositor create failed".to_owned(),
                    ))
                } else {
                    Ok(id)
                }
            })?;
            let remove_state = Rc::clone(&state);
            runner.register_rollback(move || {
                let mut state = remove_state.borrow_mut();
                state.events.push("remove");
                let before: Vec<_> = state.datablocks.iter().map(|(id, _)| *id).collect();
                if !state.noop_remove {
                    state.datablocks.retain(|(id, _)| *id != created);
                    if state.collateral_remove {
                        state.datablocks.retain(|(id, _)| *id != 11);
                    }
                }
                let after: Vec<_> = state.datablocks.iter().map(|(id, _)| *id).collect();
                validate_removed_datablock("compositor", created, &before, &after)
            });

            let extract_state = Rc::clone(&state);
            runner.non_restorable_step(|| {
                let mut state = extract_state.borrow_mut();
                let step = state.step;
                state.step += 1;
                state.events.push("extract");
                if step == state.fail_at {
                    Err(BlError::ValueError(
                        "fake compositor extraction failed".to_owned(),
                    ))
                } else {
                    state.extracted = Some(created);
                    Ok(())
                }
            })?;
            let clear_state = Rc::clone(&state);
            runner.register_rollback(move || {
                let mut state = clear_state.borrow_mut();
                state.events.push("clear_scene");
                if state.fail_clear {
                    return Err(BlError::ValueError(
                        "fake compositor clear setter failed".to_owned(),
                    ));
                }
                if !state.noop_clear {
                    state.assigned = None;
                }
                validate_scene_clear("fake compositor rollback", state.assigned)
            });
            let assign_state = Rc::clone(&state);
            runner.non_restorable_step(|| {
                let mut state = assign_state.borrow_mut();
                let step = state.step;
                state.step += 1;
                state.events.push("assign");
                state.assigned = Some(state.extracted.ok_or_else(|| {
                    BlError::ValueError("fake compositor was not typed-extracted".to_owned())
                })?);
                if step == state.fail_at {
                    Err(BlError::ValueError(
                        "fake compositor assignment failed".to_owned(),
                    ))
                } else {
                    Ok(())
                }
            })?;
            let verify_state = Rc::clone(&state);
            runner.non_restorable_step(|| {
                let mut state = verify_state.borrow_mut();
                let step = state.step;
                state.step += 1;
                state.events.push("postcondition");
                if state.assigned != Some(created) {
                    return Err(BlError::ValueError(
                        "fake compositor identity postcondition failed".to_owned(),
                    ));
                }
                if step == state.fail_at {
                    Err(BlError::ValueError(
                        "fake compositor verify failed".to_owned(),
                    ))
                } else {
                    Ok(())
                }
            })?;
            Ok(created)
        });
        (result, state)
    }

    #[test]
    fn compositor_failure_matrix_removes_exact_uniquified_identity() {
        for fail_at in 0..=3 {
            let (result, state) = fake_compositor_plan(fail_at);
            let error = result.expect_err("injected compositor failure must fail");
            assert!(
                has_partial(&error),
                "failure {fail_at} must be structural partial"
            );
            let state = state.borrow();
            match fail_at {
                0 => {
                    assert_eq!(state.datablocks.len(), 2);
                    assert_eq!(state.events, ["create"]);
                }
                1 => {
                    assert_eq!(state.datablocks, [(11, "Comp".to_owned())]);
                    assert_eq!(state.events, ["create", "extract", "remove"]);
                }
                2 => {
                    assert_eq!(state.datablocks, [(11, "Comp".to_owned())]);
                    assert_eq!(state.assigned, None);
                    assert_eq!(
                        state.events,
                        ["create", "extract", "assign", "clear_scene", "remove"]
                    );
                }
                3 => {
                    assert_eq!(state.datablocks, [(11, "Comp".to_owned())]);
                    assert_eq!(state.assigned, None);
                    assert_eq!(
                        state.events,
                        [
                            "create",
                            "extract",
                            "assign",
                            "postcondition",
                            "clear_scene",
                            "remove"
                        ]
                    );
                }
                _ => unreachable!(),
            }
        }
    }

    #[test]
    fn compositor_cleanup_rejects_noop_or_collateral_removal() {
        for (noop_remove, collateral_remove) in [(true, false), (false, true)] {
            let (result, state) = fake_compositor_plan_with_cleanup(
                2,
                CompositorCleanupFaults {
                    noop_remove,
                    collateral_remove,
                    ..CompositorCleanupFaults::default()
                },
            );
            let error = result.expect_err("injected post-assignment failure must fail");
            assert!(has_partial(&error));
            assert!(matches!(error, BlError::PrimaryAndCleanup { .. }));
            assert_eq!(
                state.borrow().datablocks.len(),
                if noop_remove { 2 } else { 0 }
            );
        }
    }

    #[test]
    fn compositor_clear_noop_and_setter_failure_keep_paired_diagnostics() {
        for (fail_clear, noop_clear) in [(true, false), (false, true)] {
            let (result, state) = fake_compositor_plan_with_cleanup(
                2,
                CompositorCleanupFaults {
                    fail_clear,
                    noop_clear,
                    ..CompositorCleanupFaults::default()
                },
            );
            let error = result.expect_err("injected assignment failure must fail");
            assert!(has_partial(&error));
            assert!(matches!(error, BlError::PrimaryAndCleanup { .. }));
            assert_eq!(state.borrow().assigned, Some(22));
            assert_eq!(state.borrow().datablocks, [(11, "Comp".to_owned())]);
        }
    }
}
