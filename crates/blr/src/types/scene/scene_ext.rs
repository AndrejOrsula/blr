//! Ergonomics for the generated [`Scene`] newtype — the build-scene → render-to-file workflow.
//!
//! These helpers drive `scene.render` (a [`RenderSettings`](blr_sys::bpy::types::RenderSettings))
//! and the `bpy.ops.render.render` operator so callers can configure output and produce image
//! files in a few typed calls, e.g. for capturing renders as observations.
use crate::bpy;
use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::types::TempOverride;
use crate::types::nodes::{self, CompositorNodeTree};
use crate::types::observation::{RenderObservation, RenderObservationOptions};
use crate::utils::python_helpers;
use crate::utils::transaction::{self, RollbackRunner};
use blr_sys::bpy::types::{
    NodeTree, Object, Object_type, RenderSettingsMethods, RigidBodyWorld, Scene, SceneMethods,
    World,
};
use blr_sys::{PyObjectBase, PyTypeMarker};
use pyo3::types::{PyAny, PyAnyMethods, PyDict, PyDictMethods};
use pyo3::{Bound, Python, intern};
use std::fmt::Debug;
use std::path::Path;

fn collection_pointers(collection: &Bound<'_, PyAny>) -> Result<Vec<usize>> {
    collection
        .try_iter()?
        .map(|value| python_helpers::rna_pointer(&value?))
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
    let pointer = python_helpers::rna_pointer(value)?;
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
    runtime::ensure_live_if_initialized()?;
    let current = scene.bind(py).getattr(intern!(py, "rigidbody_world"))?;
    if current.is_none() {
        return Ok(());
    }
    let current_pointer = python_helpers::rna_pointer(current.as_any())?;
    if current_pointer != expected_pointer {
        return Err(BlError::ValueError(
            "refusing to remove a different rigid-body world during rollback".to_owned(),
        ));
    }
    let operator = mesh_geometry::fenced(|| {
        bpy::ops_call(py, "rigidbody", "world_remove", &PyDict::new(py)).map(|_| ())
    });
    if let Err(liveness) = runtime::ensure_live_if_initialized() {
        let source = match operator {
            Ok(()) => liveness,
            Err(primary) => with_secondary(primary, liveness),
        };
        return Err(partial("remove rigid-body world", 0, source));
    }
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

/// RNA identity of an optional pointer property value, or `None` when the property is unset.
fn optional_rna_pointer(value: &Bound<'_, PyAny>) -> Result<Option<usize>> {
    if value.is_none() {
        Ok(None)
    } else {
        Ok(Some(python_helpers::rna_pointer(value)?))
    }
}

fn rigidbody_world_pointer(scene: &Scene, py: Python<'_>) -> Result<Option<usize>> {
    optional_rna_pointer(&scene.bind(py).getattr(intern!(py, "rigidbody_world"))?)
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

fn dispatch_and_invalidate<T, E>(
    dispatch: impl FnOnce() -> result::Result<T, E>,
) -> DispatchOutcome<T>
where
    BlError: From<E>,
{
    mesh_geometry::fenced_outcome(dispatch)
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
        Err(primary) => python_helpers::finish_with_cleanup(Err(primary), cleanup),
    }
}

/// One scene property write with the exact value restoration required if a later write fails.
///
/// Property assignment can report an error after changing the RNA value. The write therefore
/// registers its inverse before dispatch, and its apply/rollback closures both read the exact
/// property back so a silent setter cannot be reported as success.
struct ScenePropertyWrite<'scope> {
    apply: Box<dyn FnOnce() -> DispatchOutcome<()> + 'scope>,
    rollback: Box<dyn FnOnce() -> Result<()> + 'scope>,
}

impl<'scope> ScenePropertyWrite<'scope> {
    fn new(
        apply: impl FnOnce() -> Result<()> + 'scope,
        rollback: impl FnOnce() -> Result<()> + 'scope,
    ) -> Self {
        Self {
            apply: Box::new(|| DispatchOutcome::Attempted(apply())),
            rollback: Box::new(rollback),
        }
    }

    fn new_dispatch(
        apply: impl FnOnce() -> DispatchOutcome<()> + 'scope,
        rollback: impl FnOnce() -> Result<()> + 'scope,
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

fn execute_scene_property_write<T>(
    setter: impl FnOnce() -> Result<()>,
    readback: impl FnOnce() -> Result<T>,
) -> DispatchOutcome<T> {
    execute_scene_property_write_with_fence(setter, readback, dispatch_and_invalidate)
}

/// Runs `setter` through `fence`, which must invalidate evaluated-mesh reservations around it,
/// and reads the property back only after the fenced dispatch returned.
fn execute_scene_property_write_with_fence<T, Setter>(
    setter: Setter,
    readback: impl FnOnce() -> Result<T>,
    fence: impl FnOnce(Setter) -> DispatchOutcome<()>,
) -> DispatchOutcome<T>
where
    Setter: FnOnce() -> Result<()>,
{
    fence(setter).map_attempted(|result| result.and_then(|()| readback()))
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
            runner.non_restorable_dispatch_with_rollback(write.apply, write.rollback)?;
        }
        runner.non_restorable_step(final_readback)?;
        Ok(())
    })
}

/// Accepts a property readback equal to the value just written; otherwise names both values.
fn validate_property<T: Copy + PartialEq + Debug>(
    operation: &'static str,
    property: &'static str,
    expected: T,
    actual: T,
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

fn scene_camera_pointer<S: SceneMethods>(scene: &S, py: Python<'_>) -> Result<Option<usize>> {
    scene
        .camera(py)?
        .as_ref()
        .map(|camera| python_helpers::rna_pointer(camera.bind(py).as_any()))
        .transpose()
}

fn scene_world_pointer(scene: &Scene, py: Python<'_>) -> Result<Option<usize>> {
    optional_rna_pointer(&scene.bind(py).getattr(intern!(py, "world"))?)
}

fn clear_scene_world(py: Python<'_>, scene: &Scene) -> Result<()> {
    scene.set_world(py, None)?;
    validate_scene_clear("scene world rollback", scene_world_pointer(scene, py)?)
}

fn scene_compositor_pointer(scene: &Scene, py: Python<'_>) -> Result<Option<usize>> {
    optional_rna_pointer(
        &scene
            .bind(py)
            .getattr(intern!(py, "compositing_node_group"))?,
    )
}

/// Runs `bpy.ops.render.render(<flag>=True)` with `scene` overridden in the context.
fn render_scene(
    scene: &Scene,
    access: SessionAccess<'_, '_>,
    operation: &'static str,
    flag: &'static str,
) -> Result<()> {
    let py = access.checked_python()?;
    let overrides = PyDict::new(py);
    overrides.set_item(intern!(py, "scene"), scene.bind(py))?;
    let mut guard = TempOverride::try_new(access, &overrides)?;
    let primary = (|| {
        let kwargs = PyDict::new(py);
        kwargs.set_item(flag, true)?;
        bpy::ops_call(py, "render", "render", &kwargs).map(|_| ())
    })();
    finish_mutation_with_cleanup(operation, 1, primary, guard.close(access))
}

fn compositor_node_groups(py: Python<'_>) -> Result<Bound<'_, PyAny>> {
    Ok(py
        .import(intern!(py, "bpy"))?
        .getattr(intern!(py, "data"))?
        .getattr(intern!(py, "node_groups"))?)
}

/// Creates a compositor node tree in `node_groups` and registers removal of that exact tree.
fn create_compositor_tree<'scope, 'py: 'scope>(
    runner: &mut RollbackRunner<'scope>,
    py: Python<'py>,
    node_groups: Bound<'py, PyAny>,
    name: &str,
) -> Result<CompositorNodeTree> {
    // Preserve the actual object returned by Blender.  The requested name may be uniquified
    // (for example, to `name.001`), so rollback must never call `get(name)`.
    let created = runner.non_restorable_step(|| {
        Ok(node_groups.call_method1(
            intern!(py, "new"),
            (name, nodes::bl_idname::<CompositorNodeTree>()),
        )?)
    })?;
    let rollback_tree = created.clone().unbind();
    runner.register_rollback(move || {
        remove_datablock(py, &node_groups, rollback_tree.bind(py).as_any())
    });
    runner.non_restorable_step(|| Ok(created.extract()?))
}

/// Proves that `scene` now uses exactly `tree` as its compositor node group.
fn verify_compositor_assignment(
    py: Python<'_>,
    scene: &Scene,
    tree: &CompositorNodeTree,
) -> Result<()> {
    let actual_pointer = scene_compositor_pointer(scene, py)?;
    let expected_pointer = python_helpers::rna_pointer(tree.bind(py).as_any())?;
    validate_pointer_postcondition(
        "scene compositor assignment",
        expected_pointer,
        actual_pointer,
    )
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
use crate::runtime;
use crate::types::objects::mesh_geometry;
use crate::types::observation;
use crate::utils::transaction::DispatchOutcome;
pub use blr_sys::bpy::types::ImageFormatSettings_file_format;
use std::result;

/// Ergonomic extension methods for the generated [`Scene`] newtype.
///
/// Bring this trait into scope to drive the render pipeline, e.g. `use blr::types::SceneExt;`
/// then `scene.render_to_file(access, Path::new("/tmp/frame.png"))`.
pub trait SceneExt: Sized {
    /// Returns `bpy.context.scene`, or `None` when Blender has no current scene.
    ///
    /// This is the scene selected by the active Blender context; it is not a document-wide scene
    /// lookup. The returned generated handle has the same document-lifetime limits as raw RNA
    /// handles.
    ///
    /// # Errors
    ///
    /// Propagates the Python error if `bpy.context.scene` cannot be read or extracted as a
    /// [`Scene`].
    fn current(access: SessionAccess<'_, '_>) -> Result<Option<Scene>>
    where
        Self: SceneMethods,
    {
        bpy::context::scene(access.checked_python()?)
    }

    /// Returns this scene's active render camera, preserving Blender's unset state as `None`.
    ///
    /// # Errors
    ///
    /// Propagates the Python error if the `camera` property cannot be read or extracted as an
    /// [`Object`].
    fn active_camera(&self, access: SessionAccess<'_, '_>) -> Result<Option<Object>>
    where
        Self: SceneMethods,
    {
        Ok(self.camera(access.checked_python()?)?)
    }

    /// Assigns or clears this scene's active render camera.
    ///
    /// A provided object must have Blender object type `CAMERA`; this API intentionally does not
    /// require the camera to belong to this scene. The preflight type check is a hand-layer
    /// guarantee because Blender's RNA setter accepts non-camera objects. After dispatch, the
    /// setter is read back by exact RNA identity and evaluated-mesh reservations are invalidated.
    /// Setter/readback failures attempt to restore the exact previous camera (including `None`)
    /// and retain paired cleanup errors.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before mutation if `camera` is not of type `CAMERA`, and
    /// propagates Python errors from reading the current camera or either RNA identity. A failed
    /// setter or identity readback mismatch is reported as [`BlError::PartialMutation`] after the
    /// previous camera is restored, or as [`BlError::PrimaryAndCleanup`] if restoration also fails.
    fn set_active_camera(
        &self,
        access: SessionAccess<'_, '_>,
        camera: Option<&Object>,
    ) -> Result<()>
    where
        Self: SceneMethods,
    {
        use crate::types::objects::ObjectExt;

        if let Some(camera) = camera
            && camera.object_type(access)? != Object_type::Camera
        {
            return Err(BlError::ValueError(
                "scene active camera must be an object of type CAMERA".to_owned(),
            ));
        }

        let py = access.checked_python()?;
        let previous = self.camera(py)?;
        let previous_pointer = previous
            .as_ref()
            .map(|value| python_helpers::rna_pointer(value.bind(py).as_any()))
            .transpose()?;
        let expected_pointer = camera
            .map(|value| python_helpers::rna_pointer(value.bind(py).as_any()))
            .transpose()?;
        let apply_scene = self;
        let rollback_scene = self;
        execute_scene_property_writes(
            "set scene active camera",
            [ScenePropertyWrite::new_dispatch(
                move || {
                    execute_scene_property_write(
                        || Ok(apply_scene.set_camera(py, camera.map(|value| value.clone_ref(py)))?),
                        || {
                            let actual = scene_camera_pointer(apply_scene, py)?;
                            validate_property(
                                "set scene active camera",
                                "camera",
                                expected_pointer,
                                actual,
                            )
                        },
                    )
                },
                move || {
                    execute_scene_property_write(
                        || Ok(rollback_scene.set_camera(py, previous)?),
                        || {
                            let actual = scene_camera_pointer(rollback_scene, py)?;
                            validate_property(
                                "restore scene active camera",
                                "camera",
                                previous_pointer,
                                actual,
                            )
                        },
                    )
                    .into_result()
                },
            )],
        )
    }

    /// Returns this scene's assigned world, or `None` when it has no world.
    ///
    /// This lookup does not create a world. Python getter and extraction failures remain errors.
    ///
    /// # Errors
    ///
    /// Propagates the Python error if the `world` property cannot be read or extracted as a
    /// [`World`].
    fn try_world(&self, access: SessionAccess<'_, '_>) -> Result<Option<World>>
    where
        Self: SceneMethods,
    {
        Ok(self.world(access.checked_python()?)?)
    }

    /// Renders selected passes once and copies them into owned Rust buffers.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `options` requests no passes or a zero `max_pixels`, the
    /// scene is not the current context scene or has no active camera, the render settings are
    /// unsupported or exceed `max_pixels`, the scene changes during capture, or a decoded pass is
    /// malformed. Returns [`BlError::StaleDocument`] if no document is ready and
    /// [`BlError::IoError`] if the temporary directory cannot be created. Errors after the
    /// temporary passes, compositor and output path are installed are returned once they are
    /// restored; if restoration fails, the runtime is invalidated and the cleanup error is
    /// returned, paired with any primary error in [`BlError::PrimaryAndCleanup`].
    fn render_observation(
        &self,
        access: SessionAccess<'_, '_>,
        options: &RenderObservationOptions,
    ) -> Result<RenderObservation>;
    /// Sets the output path and renders the current frame to it (`render(write_still=True)`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before mutation if `filepath` is not valid UTF-8. A failure
    /// while setting the output path or rendering is reported as [`BlError::PartialMutation`]; the
    /// assigned path and any written file are not rolled back.
    fn render_to_file(&self, access: SessionAccess<'_, '_>, filepath: &Path) -> Result<()>;
    /// Renders the current frame to the already-configured output path (`render(write_still=True)`).
    ///
    /// # Errors
    ///
    /// Propagates the Python error if the context override cannot be built and the error from
    /// entering it. A failed render operator is returned after the override is closed; if closing
    /// also fails, [`BlError::PrimaryAndCleanup`] retains both errors. If the render succeeds but
    /// closing the override fails, that failure is reported as [`BlError::PartialMutation`].
    fn render_still(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Renders the full frame range to the configured output path (`render(animation=True)`).
    ///
    /// # Errors
    ///
    /// Propagates the Python error if the context override cannot be built and the error from
    /// entering it. A failed render operator is returned after the override is closed; if closing
    /// also fails, [`BlError::PrimaryAndCleanup`] retains both errors. If the render succeeds but
    /// closing the override fails, that failure is reported as [`BlError::PartialMutation`].
    fn render_animation(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Sets the render output filepath (`scene.render.filepath`) and verifies the exact readback.
    /// A setter error or readback mismatch is reported as [`BlError::PartialMutation`] because
    /// Blender may have changed the property before reporting the failure.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before mutation if `filepath` is not valid UTF-8, propagates
    /// the Python error if `scene.render` cannot be read, and reports a setter error or readback
    /// mismatch as [`BlError::PartialMutation`].
    fn set_render_filepath(&self, access: SessionAccess<'_, '_>, filepath: &Path) -> Result<()>;
    /// Sets the output resolution and forces 100% render scale
    /// (`resolution_x`, `resolution_y`, `resolution_percentage`).
    ///
    /// # Errors
    ///
    /// Propagates Python errors from reading `scene.render` or the previous resolution values
    /// before mutation. A failed setter or readback mismatch is reported as
    /// [`BlError::PartialMutation`] after the previous values are restored, or as
    /// [`BlError::PrimaryAndCleanup`] if restoration also fails.
    fn set_render_resolution(&self, access: SessionAccess<'_, '_>, x: u32, y: u32) -> Result<()>;
    /// Sets the render engine by identifier (e.g. `"BLENDER_EEVEE"`, `"CYCLES"`).
    ///
    /// Takes a string rather than the generated `RenderSettings_engine` enum because the engine
    /// property is populated dynamically at runtime — external engines register themselves — so
    /// the statically generated enum only carries the members known at schema-dump time.
    ///
    /// # Errors
    ///
    /// Propagates the Python error if `scene.render` cannot be read or Blender rejects `engine`,
    /// for example because no such render engine is registered.
    fn set_render_engine(&self, access: SessionAccess<'_, '_>, engine: &str) -> Result<()>;
    /// Sets the output image file format (`scene.render.image_settings.file_format`).
    ///
    /// # Errors
    ///
    /// Propagates the Python error if the render image settings cannot be read or Blender rejects
    /// `format` for this scene.
    fn set_render_format(
        &self,
        access: SessionAccess<'_, '_>,
        format: ImageFormatSettings_file_format,
    ) -> Result<()>;
    /// Toggles a transparent film background (`scene.render.film_transparent`); useful for
    /// capturing renders with an alpha channel (e.g. as segmentation masks).
    ///
    /// # Errors
    ///
    /// Propagates the Python error if `scene.render` cannot be read or the `film_transparent`
    /// setter fails.
    fn set_render_film_transparent(&self, access: SessionAccess<'_, '_>, value: bool)
    -> Result<()>;
    /// Sets the current frame and updates the dependency graph (`scene.frame_set`), so animated
    /// values are evaluated for that frame. Prefer this over writing `frame_current` directly,
    /// which does not re-evaluate the scene.
    ///
    /// # Errors
    ///
    /// Propagates the Python error if `scene.frame_set` fails. Evaluated-mesh reservations are
    /// invalidated before `frame_set` runs any frame-change handler and again after it returns,
    /// on success and on error.
    fn set_frame(&self, access: SessionAccess<'_, '_>, frame: i32) -> Result<()>;
    /// Sets the scene's playback/render frame range (`frame_start`, `frame_end`).
    /// Descending ranges are rejected before mutation; coupled setter effects are checked against
    /// the complete requested pair before success is returned.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before mutation if `start` exceeds `end`, and propagates
    /// Python errors from reading the previous range. A failed setter, or a per-field or final
    /// readback that differs from the requested pair, is reported as [`BlError::PartialMutation`]
    /// after the previous range is restored, or as [`BlError::PrimaryAndCleanup`] if restoration
    /// also fails.
    fn set_frame_range(&self, access: SessionAccess<'_, '_>, start: i32, end: i32) -> Result<()>;
    /// Returns the scene's [`World`], creating a new node-based one and assigning it if the scene
    /// has none (factory-empty scenes have no world). Useful before configuring the environment.
    ///
    /// To assign the scene's active (rendered) camera, use [`Self::set_active_camera`].
    ///
    /// # Errors
    ///
    /// Propagates Python errors from reading the current world or `bpy.data.worlds`. Once creation
    /// is dispatched, a failure to create, extract, enable nodes on (a world left without
    /// `use_nodes` is a [`BlError::ValueError`] source), assign or verify the new world is reported
    /// as [`BlError::PartialMutation`] after the scene's world is cleared and the new world
    /// removed, or as [`BlError::PrimaryAndCleanup`] if that cleanup fails.
    fn ensure_world(&self, access: SessionAccess<'_, '_>) -> Result<World>;
    /// Assigns `tree` as this scene's compositor node group (`scene.compositing_node_group`).
    /// In Blender 5.x the compositor is a node group; assigning one enables compositing without
    /// touching the deprecated `scene.use_nodes`.
    ///
    /// # Errors
    ///
    /// Propagates Python errors from reading the current compositor group or either RNA identity
    /// before mutation. A failed setter or identity readback mismatch is reported as
    /// [`BlError::PartialMutation`] after the previous group is restored, or as
    /// [`BlError::PrimaryAndCleanup`] if restoration also fails.
    fn set_compositor(
        &self,
        access: SessionAccess<'_, '_>,
        tree: &CompositorNodeTree,
    ) -> Result<()>;
    /// Returns this scene's compositor node group typed as a [`CompositorNodeTree`], or `None`
    /// if the scene has no compositor group assigned.
    ///
    /// # Errors
    ///
    /// Propagates the Python error if `compositing_node_group` cannot be read or the assigned group
    /// cannot be extracted as a [`CompositorNodeTree`].
    fn compositor(&self, access: SessionAccess<'_, '_>) -> Result<Option<CompositorNodeTree>>;
    /// Returns the scene's compositor node group (typed), creating and assigning a new
    /// `CompositorNodeTree` named `name` if the scene has none.
    ///
    /// # Errors
    ///
    /// Propagates Python errors from reading the current compositor group or
    /// `bpy.data.node_groups`. Once creation is dispatched, a failure to create, extract, assign or
    /// verify the new group is reported as [`BlError::PartialMutation`] after the scene's group is
    /// cleared and the new group removed, or as [`BlError::PrimaryAndCleanup`] if that cleanup
    /// fails.
    fn ensure_compositor(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
    ) -> Result<CompositorNodeTree>;
    /// Ensures the scene has a rigid-body world (creating one via `rigidbody.world_add` if
    /// absent) and returns it. Creation identity and typed extraction are validated inside the
    /// rollback boundary; a failed override cleanup after a successful creation is reported as
    /// [`BlError::PartialMutation`].
    ///
    /// # Errors
    ///
    /// Propagates Python errors from reading `rigidbody_world` (or extracting an existing world),
    /// building the context override, or entering it, before any operator runs. A failed
    /// `world_add`, a missing or unexpected world identity, or a failed extraction is reported as
    /// [`BlError::PartialMutation`] after a world this call created is removed; cleanup or
    /// override-close failures are paired with that error, and a close failure after a successful
    /// creation is itself reported as [`BlError::PartialMutation`].
    fn ensure_rigidbody_world(&self, access: SessionAccess<'_, '_>) -> Result<RigidBodyWorld>;
}

impl SceneExt for Scene {
    fn render_observation(
        &self,
        access: SessionAccess<'_, '_>,
        options: &RenderObservationOptions,
    ) -> Result<RenderObservation> {
        observation::capture_scene(self, access, options)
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
        render_scene(self, access, "render still", "write_still")
    }

    fn render_animation(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        render_scene(self, access, "render animation", "animation")
    }

    fn set_render_filepath(&self, access: SessionAccess<'_, '_>, filepath: &Path) -> Result<()> {
        let py = access.checked_python()?;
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
        let py = access.checked_python()?;
        let render = self.render(py)?;
        let previous_x = render.resolution_x(py)?;
        let previous_y = render.resolution_y(py)?;
        let previous_percentage = render.resolution_percentage(py)?;
        let render = &render;
        let requested_x = i64::from(x);
        let requested_y = i64::from(y);
        execute_scene_property_writes(
            "set render resolution",
            [
                ScenePropertyWrite::new(
                    move || {
                        render.set_resolution_x(py, requested_x)?;
                        validate_property(
                            "set render resolution",
                            "resolution_x",
                            requested_x,
                            render.resolution_x(py)?,
                        )
                    },
                    move || {
                        render.set_resolution_x(py, previous_x)?;
                        validate_property(
                            "restore render resolution",
                            "resolution_x",
                            previous_x,
                            render.resolution_x(py)?,
                        )
                    },
                ),
                ScenePropertyWrite::new(
                    move || {
                        render.set_resolution_y(py, requested_y)?;
                        validate_property(
                            "set render resolution",
                            "resolution_y",
                            requested_y,
                            render.resolution_y(py)?,
                        )
                    },
                    move || {
                        render.set_resolution_y(py, previous_y)?;
                        validate_property(
                            "restore render resolution",
                            "resolution_y",
                            previous_y,
                            render.resolution_y(py)?,
                        )
                    },
                ),
                ScenePropertyWrite::new(
                    move || {
                        render.set_resolution_percentage(py, 100)?;
                        validate_property(
                            "set render resolution",
                            "resolution_percentage",
                            100,
                            render.resolution_percentage(py)?,
                        )
                    },
                    move || {
                        render.set_resolution_percentage(py, previous_percentage)?;
                        validate_property(
                            "restore render resolution",
                            "resolution_percentage",
                            previous_percentage,
                            render.resolution_percentage(py)?,
                        )
                    },
                ),
            ],
        )
    }

    fn set_render_engine(&self, access: SessionAccess<'_, '_>, engine: &str) -> Result<()> {
        let py = access.checked_python()?;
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
        use blr_sys::bpy::types::ImageFormatSettingsMethods;

        let py = access.checked_python()?;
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
        let py = access.checked_python()?;
        self.render(py)?.set_film_transparent(py, value)?;
        Ok(())
    }

    fn set_frame(&self, access: SessionAccess<'_, '_>, frame: i32) -> Result<()> {
        let py = access.checked_python()?;
        // Bypass the generated `frame_set`: Blender 5.2 made `subframe` keyword-only, so the
        // generated 2-positional-arg call raises `TypeError`. Omitting it entirely lets Python
        // default it to `0.0` (the value this used to pass explicitly), so behavior is unchanged.
        let result = dispatch_and_invalidate(|| {
            self.bind(py)
                .call_method1(intern!(py, "frame_set"), (i64::from(frame),))
        })
        .into_result();
        python_helpers::finish_with_cleanup(result.map(|_| ()), access.ensure_live())
    }

    fn set_frame_range(&self, access: SessionAccess<'_, '_>, start: i32, end: i32) -> Result<()> {
        if start > end {
            return Err(BlError::ValueError(format!(
                "frame range start {start} must not exceed end {end}"
            )));
        }
        let py = access.checked_python()?;
        let previous_start = self.frame_start(py)?;
        let previous_end = self.frame_end(py)?;
        let requested_start = i64::from(start);
        let requested_end = i64::from(end);
        let start_write = ScenePropertyWrite::new(
            move || {
                self.set_frame_start(py, requested_start)?;
                validate_property(
                    "set frame range",
                    "frame_start",
                    requested_start,
                    self.frame_start(py)?,
                )
            },
            move || {
                self.set_frame_start(py, previous_start)?;
                validate_property(
                    "restore frame range",
                    "frame_start",
                    previous_start,
                    self.frame_start(py)?,
                )
            },
        );
        let end_write = ScenePropertyWrite::new(
            move || {
                self.set_frame_end(py, requested_end)?;
                validate_property(
                    "set frame range",
                    "frame_end",
                    requested_end,
                    self.frame_end(py)?,
                )
            },
            move || {
                self.set_frame_end(py, previous_end)?;
                validate_property(
                    "restore frame range",
                    "frame_end",
                    previous_end,
                    self.frame_end(py)?,
                )
            },
        );
        let writes = if requested_start > previous_end {
            [end_write, start_write]
        } else {
            [start_write, end_write]
        };
        execute_scene_property_writes_with_final_readback(
            "set frame range",
            writes,
            move || {
                validate_frame_range(
                    "set frame range",
                    requested_start,
                    requested_end,
                    self.frame_start(py)?,
                    self.frame_end(py)?,
                )
            },
            move || {
                validate_frame_range(
                    "restore frame range",
                    previous_start,
                    previous_end,
                    self.frame_start(py)?,
                    self.frame_end(py)?,
                )
            },
        )
    }

    fn ensure_world(&self, access: SessionAccess<'_, '_>) -> Result<World> {
        use blr_sys::bpy::types::WorldMethods;

        let py = access.checked_python()?;
        if let Some(existing) = self.try_world(access)? {
            return Ok(existing);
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
            runner.non_restorable_step(|| {
                let use_nodes = world.use_nodes(py)?;
                validate_world_use_nodes(use_nodes)
            })?;

            // The scene was known to have no world before creation.  Restore that exact state
            // before removing the newly-created datablock on every later failure.
            runner.register_rollback(move || clear_scene_world(py, self));
            runner.non_restorable_step(|| {
                self.set_world(py, Some(world.clone_ref(py)))?;
                Ok(())
            })?;
            runner.non_restorable_step(|| {
                let assigned = self.bind(py).getattr(intern!(py, "world"))?;
                let actual_pointer = if assigned.is_none() {
                    None
                } else {
                    Some(python_helpers::rna_pointer(assigned.as_any())?)
                };
                let expected_pointer = python_helpers::rna_pointer(world.bind(py).as_any())?;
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
        let py = access.checked_python()?;
        let tree: &NodeTree = tree.as_ref();
        let previous = self.compositing_node_group(py)?;
        let previous_pointer = previous
            .as_ref()
            .map(|value| python_helpers::rna_pointer(value.bind(py).as_any()))
            .transpose()?;
        let expected_pointer = python_helpers::rna_pointer(tree.bind(py).as_any())?;
        execute_scene_property_writes(
            "set scene compositor",
            [ScenePropertyWrite::new(
                move || {
                    self.set_compositing_node_group(py, Some(tree.clone_ref(py)))?;
                    let actual = scene_compositor_pointer(self, py)?;
                    validate_property(
                        "set scene compositor",
                        "compositing_node_group",
                        Some(expected_pointer),
                        actual,
                    )
                },
                move || {
                    self.set_compositing_node_group(py, previous)?;
                    let actual = scene_compositor_pointer(self, py)?;
                    validate_property(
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
        let py = access.checked_python()?;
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
        let py = access.checked_python()?;
        let node_groups = compositor_node_groups(py)?;

        transaction::run("ensure scene compositor", |runner| {
            let tree = create_compositor_tree(runner, py, node_groups, name)?;

            // Creation was performed while the scene had no compositor group.  Restore that
            // pre-state before removing the exact new node tree during rollback.
            runner.register_rollback(move || clear_scene_compositor(py, self));
            runner.non_restorable_step(|| {
                let tree: &NodeTree = tree.as_ref();
                self.set_compositing_node_group(py, Some(tree.clone_ref(py)))?;
                Ok(())
            })?;
            runner.non_restorable_step(|| verify_compositor_assignment(py, self, &tree))?;
            Ok(tree)
        })
    }

    fn ensure_rigidbody_world(&self, access: SessionAccess<'_, '_>) -> Result<RigidBodyWorld> {
        let py = access.checked_python()?;
        let scene = self.bind(py);
        if rigidbody_world_pointer(self, py)?.is_none() {
            let overrides = PyDict::new(py);
            overrides.set_item(intern!(py, "scene"), self.bind(py))?;
            let mut guard = TempOverride::try_new(access, &overrides)?;
            let primary: Result<RigidBodyWorld> = transaction::run(
                "ensure rigid-body world",
                |runner| {
                    let operator = mesh_geometry::fenced_outcome(|| {
                        bpy::ops_call(py, "rigidbody", "world_add", &PyDict::new(py)).map(|_| ())
                    });
                    let operator = match operator {
                        DispatchOutcome::Blocked(error) => return Err(error),
                        DispatchOutcome::Attempted(result) => result,
                    };
                    if let Err(liveness) = runtime::ensure_live_if_initialized() {
                        let source = match operator {
                            Ok(()) => liveness,
                            Err(primary) => with_secondary(primary, liveness),
                        };
                        return Err(partial("ensure rigid-body world", 0, source));
                    }
                    let current = scene.getattr(intern!(py, "rigidbody_world"));
                    let after = match &current {
                        Ok(current) if current.is_none() => Ok(None),
                        Ok(current) => python_helpers::rna_pointer(current.as_any()).map(Some),
                        Err(error) => Err(BlError::PyError(error.clone_ref(py))),
                    };
                    let created_pointer =
                        classify_rigidbody_world_add(operator, after, |pointer| {
                            remove_rigidbody_world(py, self, pointer)
                        })?;
                    let created = current?;
                    runner.register_rollback(move || {
                        remove_rigidbody_world(py, self, created_pointer)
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
    use std::cell::RefCell;
    use std::rc::Rc;

    #[expect(
        clippy::struct_excessive_bools,
        reason = "fake scene state mirrors independent Blender flags and injected faults"
    )]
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
        state: &RefCell<FakeSceneState>,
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
            BlError::BuilderUninitializedFieldError(_)
            | BlError::DependencyError(_)
            | BlError::IoError(_)
            | BlError::PyError(_)
            | BlError::TypeError(_)
            | BlError::ResourceClosed { .. }
            | BlError::WrongOwner { .. }
            | BlError::StaleDocument { .. }
            | BlError::PrimaryAndValidation { .. }
            | BlError::OperatorOutcome(_)
            | BlError::OperatorAdapter(_)
            | BlError::ValueError(_) => false,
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
                validate_property(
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
                validate_property(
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
        assert!(
            has_partial(&error),
            "property write failure must be partial"
        );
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
        assert!(has_partial(&error), "no-op property setter must be partial");
        assert_eq!(state.borrow().values, [640, 480, 50]);
    }

    #[test]
    fn scene_property_restore_failure_preserves_the_primary_and_residual_value() {
        let (result, state) = fake_scene_property_plan(Some(1), None, Some(0), false);
        let error = result.expect_err("a failed scene property restore must fail");
        assert!(
            has_partial(&error),
            "property restore failure must be partial"
        );
        assert!(
            matches!(error, BlError::PrimaryAndCleanup { .. }),
            "restore failure must preserve both errors"
        );
        assert_eq!(state.borrow().values, [1920, 480, 50]);
    }

    #[derive(Debug, Default)]
    struct FakeSceneCamera {
        identity: Option<usize>,
        applied_identity: Option<usize>,
        fail_after_write: bool,
        fail_restore: bool,
        reservation_live: bool,
        dispatches: usize,
        invalidations: usize,
    }

    fn fake_camera_fence(
        state: &RefCell<FakeSceneCamera>,
        setter: impl FnOnce() -> Result<()>,
    ) -> DispatchOutcome<()> {
        state.borrow_mut().reservation_live = false;
        let result = setter();
        let mut state = state.borrow_mut();
        state.invalidations += 1;
        state.reservation_live = false;
        DispatchOutcome::Attempted(result)
    }

    fn fake_camera_readback(
        state: &RefCell<FakeSceneCamera>,
        expected: Option<usize>,
    ) -> Result<()> {
        let state = state.borrow();
        if state.reservation_live || state.invalidations != state.dispatches {
            return Err(BlError::ValueError(
                "evaluated reservation remained live at camera readback".to_owned(),
            ));
        }
        validate_property(
            "fake scene active camera",
            "camera",
            expected,
            state.identity,
        )
    }

    fn fake_scene_camera_write(
        state: &Rc<RefCell<FakeSceneCamera>>,
        expected: Option<usize>,
        previous: Option<usize>,
    ) -> ScenePropertyWrite<'static> {
        let apply_state = Rc::clone(state);
        let restore_state = Rc::clone(state);
        ScenePropertyWrite::new_dispatch(
            move || {
                let setter_state = Rc::clone(&apply_state);
                let invalidate_state = Rc::clone(&apply_state);
                let readback_state = Rc::clone(&apply_state);
                execute_scene_property_write_with_fence(
                    move || {
                        let mut state = setter_state.borrow_mut();
                        state.dispatches += 1;
                        state.identity = state.applied_identity;
                        if state.fail_after_write {
                            return Err(BlError::ValueError(
                                "fake camera setter failed after assignment".to_owned(),
                            ));
                        }
                        Ok(())
                    },
                    move || fake_camera_readback(&readback_state, expected),
                    move |setter| fake_camera_fence(&invalidate_state, setter),
                )
            },
            move || {
                let setter_state = Rc::clone(&restore_state);
                let invalidate_state = Rc::clone(&restore_state);
                let readback_state = Rc::clone(&restore_state);
                execute_scene_property_write_with_fence(
                    move || {
                        let mut state = setter_state.borrow_mut();
                        state.dispatches += 1;
                        if state.fail_restore {
                            return Err(BlError::ValueError(
                                "fake camera restore failed".to_owned(),
                            ));
                        }
                        state.identity = previous;
                        Ok(())
                    },
                    move || fake_camera_readback(&readback_state, previous),
                    move |setter| fake_camera_fence(&invalidate_state, setter),
                )
                .into_result()
            },
        )
    }

    #[test]
    fn scene_camera_reservation_is_invalidated_before_success_readback() {
        let state = Rc::new(RefCell::new(FakeSceneCamera {
            identity: Some(11),
            applied_identity: Some(22),
            reservation_live: true,
            ..FakeSceneCamera::default()
        }));
        let result = execute_scene_property_writes(
            "fake scene active camera",
            [fake_scene_camera_write(&state, Some(22), Some(11))],
        );
        assert!(
            result.is_ok(),
            "readback must see cache invalidation after setter dispatch: {result:?}"
        );
        assert!(
            !state.borrow().reservation_live,
            "setter dispatch must invalidate reservations"
        );
        assert_eq!(
            state.borrow().invalidations,
            1,
            "setter dispatch must invalidate once"
        );
    }

    #[test]
    fn scene_camera_after_write_failure_restores_the_exact_previous_identity() {
        let state = Rc::new(RefCell::new(FakeSceneCamera {
            identity: Some(11),
            applied_identity: Some(22),
            fail_after_write: true,
            ..FakeSceneCamera::default()
        }));
        let result = execute_scene_property_writes(
            "fake scene active camera",
            [fake_scene_camera_write(&state, Some(22), Some(11))],
        );
        let error = result.expect_err("the setter failure after assignment must fail");
        assert!(has_partial(&error), "camera setter failure must be partial");
        assert_eq!(
            state.borrow().identity,
            Some(11),
            "camera rollback must restore the prior identity"
        );
        assert_eq!(
            state.borrow().dispatches,
            2,
            "camera failure must dispatch setter and rollback"
        );
        assert_eq!(
            state.borrow().invalidations,
            2,
            "camera failure must invalidate both dispatches"
        );
    }

    #[test]
    fn scene_camera_noop_or_wrong_identity_readback_restores_the_previous_camera() {
        for applied_identity in [Some(11), Some(33)] {
            let state = Rc::new(RefCell::new(FakeSceneCamera {
                identity: Some(11),
                applied_identity,
                ..FakeSceneCamera::default()
            }));
            let result = execute_scene_property_writes(
                "fake scene active camera",
                [fake_scene_camera_write(&state, Some(22), Some(11))],
            );
            let error = result.expect_err("incorrect camera identity must fail readback");
            assert!(has_partial(&error), "wrong camera readback must be partial");
            assert_eq!(
                state.borrow().identity,
                Some(11),
                "camera rollback must restore the prior identity"
            );
            assert_eq!(
                state.borrow().dispatches,
                2,
                "camera readback failure must dispatch rollback"
            );
            assert_eq!(
                state.borrow().invalidations,
                2,
                "camera rollback dispatch must invalidate reservations"
            );
        }
    }

    #[test]
    fn scene_camera_restore_failure_pairs_errors_and_keeps_residual_identity() {
        let state = Rc::new(RefCell::new(FakeSceneCamera {
            identity: Some(11),
            applied_identity: Some(22),
            fail_after_write: true,
            fail_restore: true,
            ..FakeSceneCamera::default()
        }));
        let result = execute_scene_property_writes(
            "fake scene active camera",
            [fake_scene_camera_write(&state, Some(22), Some(11))],
        );
        let error = result.expect_err("the injected setter failure must fail");
        assert!(
            matches!(&error, BlError::PrimaryAndCleanup { .. }),
            "camera restore failure must pair errors"
        );
        assert!(
            has_partial(&error),
            "camera restore failure must be partial"
        );
        assert_eq!(
            state.borrow().identity,
            Some(22),
            "failed rollback must retain the residual identity"
        );
        assert_eq!(
            state.borrow().dispatches,
            2,
            "camera restore failure must dispatch rollback"
        );
        assert_eq!(
            state.borrow().invalidations,
            2,
            "camera restore failure must invalidate both dispatches"
        );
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
    fn property_readback_accepts_equal_values_and_names_both_on_mismatch() {
        assert!(
            validate_property("frame state", "frame_current", 4, 4).is_ok(),
            "an equal integer readback must pass"
        );
        assert!(
            validate_property("compositor", "node group", Some(9), Some(9)).is_ok(),
            "an equal pointer readback must pass"
        );
        let cases = [
            (
                validate_property("frame state", "frame_current", 4, 5),
                "frame state frame_current readback mismatch: expected 4, got 5",
            ),
            (
                validate_property("compositor", "node group", Some(9), None),
                "compositor node group readback mismatch: expected Some(9), got None",
            ),
        ];
        for (result, expected) in cases {
            let error = result.expect_err("a differing readback must fail");
            assert!(
                matches!(&error, BlError::ValueError(message) if message == expected),
                "readback mismatch must report `{expected}`, got {error:?}"
            );
        }
    }

    #[test]
    fn pointer_postcondition_accepts_only_the_created_identity() {
        assert!(
            validate_pointer_postcondition("scene world", 7, Some(7)).is_ok(),
            "created world identity must pass postcondition"
        );
        for actual in [None, Some(3), Some(8)] {
            let error = validate_pointer_postcondition("scene world", 7, actual)
                .expect_err("missing or foreign identity must fail");
            assert!(
                matches!(error, BlError::ValueError(message) if message.contains("scene world")),
                "pointer postcondition must reject a missing or foreign identity"
            );
        }
    }

    #[test]
    fn datablock_removal_requires_exact_identity_and_no_collateral_delta() {
        assert!(
            validate_removed_datablock("world", 22, &[11, 22], &[11]).is_ok(),
            "exact datablock removal must pass"
        );
        for after in [vec![11, 22], vec![22], vec![11, 33]] {
            let error = validate_removed_datablock("world", 22, &[11, 22], &after)
                .expect_err("a no-op or collateral removal must fail");
            assert!(
                error.to_string().contains("collection identity/order"),
                "datablock removal must reject no-op and collateral changes"
            );
        }
        let error = validate_removed_datablock("world", 22, &[11], &[])
            .expect_err("a foreign identity must not be removed");
        assert!(
            error.to_string().contains("absent before removal"),
            "datablock removal must reject an absent target"
        );
    }

    #[test]
    fn scene_clear_readback_rejects_a_noop_setter() {
        assert!(
            validate_scene_clear("scene world rollback", None).is_ok(),
            "cleared scene world must pass readback"
        );
        let error = validate_scene_clear("scene world rollback", Some(22))
            .expect_err("a no-op scene clear must fail readback");
        assert!(
            error.to_string().contains("did not clear"),
            "scene clear readback must reject a retained world"
        );
    }

    #[test]
    fn world_postcondition_requires_node_mode() {
        assert!(
            validate_world_use_nodes(true).is_ok(),
            "world node mode must pass when enabled"
        );
        let error = validate_world_use_nodes(false).expect_err("disabled nodes must fail");
        assert!(
            matches!(error, BlError::ValueError(message) if message.contains("use_nodes")),
            "world postcondition must reject disabled nodes"
        );
    }

    #[test]
    fn rigidbody_world_add_classifier_reports_every_dispatched_failure_structurally() {
        let error = classify_rigidbody_world_add(
            Err(BlError::ValueError("world_add failed".to_owned())),
            Ok(None),
            |_| panic!("no visible world has no cleanup identity"),
        )
        .expect_err("failed world_add without visible world must fail");
        assert!(
            has_partial(&error),
            "world_add failure without visible world must be partial"
        );

        let state = Rc::new(RefCell::new(Some(41_usize)));
        let cleanup_state = Rc::clone(&state);
        let error = classify_rigidbody_world_add(
            Err(BlError::ValueError("world_add failed".to_owned())),
            Ok(Some(41)),
            move |pointer| {
                assert_eq!(
                    pointer, 41,
                    "world cleanup must receive the created identity"
                );
                *cleanup_state.borrow_mut() = None;
                Ok(())
            },
        )
        .expect_err("failed world_add with visible world must fail");
        assert!(
            has_partial(&error),
            "world_add cleanup success must retain partial failure"
        );
        assert_eq!(
            *state.borrow(),
            None,
            "world_add cleanup must remove the created world"
        );

        let state = Rc::new(RefCell::new(Some(42_usize)));
        let cleanup_state = Rc::clone(&state);
        let error = classify_rigidbody_world_add(
            Err(BlError::ValueError("world_add failed".to_owned())),
            Ok(Some(42)),
            move |pointer| {
                assert_eq!(
                    pointer, 42,
                    "world cleanup must receive the created identity"
                );
                assert_eq!(
                    *cleanup_state.borrow(),
                    Some(42),
                    "failed cleanup must retain the created world"
                );
                Err(BlError::ValueError("world_remove failed".to_owned()))
            },
        )
        .expect_err("cleanup failure must preserve both structural errors");
        assert!(has_partial(&error), "world cleanup failure must be partial");
        assert!(
            matches!(error, BlError::PrimaryAndCleanup { .. }),
            "world cleanup failure must pair errors"
        );
        assert_eq!(
            *state.borrow(),
            Some(42),
            "failed world cleanup must retain the world"
        );

        let error = classify_rigidbody_world_add(Ok(()), Ok(None), |_| {
            panic!("successful world_add without a world has no cleanup identity")
        })
        .expect_err("successful world_add without visible world must fail");
        assert!(
            has_partial(&error),
            "successful world_add without visible world must be partial"
        );

        assert_eq!(
            classify_rigidbody_world_add(Ok(()), Ok(Some(43)), |_| Ok(())).expect("world identity"),
            43,
            "successful world_add must return the created identity"
        );
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one case matrix reads clearest in sequence; each case carries its own context string"
    )]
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
                    assert!(
                        !state.world,
                        "extract failure must remove the created world"
                    );
                    assert!(
                        !state.use_nodes,
                        "extract failure must leave node mode disabled"
                    );
                }
                2 => {
                    assert_eq!(
                        state.events,
                        ["create", "extract", "use_nodes", "remove_world"]
                    );
                    assert!(
                        !state.world,
                        "use_nodes failure must remove the created world"
                    );
                    assert!(!state.use_nodes, "use_nodes failure must restore node mode");
                    assert!(
                        !state.assigned,
                        "use_nodes failure must leave the scene unassigned"
                    );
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
                    assert!(
                        !state.world,
                        "node validation failure must remove the created world"
                    );
                    assert!(
                        !state.use_nodes,
                        "node validation failure must restore node mode"
                    );
                    assert!(
                        !state.assigned,
                        "node validation failure must leave the scene unassigned"
                    );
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
                    assert!(
                        !state.world,
                        "assignment failure must remove the created world"
                    );
                    assert!(
                        !state.use_nodes,
                        "assignment failure must restore node mode"
                    );
                    assert!(!state.assigned, "assignment failure must clear the scene");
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
                    assert!(
                        !state.world,
                        "postcondition failure must remove the created world"
                    );
                    assert!(
                        !state.use_nodes,
                        "postcondition failure must restore node mode"
                    );
                    assert!(
                        !state.assigned,
                        "postcondition failure must clear the scene"
                    );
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
        assert!(
            matches!(error, BlError::PrimaryAndCleanup { .. }),
            "scene clear failure must pair errors"
        );
        assert!(has_partial(&error), "scene clear failure must be partial");
        assert!(
            state.borrow().assigned,
            "failed scene clear must retain the assignment"
        );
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
        assert!(
            matches!(error, BlError::PrimaryAndCleanup { .. }),
            "no-op scene clear must pair errors"
        );
        assert!(
            state.borrow().assigned,
            "no-op scene clear must retain the assignment"
        );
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
        state: &RefCell<FakeRigidBodyState>,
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
        assert!(
            has_partial(&error),
            "rigid-body cleanup failure must be partial"
        );
        assert!(
            matches!(error, BlError::PrimaryAndCleanup { .. }),
            "rigid-body cleanup failure must pair errors"
        );
        assert_eq!(
            state.borrow().world,
            Some(41),
            "failed rigid-body cleanup must retain the world"
        );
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
        assert!(
            matches!(
                error,
                BlError::PartialMutation {
                    operation: "ensure rigid-body world",
                    completed_steps: 2,
                    source,
                } if matches!(&*source, BlError::ValueError(message) if message == "override exit failed")
            ),
            "override cleanup failure after mutation must be partial"
        );
    }

    #[expect(
        clippy::struct_excessive_bools,
        reason = "each flag injects one independent compositor cleanup fault"
    )]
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
        fake_compositor_plan_with_cleanup(fail_at, &CompositorCleanupFaults::default())
    }

    #[expect(
        clippy::struct_excessive_bools,
        reason = "each flag injects one independent compositor cleanup fault"
    )]
    #[derive(Default)]
    struct CompositorCleanupFaults {
        fail_clear: bool,
        noop_clear: bool,
        noop_remove: bool,
        collateral_remove: bool,
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the fake compositor plan mirrors every production step and cleanup in order"
    )]
    fn fake_compositor_plan_with_cleanup(
        fail_at: usize,
        faults: &CompositorCleanupFaults,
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
                &CompositorCleanupFaults {
                    noop_remove,
                    collateral_remove,
                    ..CompositorCleanupFaults::default()
                },
            );
            let error = result.expect_err("injected post-assignment failure must fail");
            assert!(
                has_partial(&error),
                "compositor cleanup failure must be partial"
            );
            assert!(
                matches!(error, BlError::PrimaryAndCleanup { .. }),
                "compositor cleanup failure must pair errors"
            );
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
                &CompositorCleanupFaults {
                    fail_clear,
                    noop_clear,
                    ..CompositorCleanupFaults::default()
                },
            );
            let error = result.expect_err("injected assignment failure must fail");
            assert!(
                has_partial(&error),
                "compositor clear failure must be partial"
            );
            assert!(
                matches!(error, BlError::PrimaryAndCleanup { .. }),
                "compositor clear failure must pair errors"
            );
            assert_eq!(state.borrow().assigned, Some(22));
            assert_eq!(state.borrow().datablocks, [(11, "Comp".to_owned())]);
        }
    }
}
