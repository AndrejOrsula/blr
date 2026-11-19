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

/// Renders selected passes together and returns only owned Rust buffers.
#[expect(
    clippy::too_many_lines,
    reason = "snapshot, render, readback and validation must stay one ordered transaction"
)]
pub(crate) fn capture_scene(
    scene: &Scene,
    access: SessionAccess<'_, '_>,
    options: &RenderObservationOptions,
) -> Result<RenderObservation> {
    use crate::types::ViewLayerExt;

    let py = access.checked_python()?;
    validate_options(options)?;
    let epoch = runtime::current_document_epoch()?;
    let scene_value = scene.bind(py);
    let current_scene = py
        .import(intern!(py, "bpy"))?
        .getattr(intern!(py, "context"))?
        .getattr(intern!(py, "scene"))?;
    if python_helpers::rna_pointer(&current_scene)? != python_helpers::rna_pointer(scene_value)? {
        return Err(BlError::ValueError(
            "render observation requires the current context scene".to_owned(),
        ));
    }
    let camera_handle = scene.camera(py)?.ok_or_else(|| {
        BlError::ValueError("render observation requires an active scene camera".to_owned())
    })?;
    let render = scene_value.getattr(intern!(py, "render"))?;
    let cycles = scene_value.getattr(intern!(py, "cycles"))?;
    let preflight_settings =
        validate_and_snapshot_settings(py, &render, &cycles, options.max_pixels)?;
    let camera = CameraCalibration::from_object(access, &camera_handle, scene)?;
    let validated_settings =
        validate_and_snapshot_settings(py, &render, &cycles, options.max_pixels)?;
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
    let settings = validated_settings.settings;
    let objects = collect_object_index_snapshot(py, scene_value)?;
    let mapping: Vec<ObjectIndexMappingEntry> = objects
        .iter()
        .map(|object| object.mapping.clone())
        .collect();
    let snapshot = SceneSnapshot {
        epoch,
        scene: python_helpers::rna_pointer(scene_value)?,
        camera: Some(python_helpers::rna_pointer(
            camera_handle.bind(py).as_any(),
        )?),
        objects,
        frame: scene_value
            .getattr(intern!(py, "frame_current"))?
            .extract()?,
        subframe: scene_value
            .getattr(intern!(py, "frame_subframe"))?
            .extract()?,
        filepath: render.getattr(intern!(py, "filepath"))?.extract()?,
        use_compositing: render.getattr(intern!(py, "use_compositing"))?.extract()?,
        render_settings: settings.clone(),
    };
    let view_layer = py
        .import(intern!(py, "bpy"))?
        .getattr(intern!(py, "context"))?
        .getattr(intern!(py, "view_layer"))?;
    let layer = view_layer.extract::<ViewLayer>()?;
    let original_passes = ViewLayerPasses {
        depth: layer.use_pass_z(py)?,
        normal: layer.use_pass_normal(py)?,
        object_index: layer.use_pass_object_index(py)?,
    };
    let original_group = scene.compositing_node_group(py)?;
    let original_group_pointer = original_group
        .as_ref()
        .map(|v| python_helpers::rna_pointer(v.bind(py).as_any()))
        .transpose()?;
    let temp_dir = tempfile::Builder::new()
        .prefix("blr-render-observation-")
        .tempdir()?;

    let mut owned_group: Option<Bound<'_, PyAny>> = None;
    let primary = (|| {
        layer.set_observation_passes(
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
        let render_target = temp_dir.path().join("observation_render");
        scene.set_render_filepath(access, &render_target)?;
        let group = create_observation_group(
            py,
            scene_value,
            temp_dir.path(),
            options.passes,
            &mut owned_group,
        )?;
        let group_pointer = python_helpers::rna_pointer(&group)?;
        let assigned = scene_value.getattr(intern!(py, "compositing_node_group"))?;
        if python_helpers::rna_pointer(&assigned)? != group_pointer {
            return Err(BlError::ValueError(
                "temporary compositor group assignment readback mismatch".to_owned(),
            ));
        }
        scene.render_still(access)?;
        validate_scene_snapshot(
            py,
            scene_value,
            scene,
            &snapshot,
            access,
            &camera_handle,
            &camera,
        )?;
        let count = (camera.width as usize)
            .checked_mul(camera.height as usize)
            .ok_or_else(|| {
                BlError::ValueError("render observation pixel count overflows usize".to_owned())
            })?;
        let mut observation = RenderObservation {
            camera: camera.clone(),
            color: None,
            depth: None,
            normals: None,
            object_indices: None,
            object_index_mapping: mapping,
            render_settings: settings.clone(),
        };
        for pass in options.passes.requested() {
            let path = pass_path(temp_dir.path(), pass);
            let values =
                exr::read_pass(&path, pass, camera.width, camera.height, options.max_pixels)?;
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
            match pass {
                Pass::Color => observation.color = Some(to_rgba(values, count)?),
                Pass::Depth => observation.depth = Some(validate_finite(values, "depth")?),
                Pass::Normal => observation.normals = Some(to_xyz(values, count)?),
                Pass::ObjectIndex => observation.object_indices = Some(to_indices(values)?),
            }
        }
        validate_scene_snapshot(
            py,
            scene_value,
            scene,
            &snapshot,
            access,
            &camera_handle,
            &camera,
        )?;
        Ok(observation)
    })();

    let cleanup = cleanup_capture(
        py,
        &CaptureCleanup {
            scene,
            layer: &layer,
            access,
            passes: original_passes,
            original_group: original_group.as_ref(),
            original_group_pointer,
            owned_group: owned_group.as_ref(),
            original_filepath: &snapshot.filepath,
            snapshot_use_compositing: snapshot.use_compositing,
            expected_epoch: snapshot.epoch,
        },
        temp_dir,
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

fn validate_scene_snapshot(
    py: Python<'_>,
    scene: &Bound<'_, PyAny>,
    scene_handle: &Scene,
    before: &SceneSnapshot,
    access: SessionAccess<'_, '_>,
    camera_handle: &Object,
    expected_calibration: &CameraCalibration,
) -> Result<()> {
    access.ensure_document_epoch(before.epoch)?;
    let camera = scene.getattr(intern!(py, "camera"))?;
    let camera_pointer = if camera.is_none() {
        None
    } else {
        Some(python_helpers::rna_pointer(&camera)?)
    };
    #[expect(
        clippy::float_cmp,
        reason = "subframe is re-read from the same Blender property, so any difference is a change"
    )]
    if python_helpers::rna_pointer(scene)? != before.scene
        || camera_pointer != before.camera
        || scene
            .getattr(intern!(py, "frame_current"))?
            .extract::<i32>()?
            != before.frame
        || scene
            .getattr(intern!(py, "frame_subframe"))?
            .extract::<f64>()?
            != before.subframe
    {
        return Err(BlError::ValueError(
            "scene frame or camera changed during render observation".to_owned(),
        ));
    }
    let mut actual_objects = collect_object_index_snapshot(py, scene)?;
    let mut expected_objects = before.objects.clone();
    actual_objects.sort_unstable_by_key(|object| object.identity);
    expected_objects.sort_unstable_by_key(|object| object.identity);
    if actual_objects != expected_objects {
        return Err(BlError::ValueError(
            "scene object membership or pass_index changed during render observation".to_owned(),
        ));
    }
    if CameraCalibration::from_object(access, camera_handle, scene_handle)? != *expected_calibration
    {
        return Err(BlError::ValueError(
            "camera transform or calibration settings changed during render observation".to_owned(),
        ));
    }
    let render = scene.getattr(intern!(py, "render"))?;
    if !render
        .getattr(intern!(py, "use_compositing"))?
        .extract::<bool>()?
    {
        return Err(BlError::ValueError(
            "render compositing was disabled during observation".to_owned(),
        ));
    }
    let cycles = scene.getattr(intern!(py, "cycles"))?;
    let actual_settings = validate_and_snapshot_settings(py, &render, &cycles, usize::MAX)?;
    if actual_settings.settings != before.render_settings {
        return Err(BlError::ValueError(
            "render settings changed during render observation".to_owned(),
        ));
    }
    Ok(())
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

fn cleanup_capture(
    py: Python<'_>,
    state: &CaptureCleanup<'_, '_, '_>,
    temp_dir: TempDir,
) -> Result<()> {
    use crate::types::ViewLayerExt;
    use blr_sys::PyTypeMarker;

    let mut errors = Vec::new();
    if let Err(error) = state.access.ensure_document_epoch(state.expected_epoch) {
        let cleanup = temp_dir.close().map_err(Into::into);
        return python_helpers::finish_with_cleanup(Err(error), cleanup);
    }
    let restore_group = match state.original_group {
        Some(group) => state
            .scene
            .set_compositing_node_group(py, Some(group.clone_ref(py)))
            .map_err(Into::into),
        None => state
            .scene
            .set_compositing_node_group(py, None)
            .map_err(Into::into),
    }
    .and_then(|()| {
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
    });
    if let Err(error) = restore_group {
        errors.push(error);
    }
    if let Err(error) = state
        .layer
        .set_observation_passes(state.access, state.passes)
    {
        errors.push(error);
    }
    let restore_compositing: Result<()> = state
        .scene
        .bind(py)
        .getattr(intern!(py, "render"))
        .map_err(Into::into)
        .and_then(|render| {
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
        });
    if let Err(error) = restore_compositing {
        errors.push(error);
    }
    if let Err(error) = state
        .scene
        .set_render_filepath(state.access, Path::new(state.original_filepath))
    {
        errors.push(error);
    }
    if let Some(group) = state.owned_group
        && let Err(error) = remove_owned_group(py, group)
    {
        errors.push(error);
    }
    if let Err(error) = temp_dir.close() {
        errors.push(error.into());
    }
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
