//! Owned render observations: the selected passes of one render, copied out of Blender into
//! bounded buffers.

use super::exr;

use super::exr::Pass;
use crate::error::BlError;
use crate::result::Result;
use crate::runtime;
use crate::runtime::SessionAccess;
use crate::types::{CameraCalibration, Object, Scene, SceneExt, ViewLayerPasses};
use crate::utils::python_helpers;
use blr_sys::PyObjectBase;
use blr_sys::bpy::types::{NodeTree, SceneMethods, ViewLayer, ViewLayerMethods};
use pyo3::types::{PyAny, PyAnyMethods, PyDict, PyDictMethods};
use pyo3::{Bound, Python, intern};
use std::ffi::CString;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

const DEFAULT_MAX_PIXELS: usize = 4_194_304;

/// Selects the render passes copied into an owned [`RenderObservation`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "public options mirror independent per-pass toggles that may be combined freely"
)]
pub struct ObservationPasses {
    /// Scene-linear premultiplied RGBA.
    pub color: bool,
    /// Positive camera-axis distance in scene units.
    pub depth: bool,
    /// World-space XYZ surface normal.
    pub normal: bool,
    /// Exact object `pass_index` values.
    pub object_index: bool,
}

impl Default for ObservationPasses {
    fn default() -> Self {
        Self {
            color: true,
            depth: false,
            normal: false,
            object_index: false,
        }
    }
}

impl ObservationPasses {
    fn any(self) -> bool {
        self.color || self.depth || self.normal || self.object_index
    }

    fn requested(self) -> impl Iterator<Item = Pass> {
        [
            (self.color, Pass::Color),
            (self.depth, Pass::Depth),
            (self.normal, Pass::Normal),
            (self.object_index, Pass::ObjectIndex),
        ]
        .into_iter()
        .filter_map(|(enabled, pass)| enabled.then_some(pass))
    }
}

/// Bounds temporary render buffers while preserving color-only defaults.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderObservationOptions {
    /// Requested passes. At least one must be selected.
    pub passes: ObservationPasses,
    /// Maximum decoded pixels across each returned pass (not the sum of channels).
    pub max_pixels: usize,
}

impl Default for RenderObservationOptions {
    fn default() -> Self {
        Self {
            passes: ObservationPasses::default(),
            max_pixels: DEFAULT_MAX_PIXELS,
        }
    }
}

/// Owned descriptive mapping from a Blender object index to scene object names and types.
///
/// Duplicate values and index zero are retained. This is not a stable or per-instance identity.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ObjectIndexMappingEntry {
    /// Object `pass_index` value.
    pub index: u32,
    /// Blender object name at capture time.
    pub object_name: String,
    /// Blender object type identifier at capture time.
    pub object_type: String,
}

/// Owned render settings that give meaning to an observation.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ObservationRenderSettings {
    /// Active render engine identifier.
    pub engine: String,
    /// Cycles device selected for this capture.
    pub device: String,
    /// Cycles sample count.
    pub samples: u32,
    /// Cycles seed.
    pub seed: i32,
    /// Whether Cycles denoising was enabled.
    pub denoising: bool,
    /// Film transparency setting.
    pub film_transparent: bool,
    /// Display view transform. Returned color remains scene-linear and is not display transformed.
    pub view_transform: String,
    /// Render resolution before percentage scaling.
    pub resolution: [u32; 2],
    /// Render percentage.
    pub resolution_percentage: u32,
    /// Pixel aspect X/Y.
    pub pixel_aspect: [f64; 2],
}

/// Complete owned data from one render of one evaluated scene and frame.
///
/// The camera calibration and descriptive object mapping refer to the scene state used for the
/// captured passes. Capture rechecks scene object identity, name, type, and `pass_index` after
/// rendering and fails if those values no longer match.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct RenderObservation {
    /// Camera calibration for the exact rendered dimensions and frame.
    pub camera: CameraCalibration,
    /// Scene-linear premultiplied RGBA in top-origin row-major order.
    pub color: Option<Vec<[f32; 4]>>,
    /// Positive camera-axis distance in scene units; no-hit pixels use `1e10`.
    pub depth: Option<Vec<f32>>,
    /// World-space XYZ normals; background pixels are zero.
    pub normals: Option<Vec<[f32; 3]>>,
    /// Exact nonnegative object pass indices; zero is ambiguous background/unassigned.
    pub object_indices: Option<Vec<u32>>,
    /// Owned scene-object mapping, including duplicate and zero indices.
    pub object_index_mapping: Vec<ObjectIndexMappingEntry>,
    /// Owned settings observed for the render.
    pub render_settings: ObservationRenderSettings,
}

#[derive(Clone)]
struct SceneSnapshot {
    epoch: u64,
    scene: usize,
    camera: Option<usize>,
    objects: Vec<ObjectIndexSnapshot>,
    frame: i32,
    subframe: f64,
    filepath: String,
    use_compositing: bool,
    render_settings: ObservationRenderSettings,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ObjectIndexSnapshot {
    identity: usize,
    mapping: ObjectIndexMappingEntry,
}

#[derive(Clone, Debug, PartialEq)]
struct ValidatedRenderSettings {
    dimensions: [u32; 2],
    settings: ObservationRenderSettings,
}

/// Validated camera, render settings, and scene references staged before capture.
struct ObservationPreflight<'py> {
    /// Active camera handle for the scene.
    camera_handle: Object,
    /// Calibrated camera model for the active camera.
    camera: CameraCalibration,
    /// Blender `scene.render` RNA object.
    render: Bound<'py, PyAny>,
    /// Owned render settings captured after calibration.
    settings: ObservationRenderSettings,
}

/// Frame and subframe numbers read from a Blender scene.
struct SceneFrameState {
    /// Current integer frame (`frame_current`).
    frame: i32,
    /// Current subframe (`frame_subframe`).
    subframe: f64,
}

/// Output filepath and compositing toggle read from `scene.render`.
struct RenderOutputState {
    /// Original `render.filepath`.
    filepath: String,
    /// Original `render.use_compositing`.
    use_compositing: bool,
}

/// Saved scene, view-layer, and compositor state restored after capture.
struct ObservationState {
    /// Snapshot of scene identity, camera, objects, frame, and render settings.
    snapshot: SceneSnapshot,
    /// Descriptive object-index mapping captured before rendering.
    mapping: Vec<ObjectIndexMappingEntry>,
    /// Active view layer whose observation pass flags are modified.
    layer: ViewLayer,
    /// Original view-layer observation pass flags.
    original_passes: ViewLayerPasses,
    /// Original scene compositor node group handle, if any.
    original_group: Option<NodeTree>,
    /// RNA pointer of `original_group`, if any.
    original_group_pointer: Option<usize>,
    /// Temporary directory holding rendered EXR pass files.
    temp_dir: TempDir,
}

/// Verifies that `scene_value` is the active `bpy.context.scene`.
fn ensure_current_context_scene(py: Python<'_>, scene_value: &Bound<'_, PyAny>) -> Result<()> {
    let current_scene = py
        .import(intern!(py, "bpy"))?
        .getattr(intern!(py, "context"))?
        .getattr(intern!(py, "scene"))?;
    if python_helpers::rna_pointer(&current_scene)? != python_helpers::rna_pointer(scene_value)? {
        return Err(BlError::ValueError(
            "render observation requires the current context scene".to_owned(),
        ));
    }
    Ok(())
}

/// Validates render/cycles settings before and after calibrating the active camera.
fn validate_calibrated_render_settings(
    py: Python<'_>,
    access: SessionAccess<'_, '_>,
    scene: &Scene,
    camera_handle: &Object,
    render: &Bound<'_, PyAny>,
    cycles: &Bound<'_, PyAny>,
    max_pixels: usize,
) -> Result<(CameraCalibration, ObservationRenderSettings)> {
    let preflight_settings = validate_and_snapshot_settings(py, render, cycles, max_pixels)?;
    let camera = CameraCalibration::from_object(access, camera_handle, scene)?;
    let validated_settings = validate_and_snapshot_settings(py, render, cycles, max_pixels)?;
    if validated_settings != preflight_settings {
        return Err(BlError::ValueError(
            "render settings changed during camera calibration synchronization".to_owned(),
        ));
    }
    if validated_settings.dimensions != [camera.width, camera.height] {
        return Err(BlError::ValueError(
            "camera calibration dimensions changed during render settings validation".to_owned(),
        ));
    }
    Ok((camera, validated_settings.settings))
}

/// Validates active camera, render settings, and camera calibration before snapshotting state.
fn preflight_observation_capture<'py>(
    py: Python<'py>,
    access: SessionAccess<'_, '_>,
    scene: &Scene,
    scene_value: &Bound<'py, PyAny>,
    options: &RenderObservationOptions,
) -> Result<ObservationPreflight<'py>> {
    let camera_handle = scene.camera(py)?.ok_or_else(|| {
        BlError::ValueError("render observation requires an active scene camera".to_owned())
    })?;
    let render = scene_value.getattr(intern!(py, "render"))?;
    let cycles = scene_value.getattr(intern!(py, "cycles"))?;
    let (camera, settings) = validate_calibrated_render_settings(
        py,
        access,
        scene,
        &camera_handle,
        &render,
        &cycles,
        options.max_pixels,
    )?;
    Ok(ObservationPreflight {
        camera_handle,
        camera,
        render,
        settings,
    })
}

/// Reads the scene's current integer frame and subframe.
fn read_scene_frame_state(
    py: Python<'_>,
    scene_value: &Bound<'_, PyAny>,
) -> Result<SceneFrameState> {
    Ok(SceneFrameState {
        frame: scene_value
            .getattr(intern!(py, "frame_current"))?
            .extract()?,
        subframe: scene_value
            .getattr(intern!(py, "frame_subframe"))?
            .extract()?,
    })
}

/// Reads `render.filepath` and `render.use_compositing`.
fn read_render_output_state(
    py: Python<'_>,
    render: &Bound<'_, PyAny>,
) -> Result<RenderOutputState> {
    Ok(RenderOutputState {
        filepath: render.getattr(intern!(py, "filepath"))?.extract()?,
        use_compositing: render.getattr(intern!(py, "use_compositing"))?.extract()?,
    })
}

/// Captures the pre-render scene snapshot and descriptive object-index mapping.
fn build_scene_snapshot(
    py: Python<'_>,
    scene_value: &Bound<'_, PyAny>,
    preflight: &ObservationPreflight<'_>,
    epoch: u64,
) -> Result<(SceneSnapshot, Vec<ObjectIndexMappingEntry>)> {
    let objects = collect_object_index_snapshot(py, scene_value)?;
    let mapping: Vec<ObjectIndexMappingEntry> = objects
        .iter()
        .map(|object| object.mapping.clone())
        .collect();
    // Identity pointers are read before the frame and output properties, so an identity failure
    // stays the primary error and the properties are sampled last.
    let scene_pointer = python_helpers::rna_pointer(scene_value)?;
    let camera_pointer = python_helpers::rna_pointer(preflight.camera_handle.bind(py).as_any())?;
    let frame_state = read_scene_frame_state(py, scene_value)?;
    let render_state = read_render_output_state(py, &preflight.render)?;
    let snapshot = SceneSnapshot {
        epoch,
        scene: scene_pointer,
        camera: Some(camera_pointer),
        objects,
        frame: frame_state.frame,
        subframe: frame_state.subframe,
        filepath: render_state.filepath,
        use_compositing: render_state.use_compositing,
        render_settings: preflight.settings.clone(),
    };
    Ok((snapshot, mapping))
}

/// Reads `bpy.context.view_layer` as a typed [`ViewLayer`].
fn context_view_layer(py: Python<'_>) -> Result<ViewLayer> {
    let view_layer = py
        .import(intern!(py, "bpy"))?
        .getattr(intern!(py, "context"))?
        .getattr(intern!(py, "view_layer"))?;
    Ok(view_layer.extract::<ViewLayer>()?)
}

/// Captures the current observation pass toggles on `layer`.
fn read_view_layer_passes(py: Python<'_>, layer: &ViewLayer) -> Result<ViewLayerPasses> {
    Ok(ViewLayerPasses {
        depth: layer.use_pass_z(py)?,
        normal: layer.use_pass_normal(py)?,
        object_index: layer.use_pass_object_index(py)?,
    })
}

/// Captures the scene's original compositor node group, its RNA pointer, and a fresh tempdir.
fn capture_compositor_and_tempdir(
    py: Python<'_>,
    scene: &Scene,
) -> Result<(Option<NodeTree>, Option<usize>, TempDir)> {
    let original_group = scene.compositing_node_group(py)?;
    let original_group_pointer = original_group
        .as_ref()
        .map(|v| python_helpers::rna_pointer(v.bind(py).as_any()))
        .transpose()?;
    let temp_dir = tempfile::Builder::new()
        .prefix("blr-render-observation-")
        .tempdir()?;
    Ok((original_group, original_group_pointer, temp_dir))
}

/// Snapshots scene, view-layer, and compositor state and allocates the observation tempdir.
fn capture_observation_state(
    py: Python<'_>,
    scene: &Scene,
    scene_value: &Bound<'_, PyAny>,
    preflight: &ObservationPreflight<'_>,
    epoch: u64,
) -> Result<ObservationState> {
    let (snapshot, mapping) = build_scene_snapshot(py, scene_value, preflight, epoch)?;
    let layer = context_view_layer(py)?;
    let original_passes = read_view_layer_passes(py, &layer)?;
    let (original_group, original_group_pointer, temp_dir) =
        capture_compositor_and_tempdir(py, scene)?;
    Ok(ObservationState {
        snapshot,
        mapping,
        layer,
        original_passes,
        original_group,
        original_group_pointer,
        temp_dir,
    })
}

/// Enables requested view-layer passes, turns on compositing, and sets the temporary filepath.
fn configure_observation_render(
    py: Python<'_>,
    access: SessionAccess<'_, '_>,
    scene: &Scene,
    state: &ObservationState,
    render: &Bound<'_, PyAny>,
    options: &RenderObservationOptions,
) -> Result<()> {
    use crate::types::ViewLayerExt;

    state.layer.set_observation_passes(
        access,
        ViewLayerPasses {
            depth: options.passes.depth,
            normal: options.passes.normal,
            object_index: options.passes.object_index,
        },
    )?;
    render.setattr(intern!(py, "use_compositing"), true)?;
    if !render
        .getattr(intern!(py, "use_compositing"))?
        .extract::<bool>()?
    {
        return Err(BlError::ValueError(
            "enabling render compositing failed".to_owned(),
        ));
    }
    let render_target = state.temp_dir.path().join("observation_render");
    scene.set_render_filepath(access, &render_target)
}

/// Creates and assigns the temporary observation compositor group and verifies its identity.
fn install_observation_compositor_group<'py>(
    py: Python<'py>,
    scene_value: &Bound<'py, PyAny>,
    temp_dir: &Path,
    passes: ObservationPasses,
    owned_group: &mut Option<Bound<'py, PyAny>>,
) -> Result<()> {
    let group = create_observation_group(py, scene_value, temp_dir, passes, owned_group)?;
    let group_pointer = python_helpers::rna_pointer(&group)?;
    let assigned = scene_value.getattr(intern!(py, "compositing_node_group"))?;
    if python_helpers::rna_pointer(&assigned)? != group_pointer {
        return Err(BlError::ValueError(
            "temporary compositor group assignment readback mismatch".to_owned(),
        ));
    }
    Ok(())
}

/// Computes `camera.width * camera.height` with overflow checking.
fn observation_pixel_count(camera: &CameraCalibration) -> Result<usize> {
    (camera.width as usize)
        .checked_mul(camera.height as usize)
        .ok_or_else(|| {
            BlError::ValueError("render observation pixel count overflows usize".to_owned())
        })
}

/// Reads an EXR pass file and checks that the decoded sample count matches `count * channels`.
fn read_and_check_pass_samples(
    temp_dir: &Path,
    pass: Pass,
    camera: &CameraCalibration,
    count: usize,
    max_pixels: usize,
) -> Result<Vec<f32>> {
    let path = pass_path(temp_dir, pass);
    let values = exr::read_pass(&path, pass, camera.width, camera.height, max_pixels)?;
    let expected_samples = count.checked_mul(pass.channels()).ok_or_else(|| {
        BlError::ValueError(format!(
            "{} EXR sample count overflows usize",
            pass.file_stem()
        ))
    })?;
    if values.len() != expected_samples {
        return Err(BlError::ValueError(format!(
            "{} EXR decoded an unexpected number of samples",
            pass.file_stem()
        )));
    }
    Ok(values)
}

/// Stores decoded `Normal` or `ObjectIndex` samples into `observation`.
fn store_auxiliary_pass(
    observation: &mut RenderObservation,
    pass: Pass,
    values: Vec<f32>,
    count: usize,
) -> Result<()> {
    match pass {
        Pass::Normal => observation.normals = Some(to_xyz(values, count)?),
        Pass::ObjectIndex => observation.object_indices = Some(to_indices(values)?),
        Pass::Color | Pass::Depth => {
            unreachable!("color and depth passes are stored before auxiliary passes")
        }
    }
    Ok(())
}

/// Stores decoded EXR pass samples into the corresponding field of `observation`.
fn store_decoded_pass(
    observation: &mut RenderObservation,
    pass: Pass,
    values: Vec<f32>,
    count: usize,
) -> Result<()> {
    match pass {
        Pass::Color => observation.color = Some(to_rgba(values, count)?),
        Pass::Depth => observation.depth = Some(validate_finite(values, "depth")?),
        Pass::Normal | Pass::ObjectIndex => {
            return store_auxiliary_pass(observation, pass, values, count);
        }
    }
    Ok(())
}

/// Decodes all requested EXR pass files into `observation`.
fn decode_observation_passes(
    observation: &mut RenderObservation,
    passes: ObservationPasses,
    temp_dir: &Path,
    camera: &CameraCalibration,
    max_pixels: usize,
) -> Result<()> {
    let count = observation_pixel_count(camera)?;
    for pass in passes.requested() {
        let values = read_and_check_pass_samples(temp_dir, pass, camera, count, max_pixels)?;
        store_decoded_pass(observation, pass, values, count)?;
    }
    Ok(())
}

/// Executes the configured observation render, validates scene invariance, and decodes passes.
fn execute_observation_capture<'py>(
    py: Python<'py>,
    access: SessionAccess<'_, '_>,
    scene: &Scene,
    preflight: &ObservationPreflight<'py>,
    state: &ObservationState,
    options: &RenderObservationOptions,
    owned_group: &mut Option<Bound<'py, PyAny>>,
) -> Result<RenderObservation> {
    let scene_value = scene.bind(py);
    configure_observation_render(py, access, scene, state, &preflight.render, options)?;
    install_observation_compositor_group(
        py,
        scene_value,
        state.temp_dir.path(),
        options.passes,
        owned_group,
    )?;
    scene.render_still(access)?;
    validate_scene_snapshot(
        py,
        scene_value,
        scene,
        &state.snapshot,
        access,
        &preflight.camera_handle,
        &preflight.camera,
    )?;
    let mut observation = RenderObservation {
        camera: preflight.camera.clone(),
        color: None,
        depth: None,
        normals: None,
        object_indices: None,
        object_index_mapping: state.mapping.clone(),
        render_settings: preflight.settings.clone(),
    };
    decode_observation_passes(
        &mut observation,
        options.passes,
        state.temp_dir.path(),
        &preflight.camera,
        options.max_pixels,
    )?;
    validate_scene_snapshot(
        py,
        scene_value,
        scene,
        &state.snapshot,
        access,
        &preflight.camera_handle,
        &preflight.camera,
    )?;
    Ok(observation)
}

/// Renders selected passes together and returns only owned Rust buffers.
pub(crate) fn capture_scene(
    scene: &Scene,
    access: SessionAccess<'_, '_>,
    options: &RenderObservationOptions,
) -> Result<RenderObservation> {
    let py = access.checked_python()?;
    validate_options(options)?;
    let epoch = runtime::current_document_epoch()?;
    let scene_value = scene.bind(py);
    ensure_current_context_scene(py, scene_value)?;
    let preflight = preflight_observation_capture(py, access, scene, scene_value, options)?;
    let state = capture_observation_state(py, scene, scene_value, &preflight, epoch)?;

    let mut owned_group: Option<Bound<'_, PyAny>> = None;
    let primary = execute_observation_capture(
        py,
        access,
        scene,
        &preflight,
        &state,
        options,
        &mut owned_group,
    );

    let cleanup = cleanup_capture(
        py,
        &CaptureCleanup {
            scene,
            layer: &state.layer,
            access,
            passes: state.original_passes,
            original_group: state.original_group.as_ref(),
            original_group_pointer: state.original_group_pointer,
            owned_group: owned_group.as_ref(),
            original_filepath: &state.snapshot.filepath,
            snapshot_use_compositing: state.snapshot.use_compositing,
            expected_epoch: state.snapshot.epoch,
        },
        state.temp_dir,
    );
    combine_capture_result(primary, cleanup, || (access.temp_override_poisoner())())
}

fn combine_capture_result<T>(
    primary: Result<T>,
    cleanup: Result<()>,
    poison: impl FnOnce(),
) -> Result<T> {
    if cleanup.is_err() {
        poison();
    }
    match (primary, cleanup) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(primary), Ok(())) => Err(primary),
        (Ok(_), Err(cleanup)) => Err(cleanup),
        (Err(primary), Err(cleanup)) => Err(BlError::PrimaryAndCleanup {
            primary: Box::new(primary),
            cleanup: Box::new(cleanup),
        }),
    }
}

fn validate_options(options: &RenderObservationOptions) -> Result<()> {
    if !options.passes.any() {
        return Err(BlError::ValueError(
            "render observation requires at least one pass".to_owned(),
        ));
    }
    if options.max_pixels == 0 {
        return Err(BlError::ValueError(
            "render observation max_pixels must be nonzero".to_owned(),
        ));
    }
    Ok(())
}

fn validate_and_snapshot_settings(
    py: Python<'_>,
    render: &Bound<'_, PyAny>,
    cycles: &Bound<'_, PyAny>,
    max_pixels: usize,
) -> Result<ValidatedRenderSettings> {
    let engine: String = render.getattr(intern!(py, "engine"))?.extract()?;
    if engine != "CYCLES" {
        return Err(BlError::ValueError(
            "render observations currently support Cycles only".to_owned(),
        ));
    }
    let device: String = cycles.getattr(intern!(py, "device"))?.extract()?;
    if device != "CPU" {
        return Err(BlError::ValueError(
            "render observations currently support Cycles CPU only".to_owned(),
        ));
    }
    let samples: u32 = cycles.getattr(intern!(py, "samples"))?.extract()?;
    if samples == 0 {
        return Err(BlError::ValueError(
            "Cycles samples must be nonzero".to_owned(),
        ));
    }
    if render
        .getattr(intern!(py, "use_motion_blur"))?
        .extract::<bool>()?
    {
        return Err(BlError::ValueError(
            "render observations do not support motion blur".to_owned(),
        ));
    }
    if render
        .getattr(intern!(py, "use_border"))?
        .extract::<bool>()?
    {
        return Err(BlError::ValueError(
            "render observations do not support render borders".to_owned(),
        ));
    }
    if render
        .getattr(intern!(py, "use_multiview"))?
        .extract::<bool>()?
    {
        return Err(BlError::ValueError(
            "render observations do not support stereo or multiview".to_owned(),
        ));
    }
    let camera_data = py
        .import(intern!(py, "bpy"))?
        .getattr(intern!(py, "context"))?
        .getattr(intern!(py, "scene"))?
        .getattr(intern!(py, "camera"))?
        .getattr(intern!(py, "data"))?;
    let camera_type: String = camera_data.getattr(intern!(py, "type"))?.extract()?;
    if camera_type != "PERSP" && camera_type != "ORTHO" {
        return Err(BlError::ValueError(format!(
            "unsupported camera projection type {camera_type:?}"
        )));
    }
    let resolution = [
        render.getattr(intern!(py, "resolution_x"))?.extract()?,
        render.getattr(intern!(py, "resolution_y"))?.extract()?,
    ];
    let resolution_percentage = render
        .getattr(intern!(py, "resolution_percentage"))?
        .extract()?;
    let dimensions = scaled_render_dimensions(resolution, resolution_percentage)?;
    validate_pixel_budget(dimensions[0], dimensions[1], max_pixels)?;
    let pixel_aspect = [
        render.getattr(intern!(py, "pixel_aspect_x"))?.extract()?,
        render.getattr(intern!(py, "pixel_aspect_y"))?.extract()?,
    ];
    let scene = py
        .import(intern!(py, "bpy"))?
        .getattr(intern!(py, "context"))?
        .getattr(intern!(py, "scene"))?;
    Ok(ValidatedRenderSettings {
        dimensions,
        settings: ObservationRenderSettings {
            engine,
            device,
            samples,
            seed: cycles.getattr(intern!(py, "seed"))?.extract()?,
            denoising: cycles.getattr(intern!(py, "use_denoising"))?.extract()?,
            film_transparent: render.getattr(intern!(py, "film_transparent"))?.extract()?,
            view_transform: scene
                .getattr(intern!(py, "view_settings"))?
                .getattr(intern!(py, "view_transform"))?
                .extract()?,
            resolution,
            resolution_percentage,
            pixel_aspect,
        },
    })
}

fn scaled_render_dimensions(resolution: [u32; 2], percentage: u32) -> Result<[u32; 2]> {
    let width = resolution[0]
        .checked_mul(percentage)
        .ok_or_else(|| BlError::ValueError("camera render width overflows u32".to_owned()))?
        / 100;
    let height = resolution[1]
        .checked_mul(percentage)
        .ok_or_else(|| BlError::ValueError("camera render height overflows u32".to_owned()))?
        / 100;
    if width == 0 || height == 0 {
        return Err(BlError::ValueError(
            "camera render dimensions must be nonzero after percentage scaling".to_owned(),
        ));
    }
    Ok([width, height])
}

fn validate_pixel_budget(width: u32, height: u32, max_pixels: usize) -> Result<usize> {
    let pixels = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| {
            BlError::ValueError("render observation pixel count overflows usize".to_owned())
        })?;
    if pixels > max_pixels {
        return Err(BlError::ValueError(format!(
            "render observation requires {pixels} pixels, limit is {max_pixels}"
        )));
    }
    Ok(pixels)
}

fn collect_object_index_snapshot(
    py: Python<'_>,
    scene: &Bound<'_, PyAny>,
) -> Result<Vec<ObjectIndexSnapshot>> {
    let mut entries = Vec::new();
    for object in scene.getattr(intern!(py, "objects"))?.try_iter()? {
        let object = object?;
        let identity = python_helpers::rna_pointer(&object)?;
        let raw_index: i64 = object.getattr(intern!(py, "pass_index"))?.extract()?;
        let index = u32::try_from(raw_index).map_err(|_| {
            BlError::ValueError("object pass_index must fit a nonnegative u32".to_owned())
        })?;
        entries.push(ObjectIndexSnapshot {
            identity,
            mapping: ObjectIndexMappingEntry {
                index,
                object_name: object.getattr(intern!(py, "name"))?.extract()?,
                object_type: object.getattr(intern!(py, "type"))?.extract()?,
            },
        });
    }
    Ok(entries)
}

fn create_observation_group<'py>(
    py: Python<'py>,
    scene: &Bound<'py, PyAny>,
    directory: &Path,
    passes: ObservationPasses,
    group_out: &mut Option<Bound<'py, PyAny>>,
) -> Result<Bound<'py, PyAny>> {
    let outdir = directory
        .to_str()
        .ok_or_else(|| BlError::ValueError("temporary output path is not UTF-8".to_owned()))?;
    let locals = PyDict::new(py);
    locals.set_item("scene", scene)?;
    locals.set_item("outdir", outdir)?;
    let requested: Vec<(&str, &str, &str)> = [
        (passes.color, "Image", "RGBA"),
        (passes.depth, "Depth", "FLOAT"),
        (passes.normal, "Normal", "VECTOR"),
        (passes.object_index, "Object Index", "FLOAT"),
    ]
    .into_iter()
    .filter_map(|(enabled, name, kind)| enabled.then_some((name, kind, name)))
    .collect();
    locals.set_item("requested", requested)?;
    let code = CString::new(concat!(
        "import bpy\n",
        "obs_group = bpy.data.node_groups.new('BLR Render Observation', 'CompositorNodeTree')\n",
        "obs_layers = obs_group.nodes.new('CompositorNodeRLayers')\n",
        "obs_layers.update()\n",
        "for layer_name, socket_kind, file_name in requested:\n",
        "    obs_node = obs_group.nodes.new('CompositorNodeOutputFile')\n",
        "    obs_node.directory = outdir\n",
        "    obs_node.file_name = file_name.replace(' ', '_')\n",
        "    obs_node.format.file_format = 'OPEN_EXR_MULTILAYER'\n",
        "    obs_node.format.color_depth = '32'\n",
        "    obs_node.format.exr_codec = 'NONE'\n",
        "    obs_item = obs_node.file_output_items.new(socket_kind, layer_name)\n",
        "    obs_item.override_node_format = True\n",
        "    obs_item.format.file_format = 'OPEN_EXR'\n",
        "    obs_item.format.color_depth = '32'\n",
        "    obs_item.format.exr_codec = 'NONE'\n",
        "    obs_group.links.new(obs_layers.outputs[layer_name], obs_node.inputs[layer_name])\n",
        "scene.compositing_node_group = obs_group\n",
    ))
    .expect("static Python source has no NUL");
    let result = py.run(code.as_c_str(), None, Some(&locals));
    let group = locals.get_item("obs_group")?;
    group_out.clone_from(&group);
    result?;
    group
        .ok_or_else(|| BlError::ValueError("temporary compositor group was not created".to_owned()))
}

fn pass_path(directory: &Path, pass: Pass) -> PathBuf {
    directory.join(format!("{}.exr", pass.file_stem()))
}

fn validate_finite(values: Vec<f32>, channel: &str) -> Result<Vec<f32>> {
    if values.iter().any(|value| !value.is_finite()) {
        return Err(BlError::ValueError(format!(
            "{channel} pass contains a non-finite sample"
        )));
    }
    Ok(values)
}

fn to_rgba(values: Vec<f32>, pixels: usize) -> Result<Vec<[f32; 4]>> {
    let values = validate_finite(values, "color")?;
    if values.len() != pixels * 4 {
        return Err(BlError::ValueError(
            "color pass sample count mismatch".to_owned(),
        ));
    }
    Ok(values.as_chunks::<4>().0.to_vec())
}

fn to_xyz(values: Vec<f32>, pixels: usize) -> Result<Vec<[f32; 3]>> {
    let values = validate_finite(values, "normal")?;
    if values.len() != pixels * 3 {
        return Err(BlError::ValueError(
            "normal pass sample count mismatch".to_owned(),
        ));
    }
    Ok(values.as_chunks::<3>().0.to_vec())
}

fn to_indices(values: Vec<f32>) -> Result<Vec<u32>> {
    values
        .into_iter()
        .map(|value| {
            if !value.is_finite() || value < 0.0 || value.fract() != 0.0 || value >= 4_294_967_296.0
            {
                return Err(BlError::ValueError(format!(
                    "object-index pass contains a non-integral or out-of-range value {value}"
                )));
            }
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "value was checked above to be a finite integer in 0..2^32"
            )]
            let index = value as u32;
            #[expect(
                clippy::float_cmp,
                clippy::cast_precision_loss,
                reason = "an exact round-trip back to f32 is the deliberate representability check"
            )]
            if index as f32 != value {
                return Err(BlError::ValueError(format!(
                    "object-index pass cannot be represented exactly as u32: {value}"
                )));
            }
            Ok(index)
        })
        .collect()
}

/// Checks the snapshot epoch before reading the assigned scene camera.
fn snapshot_scene_camera<'py>(
    py: Python<'py>,
    scene: &Bound<'py, PyAny>,
    epoch: u64,
    access: SessionAccess<'_, '_>,
) -> Result<Bound<'py, PyAny>> {
    access.ensure_document_epoch(epoch)?;
    Ok(scene.getattr(intern!(py, "camera"))?)
}

/// Reads the assigned scene camera's RNA identity, if there is a camera.
fn snapshot_camera_pointer(camera: &Bound<'_, PyAny>) -> Result<Option<usize>> {
    Ok(if camera.is_none() {
        None
    } else {
        Some(python_helpers::rna_pointer(camera)?)
    })
}

/// Compares the scene and assigned camera RNA identities with the snapshot.
fn snapshot_scene_identity_changed(
    scene: &Bound<'_, PyAny>,
    camera: &Bound<'_, PyAny>,
    before: &SceneSnapshot,
) -> Result<bool> {
    let camera_pointer = snapshot_camera_pointer(camera)?;
    Ok(python_helpers::rna_pointer(scene)? != before.scene || camera_pointer != before.camera)
}

/// Compares the subframe with the snapshot using the exact Blender property value.
#[expect(
    clippy::float_cmp,
    reason = "subframe is re-read from the same Blender property, so any difference is a change"
)]
fn snapshot_subframe_changed(
    py: Python<'_>,
    scene: &Bound<'_, PyAny>,
    subframe: f64,
) -> Result<bool> {
    Ok(scene
        .getattr(intern!(py, "frame_subframe"))?
        .extract::<f64>()?
        != subframe)
}

/// Checks the integer frame and then, if unchanged, the subframe.
fn snapshot_frame_changed(
    py: Python<'_>,
    scene: &Bound<'_, PyAny>,
    before: &SceneSnapshot,
) -> Result<bool> {
    Ok(scene
        .getattr(intern!(py, "frame_current"))?
        .extract::<i32>()?
        != before.frame
        || snapshot_subframe_changed(py, scene, before.subframe)?)
}

/// Rejects changes to scene identity, assigned camera, or frame in that order.
fn validate_snapshot_scene_frame(
    py: Python<'_>,
    scene: &Bound<'_, PyAny>,
    camera: &Bound<'_, PyAny>,
    before: &SceneSnapshot,
) -> Result<()> {
    if snapshot_scene_identity_changed(scene, camera, before)?
        || snapshot_frame_changed(py, scene, before)?
    {
        return Err(BlError::ValueError(
            "scene frame or camera changed during render observation".to_owned(),
        ));
    }
    Ok(())
}

/// Compares object identities and pass-index mappings independently of collection order.
fn validate_snapshot_objects(
    py: Python<'_>,
    scene: &Bound<'_, PyAny>,
    before: &SceneSnapshot,
) -> Result<()> {
    let mut actual_objects = collect_object_index_snapshot(py, scene)?;
    let mut expected_objects = before.objects.clone();
    actual_objects.sort_unstable_by_key(|object| object.identity);
    expected_objects.sort_unstable_by_key(|object| object.identity);
    if actual_objects != expected_objects {
        return Err(BlError::ValueError(
            "scene object membership or pass_index changed during render observation".to_owned(),
        ));
    }
    Ok(())
}

/// Recomputes the camera calibration and verifies that it matches the pre-render calibration.
fn validate_snapshot_calibration(
    access: SessionAccess<'_, '_>,
    camera_handle: &Object,
    scene_handle: &Scene,
    expected_calibration: &CameraCalibration,
) -> Result<()> {
    if CameraCalibration::from_object(access, camera_handle, scene_handle)? != *expected_calibration
    {
        return Err(BlError::ValueError(
            "camera transform or calibration settings changed during render observation".to_owned(),
        ));
    }
    Ok(())
}

/// Reads the render settings object and verifies that compositing is still enabled.
fn snapshot_compositing_render<'py>(
    py: Python<'py>,
    scene: &Bound<'py, PyAny>,
) -> Result<Bound<'py, PyAny>> {
    let render = scene.getattr(intern!(py, "render"))?;
    if !render
        .getattr(intern!(py, "use_compositing"))?
        .extract::<bool>()?
    {
        return Err(BlError::ValueError(
            "render compositing was disabled during observation".to_owned(),
        ));
    }
    Ok(render)
}

/// Verifies compositing and the settings captured for the observation.
fn validate_snapshot_render_settings(
    py: Python<'_>,
    scene: &Bound<'_, PyAny>,
    before: &SceneSnapshot,
) -> Result<()> {
    let render = snapshot_compositing_render(py, scene)?;
    let cycles = scene.getattr(intern!(py, "cycles"))?;
    let actual_settings = validate_and_snapshot_settings(py, &render, &cycles, usize::MAX)?;
    if actual_settings.settings != before.render_settings {
        return Err(BlError::ValueError(
            "render settings changed during render observation".to_owned(),
        ));
    }
    Ok(())
}

/// Validates the document epoch and checks the scene snapshot in observation order.
fn validate_scene_snapshot(
    py: Python<'_>,
    scene: &Bound<'_, PyAny>,
    scene_handle: &Scene,
    before: &SceneSnapshot,
    access: SessionAccess<'_, '_>,
    camera_handle: &Object,
    expected_calibration: &CameraCalibration,
) -> Result<()> {
    let camera = snapshot_scene_camera(py, scene, before.epoch, access)?;
    validate_snapshot_scene_frame(py, scene, &camera, before)?;
    validate_snapshot_objects(py, scene, before)?;
    validate_snapshot_calibration(access, camera_handle, scene_handle, expected_calibration)?;
    validate_snapshot_render_settings(py, scene, before)
}

struct CaptureCleanup<'capture, 'session, 'py> {
    scene: &'capture Scene,
    layer: &'capture ViewLayer,
    access: SessionAccess<'session, 'py>,
    passes: ViewLayerPasses,
    original_group: Option<&'capture NodeTree>,
    original_group_pointer: Option<usize>,
    owned_group: Option<&'capture Bound<'py, PyAny>>,
    original_filepath: &'capture str,
    snapshot_use_compositing: bool,
    expected_epoch: u64,
}

/// Records any cleanup error in order without aborting subsequent restore steps.
fn record_cleanup_error(errors: &mut Vec<BlError>, step: Result<()>) {
    if let Err(error) = step {
        errors.push(error);
    }
}

/// Restores `scene.compositing_node_group` to its prior handle and verifies its RNA pointer.
fn restore_compositing_node_group(
    py: Python<'_>,
    state: &CaptureCleanup<'_, '_, '_>,
) -> Result<()> {
    use blr_sys::PyTypeMarker;

    let set_result: Result<()> = match state.original_group {
        Some(group) => state
            .scene
            .set_compositing_node_group(py, Some(group.clone_ref(py)))
            .map_err(Into::into),
        None => state
            .scene
            .set_compositing_node_group(py, None)
            .map_err(Into::into),
    };
    set_result?;
    let actual = state.scene.compositing_node_group(py)?;
    let pointer = actual
        .as_ref()
        .map(|v| python_helpers::rna_pointer(v.bind(py).as_any()))
        .transpose()?;
    if pointer == state.original_group_pointer {
        Ok(())
    } else {
        Err(BlError::ValueError(
            "restoring scene compositor identity failed".to_owned(),
        ))
    }
}

/// Restores `scene.render.use_compositing` and verifies its readback value.
fn restore_use_compositing(py: Python<'_>, state: &CaptureCleanup<'_, '_, '_>) -> Result<()> {
    let render = state.scene.bind(py).getattr(intern!(py, "render"))?;
    render.setattr(
        intern!(py, "use_compositing"),
        state.snapshot_use_compositing,
    )?;
    let actual = render
        .getattr(intern!(py, "use_compositing"))?
        .extract::<bool>()?;
    if actual == state.snapshot_use_compositing {
        Ok(())
    } else {
        Err(BlError::ValueError(
            "restoring render compositing flag failed".to_owned(),
        ))
    }
}

fn cleanup_capture(
    py: Python<'_>,
    state: &CaptureCleanup<'_, '_, '_>,
    temp_dir: TempDir,
) -> Result<()> {
    use crate::types::ViewLayerExt;

    let mut errors = Vec::new();
    if let Err(error) = state.access.ensure_document_epoch(state.expected_epoch) {
        let cleanup = temp_dir.close().map_err(Into::into);
        return python_helpers::finish_with_cleanup(Err(error), cleanup);
    }
    record_cleanup_error(&mut errors, restore_compositing_node_group(py, state));
    record_cleanup_error(
        &mut errors,
        state
            .layer
            .set_observation_passes(state.access, state.passes),
    );
    record_cleanup_error(&mut errors, restore_use_compositing(py, state));
    record_cleanup_error(
        &mut errors,
        state
            .scene
            .set_render_filepath(state.access, Path::new(state.original_filepath)),
    );
    if let Some(group) = state.owned_group {
        record_cleanup_error(&mut errors, remove_owned_group(py, group));
    }
    record_cleanup_error(&mut errors, temp_dir.close().map_err(Into::into));
    errors
        .into_iter()
        .reduce(|primary, cleanup| BlError::PrimaryAndCleanup {
            primary: Box::new(primary),
            cleanup: Box::new(cleanup),
        })
        .map_or(Ok(()), Err)
}

fn remove_owned_group(py: Python<'_>, group: &Bound<'_, PyAny>) -> Result<()> {
    let node_groups = py
        .import(intern!(py, "bpy"))?
        .getattr(intern!(py, "data"))?
        .getattr(intern!(py, "node_groups"))?;
    let target = python_helpers::rna_pointer(group)?;
    let before = node_groups
        .try_iter()?
        .map(|entry| python_helpers::rna_pointer(&entry?))
        .collect::<Result<Vec<_>>>()?;
    if !before.contains(&target) {
        return Err(BlError::ValueError(
            "owned compositor group disappeared before cleanup".to_owned(),
        ));
    }
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "do_unlink"), true)?;
    node_groups.call_method(intern!(py, "remove"), (group,), Some(&kwargs))?;
    let after = node_groups
        .try_iter()?
        .map(|entry| python_helpers::rna_pointer(&entry?))
        .collect::<Result<Vec<_>>>()?;
    let mut expected = before;
    let position = expected
        .iter()
        .position(|pointer| *pointer == target)
        .ok_or_else(|| {
            BlError::ValueError("owned compositor group identity vanished from snapshot".to_owned())
        })?;
    expected.remove(position);
    if after == expected {
        Ok(())
    } else {
        Err(BlError::ValueError(
            "compositor cleanup changed unrelated node-group identities".to_owned(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::test_tracing;
    use std::ffi::CStr;

    /// Python fake exposing RNA identity and the frame properties the snapshot checks read.
    const SNAPSHOT_FAKE: &CStr = c"class Rna:
    def __init__(self, pointer, frame=0, subframe=0.0):
        self.pointer = pointer
        self.frame_current = frame
        self.frame_subframe = subframe
    def as_pointer(self):
        return self.pointer
";

    fn snapshot_before() -> SceneSnapshot {
        SceneSnapshot {
            epoch: 1,
            scene: 10,
            camera: Some(20),
            objects: Vec::new(),
            frame: 5,
            subframe: 0.25,
            filepath: String::new(),
            use_compositing: false,
            render_settings: ObservationRenderSettings {
                engine: "CYCLES".to_owned(),
                device: "CPU".to_owned(),
                samples: 1,
                seed: 0,
                denoising: false,
                film_transparent: false,
                view_transform: "Standard".to_owned(),
                resolution: [1, 1],
                resolution_percentage: 100,
                pixel_aspect: [1.0, 1.0],
            },
        }
    }

    #[test]
    fn snapshot_scene_frame_check_flags_each_single_change() -> Result<()> {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| {
            let globals = PyDict::new(py);
            py.run(SNAPSHOT_FAKE, Some(&globals), None)?;
            let rna = globals
                .get_item("Rna")?
                .expect("the fake Rna class is defined");
            let before = snapshot_before();
            // (scene pointer, camera pointer, frame, subframe, identity changed, frame changed)
            let cases = [
                (10_usize, 20_usize, 5, 0.25, false, false),
                (11, 20, 5, 0.25, true, false),
                (10, 21, 5, 0.25, true, false),
                (11, 21, 5, 0.25, true, false),
                (10, 20, 6, 0.25, false, true),
                (10, 20, 5, 0.5, false, true),
                (10, 20, 6, 0.5, false, true),
            ];
            for (scene_pointer, camera_pointer, frame, subframe, identity, frame_changed) in cases {
                let scene = rna.call1((scene_pointer, frame, subframe))?;
                let camera = rna.call1((camera_pointer,))?;
                let label = format!(
                    "scene {scene_pointer}, camera {camera_pointer}, frame {frame}+{subframe}"
                );
                assert_eq!(
                    snapshot_scene_identity_changed(&scene, &camera, &before)?,
                    identity,
                    "identity change for {label}"
                );
                assert_eq!(
                    snapshot_frame_changed(py, &scene, &before)?,
                    frame_changed,
                    "frame change for {label}"
                );
                let verdict = validate_snapshot_scene_frame(py, &scene, &camera, &before);
                if identity || frame_changed {
                    assert!(
                        matches!(
                            &verdict,
                            Err(BlError::ValueError(message)) if message
                                == "scene frame or camera changed during render observation"
                        ),
                        "a single change must be rejected for {label}, got {verdict:?}"
                    );
                } else {
                    verdict.expect("an unchanged scene, camera and frame must validate");
                }
            }
            Ok(())
        })
    }

    #[test]
    fn options_reject_empty_passes_and_zero_budget() {
        assert!(
            validate_options(&RenderObservationOptions {
                passes: ObservationPasses {
                    color: false,
                    depth: false,
                    normal: false,
                    object_index: false
                },
                max_pixels: 1
            })
            .is_err(),
            "empty pass selection is rejected"
        );
        assert!(
            validate_options(&RenderObservationOptions {
                max_pixels: 0,
                ..RenderObservationOptions::default()
            })
            .is_err(),
            "zero pixel budget is rejected"
        );
    }

    #[test]
    fn pixel_budget_rejects_over_limit_and_overflow() {
        assert!(
            validate_pixel_budget(4, 4, 15).is_err(),
            "pixel budget below image size is rejected"
        );
        assert!(
            validate_pixel_budget(u32::MAX, u32::MAX, DEFAULT_MAX_PIXELS).is_err(),
            "pixel count overflow is rejected"
        );
        if usize::BITS == 32 {
            assert!(
                validate_pixel_budget(u32::MAX, u32::MAX, usize::MAX).is_err(),
                "pixel count overflow is rejected on 32-bit targets"
            );
        }
        assert!(
            validate_pixel_budget(4, 4, 16).is_ok_and(|pixels| pixels == 16),
            "pixel count at the budget is accepted"
        );
    }

    #[test]
    fn conversion_rejects_nonfinite_and_non_integral_values() {
        assert!(
            to_rgba(vec![0.0, 0.0, f32::NAN, 1.0], 1).is_err(),
            "non-finite color samples are rejected"
        );
        assert!(
            to_indices(vec![0.0, 2.0]).is_ok_and(|values| values == [0, 2]),
            "integral object indices are converted"
        );
        assert!(
            to_indices(vec![1.5]).is_err(),
            "non-integral object indices are rejected"
        );
        assert!(
            to_indices(vec![f32::INFINITY]).is_err(),
            "infinite object indices are rejected"
        );
    }

    #[test]
    fn cleanup_errors_poison_and_pair_with_primary_errors() {
        use std::cell::Cell;

        let poisoned = Cell::new(false);
        let result = combine_capture_result::<()>(
            Err(BlError::ValueError("render failed".to_owned())),
            Err(BlError::ValueError("restore failed".to_owned())),
            || poisoned.set(true),
        );
        assert!(poisoned.get(), "cleanup failure poisons the session");
        assert!(
            matches!(result, Err(BlError::PrimaryAndCleanup { .. })),
            "primary and cleanup errors are paired"
        );

        let poisoned = Cell::new(false);
        let result = combine_capture_result(
            Ok(7),
            Err(BlError::ValueError("close failed".to_owned())),
            || poisoned.set(true),
        );
        assert!(poisoned.get(), "cleanup failure poisons the session");
        assert!(
            matches!(result, Err(BlError::ValueError(message)) if message == "close failed"),
            "cleanup error is returned without a primary error"
        );
    }
}
