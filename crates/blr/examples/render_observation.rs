//! Capture a fixed Cycles CPU scene and write a small owned-buffer/calibration report.

use blr::Scene;
use blr::observation::{ObservationPasses, RenderObservation, RenderObservationOptions};
use blr::prelude::{
    BlError, BlResult, BlendProject, BlenderSession, Light_type, Object, PrimitiveUvs,
};
use blr::pyo3::prelude::Python;
use blr::pyo3::types::{PyDict, PyList};
use blr::types::CameraProjection;
use std::env;
use std::f64::consts::FRAC_PI_2;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const HELP: &str = "Usage: render_observation --output NEW_FILE\n\
Writes one JSON artifact from a fixed 64x48 Cycles CPU render.\n\
Buffers use top-origin row-major pixels: color is scene-linear premultiplied RGBA; depth is\n\
positive camera-axis distance in scene units (background 1e10); normals are world XYZ;\n\
object indices are exact integers, where zero means background or unassigned.\n\
The parent directory must exist. Existing output files are rejected before rendering and are\n\
never overwritten. Run inside the configured Blender Python environment.";

fn parse_output(mut args: impl Iterator<Item = String>) -> Result<Option<PathBuf>, String> {
    let Some(first) = args.next() else {
        return Err("missing --output PATH".into());
    };
    if first == "--help" {
        if args.next().is_some() {
            return Err("--help takes no arguments".into());
        }
        return Ok(None);
    }
    if first != "--output" {
        return Err("expected --output PATH or --help".into());
    }
    let path = args.next().ok_or("missing path after --output")?;
    if args.next().is_some() {
        return Err("unexpected extra arguments".into());
    }
    if path.is_empty() || Path::new(&path).to_str().is_none() {
        return Err("output path must be nonempty UTF-8".into());
    }
    Ok(Some(PathBuf::from(path)))
}

#[expect(
    clippy::too_many_lines,
    reason = "the JSON artifact schema reads clearest as one field-by-field sequence"
)]
fn json_artifact(py: Python<'_>, observation: &RenderObservation) -> BlResult<String> {
    use blr::pyo3::prelude::PyAnyMethods;
    use blr::pyo3::types::{PyDictMethods, PyListMethods};

    let document = PyDict::new(py);
    document.set_item("schema", "blr.render_observation.v1")?;
    document.set_item("width", observation.camera.width)?;
    document.set_item("height", observation.camera.height)?;
    document.set_item("row_order", "top_to_bottom")?;
    document.set_item("pixel_order", "left_to_right")?;
    document.set_item(
        "pixel_centers",
        "integer coordinates; image boundary at -0.5",
    )?;
    document.set_item(
        "color_semantics",
        "scene-linear premultiplied RGBA; no display transform",
    )?;
    document.set_item(
        "depth_semantics",
        "positive camera -Z axis distance in scene units; no-hit sentinel 1e10",
    )?;
    document.set_item("normal_semantics", "world-space XYZ; background is zero")?;
    document.set_item("object_index_semantics", "exact nonnegative pass_index; zero is ambiguous background/unassigned; mapping is not per-instance identity")?;

    let camera = PyDict::new(py);
    camera.set_item("name", &observation.camera.camera_name)?;
    camera.set_item("frame", observation.camera.frame)?;
    camera.set_item("subframe", observation.camera.subframe)?;
    camera.set_item("clip_start", observation.camera.clip_start)?;
    camera.set_item("clip_end", observation.camera.clip_end)?;
    camera.set_item(
        "world_to_camera_row_major",
        observation
            .camera
            .world_to_camera
            .iter()
            .map(|row| row.to_vec())
            .collect::<Vec<_>>(),
    )?;
    camera.set_item("resolution", observation.camera.resolution)?;
    camera.set_item(
        "resolution_percentage",
        observation.camera.resolution_percentage,
    )?;
    camera.set_item("pixel_aspect", observation.camera.pixel_aspect)?;
    camera.set_item("sensor_fit", &observation.camera.sensor_fit)?;
    camera.set_item("lens_mm", observation.camera.lens)?;
    camera.set_item("lens_shift", observation.camera.lens_shift)?;
    let projection = PyDict::new(py);
    match observation.camera.projection {
        CameraProjection::Perspective { fx, fy, cx, cy } => {
            projection.set_item("model", "perspective")?;
            projection.set_item("fx_pixels", fx)?;
            projection.set_item("fy_pixels", fy)?;
            projection.set_item("cx_pixels", cx)?;
            projection.set_item("cy_pixels", cy)?;
        }
        CameraProjection::Orthographic {
            scale_x,
            scale_y,
            cx,
            cy,
        } => {
            projection.set_item("model", "orthographic")?;
            projection.set_item("scale_x_pixels_per_scene_unit", scale_x)?;
            projection.set_item("scale_y_pixels_per_scene_unit", scale_y)?;
            projection.set_item("cx_pixels", cx)?;
            projection.set_item("cy_pixels", cy)?;
        }
    }
    camera.set_item("projection", projection)?;
    document.set_item("camera", camera)?;

    let settings = PyDict::new(py);
    settings.set_item("engine", &observation.render_settings.engine)?;
    settings.set_item("device", &observation.render_settings.device)?;
    settings.set_item("samples", observation.render_settings.samples)?;
    settings.set_item("seed", observation.render_settings.seed)?;
    settings.set_item("denoising", observation.render_settings.denoising)?;
    settings.set_item(
        "film_transparent",
        observation.render_settings.film_transparent,
    )?;
    settings.set_item(
        "view_transform",
        &observation.render_settings.view_transform,
    )?;
    settings.set_item("resolution", observation.render_settings.resolution)?;
    settings.set_item(
        "resolution_percentage",
        observation.render_settings.resolution_percentage,
    )?;
    settings.set_item("pixel_aspect", observation.render_settings.pixel_aspect)?;
    document.set_item("render_settings", settings)?;

    document.set_item(
        "color_rgba",
        observation.color.as_ref().map(|pixels| {
            pixels
                .iter()
                .map(|pixel| pixel.to_vec())
                .collect::<Vec<_>>()
        }),
    )?;
    document.set_item("depth", &observation.depth)?;
    document.set_item(
        "normals_xyz",
        observation.normals.as_ref().map(|pixels| {
            pixels
                .iter()
                .map(|pixel| pixel.to_vec())
                .collect::<Vec<_>>()
        }),
    )?;
    document.set_item("object_indices", &observation.object_indices)?;
    let mapping = PyList::empty(py);
    for entry in &observation.object_index_mapping {
        let object = PyDict::new(py);
        object.set_item("index", entry.index)?;
        object.set_item("name", &entry.object_name)?;
        object.set_item("type", &entry.object_type)?;
        mapping.append(object)?;
    }
    document.set_item("object_index_mapping", mapping)?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("allow_nan", false)?;
    kwargs.set_item("sort_keys", true)?;
    kwargs.set_item("indent", 2)?;
    py.import("json")?
        .call_method("dumps", (document,), Some(&kwargs))?
        .extract()
        .map_err(Into::into)
}

fn reserve_output(path: &Path) -> BlResult<File> {
    if path.file_name().is_none() || path.to_str().is_none() {
        return Err(BlError::ValueError(
            "--output must name a UTF-8 file".to_owned(),
        ));
    }
    let parent = path
        .parent()
        .filter(|value| !value.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.is_dir() {
        return Err(BlError::ValueError(format!(
            "output parent directory does not exist: {}",
            parent.display()
        )));
    }
    Ok(OpenOptions::new().write(true).create_new(true).open(path)?)
}

fn run(path: &Path) -> BlResult<()> {
    use blr::LightExt;
    use blr::blr_sys::PyObjectBase;
    use blr::pyo3::prelude::PyAnyMethods;
    use blr::types::{ObjectExt, ObjectPrimitivesExt, SceneExt};

    let mut output = reserve_output(path)?;
    let operation = (|| {
        let session = BlenderSession::initialize()?;
        let _project = BlendProject::empty(&session)?;
        let observation = session.with_python(|access| {
            let py = access.raw_python();
            let scene = Scene::current(access)?
                .ok_or_else(|| BlError::ValueError("missing current scene".into()))?;
            scene.set_render_engine(access, "CYCLES")?;
            scene.set_render_resolution(access, 64, 48)?;
            let cycles = scene.bind(py).getattr(pyo3::intern!(py, "cycles"))?;
            cycles.setattr(pyo3::intern!(py, "device"), "CPU")?;
            cycles.setattr(pyo3::intern!(py, "samples"), 4)?;
            cycles.setattr(pyo3::intern!(py, "seed"), 7)?;
            cycles.setattr(pyo3::intern!(py, "use_denoising"), false)?;

            let cube = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )?;
            cube.bind(py).setattr(pyo3::intern!(py, "pass_index"), 7)?;
            let camera = Object::try_new_camera(access, [0.0, -6.0, 0.0], [FRAC_PI_2, 0.0, 0.0])?;
            scene.set_active_camera(access, Some(&camera))?;
            let sun =
                Object::try_new_light(access, Light_type::Sun, [-3.0, -4.0, 5.0], [0.5, 0.0, 0.8])?;
            let light = sun.light_data(access)?;
            light.set_energy(access, 4.0)?;

            let observation = scene.render_observation(
                access,
                &RenderObservationOptions {
                    passes: ObservationPasses {
                        color: true,
                        depth: true,
                        normal: true,
                        object_index: true,
                    },
                    max_pixels: 64 * 48,
                },
            )?;
            Ok(observation)
        })?;
        let json =
            session.with_python(|access| json_artifact(access.raw_python(), &observation))?;
        output.write_all(json.as_bytes())?;
        output.write_all(b"\n")?;
        output.sync_all()?;
        Ok(())
    })();
    match operation {
        Ok(()) => Ok(()),
        Err(primary) => {
            drop(output);
            match fs::remove_file(path) {
                Ok(()) => Err(primary),
                Err(cleanup) => Err(BlError::PrimaryAndCleanup {
                    primary: Box::new(primary),
                    cleanup: Box::new(cleanup.into()),
                }),
            }
        }
    }
}

fn main() -> ExitCode {
    match parse_output(env::args().skip(1)) {
        Ok(None) => {
            println!("{HELP}");
            ExitCode::SUCCESS
        }
        Ok(Some(path)) => match run(&path) {
            Ok(()) => {
                println!("Wrote {}", path.display());
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("{error}");
                ExitCode::FAILURE
            }
        },
        Err(error) => {
            eprintln!("{error}\n{HELP}");
            ExitCode::from(2)
        }
    }
}
