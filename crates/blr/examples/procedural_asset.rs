//! Create a procedural asset, save it as `.blend`, export a GLB and render a CPU preview.

use blr::gltf::{GlbConversionError, GlbExportReport, GlbPreset};
use blr::prelude::{
    BlError, BlResult, BlendProject, BlenderSession, DataLayers, Image, ImageExt,
    ImageFormatSettings_file_format, Light_type, MaterialExt, Object, ObjectExt, PyObjectBase,
    SceneExt, SessionAccess, bpy,
};
use blr::pyo3::prelude::{Bound, PyAnyMethods, PyDictMethods, PyListMethods, Python};
use blr::pyo3::types::{PyBytes, PyDict, PyList};
use blr::raw::blr_sys::bpy::types::{CameraMethods, IDMethods, ImageMethods};
use blr::{Material, Mesh, Scene};
use std::collections::HashSet;
use std::env;
use std::f64::consts::TAU;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::str::FromStr;

pub(crate) fn help(program: &str, segments: &str, radius: &str, resolution: &str) -> String {
    format!(
        "Usage: {program} --output NEW_DIRECTORY [OPTIONS]\n\
  --seed U32         Texture seed (default 7)\n\
  --segments 3..64   {segments} (default 8)\n\
  --radius 0.25..4   {radius} in meters (default 1)\n\
  --height 0.5..6    Height in meters (default 2)\n\
  --resolution 64..1024  {resolution} (default 256)\n\
  --help            Show help without starting Blender\n\
Create the parent directory first. The output directory must be new.\n\
Failures may leave partial files. Only manifest.json marks completion."
    )
}

pub(crate) fn run_cli(
    help: &str,
    help_suffix: &str,
    partial_output_label: &str,
    run: impl FnOnce(&Options) -> BlResult<()>,
) -> ExitCode {
    match Options::parse(env::args_os().skip(1)) {
        Ok(None) => {
            println!("{help}{help_suffix}");
            ExitCode::SUCCESS
        }
        Ok(Some(options)) => match run(&options) {
            Ok(()) => {
                println!("Created {}", options.output.display());
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!(
                    "{error}\n{partial_output_label} {}",
                    options.output.display()
                );
                ExitCode::FAILURE
            }
        },
        Err(error) => {
            eprintln!("{error}\n{help}");
            ExitCode::from(2)
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Options {
    pub output: PathBuf,
    pub seed: u32,
    pub segments: u32,
    pub radius: f64,
    pub height: f64,
    pub resolution: u32,
}

impl Options {
    pub fn parse(args: impl IntoIterator<Item = OsString>) -> BlResult<Option<Self>> {
        let mut args = args.into_iter().peekable();
        if args.peek().is_some_and(|arg| arg == "--help") {
            args.next();
            if args.next().is_some() {
                return Err(invalid("--help takes no additional arguments"));
            }
            return Ok(None);
        }
        let mut options = Self {
            output: PathBuf::new(),
            seed: 7,
            segments: 8,
            radius: 1.0,
            height: 2.0,
            resolution: 256,
        };
        let mut seen = HashSet::new();
        while let Some(name) = args.next() {
            let name = name
                .to_str()
                .ok_or_else(|| invalid("option names must be UTF-8"))?;
            if !seen.insert(name.to_owned()) {
                return Err(invalid(format!("duplicate option: {name}")));
            }
            let value = args
                .next()
                .ok_or_else(|| invalid(format!("missing value for {name}")))?;
            match name {
                "--output" => options.output = value.into(),
                "--seed" => options.seed = number(&value, name)?,
                "--segments" => options.segments = number(&value, name)?,
                "--radius" => options.radius = number(&value, name)?,
                "--height" => options.height = number(&value, name)?,
                "--resolution" => options.resolution = number(&value, name)?,
                _ => return Err(invalid(format!("unknown option: {name}"))),
            }
        }
        options.validate()?;
        Ok(Some(options))
    }

    pub fn validate(&self) -> BlResult<()> {
        source_provenance()?;
        if self.output.as_os_str().is_empty() || self.output.to_str().is_none() {
            return Err(invalid(
                "--output must name a new directory using a UTF-8 path",
            ));
        }
        if !(3..=64).contains(&self.segments)
            || !(0.25..=4.0).contains(&self.radius)
            || !(0.5..=6.0).contains(&self.height)
            || !(64..=1024).contains(&self.resolution)
        {
            return Err(invalid(
                "geometry/resolution parameters are outside the ranges in --help",
            ));
        }
        Ok(())
    }
}

pub(crate) fn invalid(message: impl Into<String>) -> BlError {
    BlError::ValueError(message.into())
}

fn source_provenance() -> BlResult<(Option<&'static str>, Option<bool>)> {
    match (
        option_env!("BLR_SOURCE_REVISION"),
        option_env!("BLR_SOURCE_DIRTY"),
    ) {
        (None, None) => Ok((None, None)),
        (Some(revision), Some(dirty))
            if [40, 64].contains(&revision.len())
                && revision.bytes().all(|byte| byte.is_ascii_hexdigit()) =>
        {
            match dirty {
                "true" => Ok((Some(revision), Some(true))),
                "false" => Ok((Some(revision), Some(false))),
                _ => Err(invalid(
                    "BLR_SOURCE_DIRTY must be true or false at build time",
                )),
            }
        }
        _ => Err(invalid(
            "build provenance requires both a full hexadecimal BLR_SOURCE_REVISION and BLR_SOURCE_DIRTY",
        )),
    }
}

fn number<T: FromStr>(value: &OsString, name: &str) -> BlResult<T> {
    value
        .to_str()
        .and_then(|text| text.parse().ok())
        .ok_or_else(|| invalid(format!("invalid numeric value for {name}")))
}

pub(crate) struct Geometry {
    pub vertices: Vec<[f64; 3]>,
    pub faces: Vec<Vec<usize>>,
    pub uvs: Vec<[f32; 2]>,
}

fn geometry(options: &Options) -> Geometry {
    let n = options.segments as usize;
    let mut vertices = Vec::with_capacity(2 * n);
    for top in [false, true] {
        for i in 0..options.segments {
            let angle = TAU * f64::from(i) / f64::from(options.segments);
            let radius = options.radius * if top { 0.7 } else { 1.0 };
            vertices.push([
                radius * angle.cos() + if top { options.radius * 0.18 } else { 0.0 },
                radius * angle.sin(),
                if top { options.height } else { 0.0 },
            ]);
        }
    }
    let mut faces = Vec::with_capacity(n + 2);
    let mut uvs = Vec::with_capacity(6 * n);
    for i in 0..n {
        let next = (i + 1) % n;
        faces.push(vec![i, next, next + n, i + n]);
        uvs.extend([[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);
    }
    faces.push((0..n).rev().collect());
    faces.push((n..2 * n).collect());
    for face in &faces[n..] {
        for &index in face {
            let [x, y, _] = vertices[index];
            #[expect(
                clippy::cast_possible_truncation,
                reason = "cap UV coordinates lie in [0, 1], so narrowing to f32 only rounds"
            )]
            uvs.push([
                (0.5 + x / (2.0 * options.radius)) as f32,
                (0.5 + y / (2.0 * options.radius)) as f32,
            ]);
        }
    }
    Geometry {
        vertices,
        faces,
        uvs,
    }
}

fn checker_pixels(seed: u32) -> Vec<f32> {
    let [red, green, blue, _] = seed.to_le_bytes();
    let color = [
        0.2 + f32::from(red) / 510.0,
        0.2 + f32::from(green) / 510.0,
        0.2 + f32::from(blue) / 510.0,
        1.0,
    ];
    let mut pixels = Vec::with_capacity(64 * 64 * 4);
    for y in 0..64 {
        for x in 0..64 {
            pixels.extend(if (x / 8 + y / 8) % 2 == 0 {
                color
            } else {
                [0.04, 0.12, 0.65, 1.0]
            });
        }
    }
    pixels
}

pub(crate) fn author_scene(
    access: SessionAccess<'_, '_>,
    options: &Options,
    output: &Path,
) -> BlResult<(Scene, Image)> {
    author_geometry(access, options, output, geometry(options))
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "the geometry_nodes example passes freshly built geometry by value"
)]
pub(crate) fn author_geometry(
    access: SessionAccess<'_, '_>,
    options: &Options,
    output: &Path,
    data: Geometry,
) -> BlResult<(Scene, Image)> {
    use blr::{CameraExt, LightExt, MeshAttributeExt, MeshExt, WorldExt};

    let py = access.raw_python();
    let scene = Scene::current(access)?.ok_or_else(|| invalid("empty scene is missing"))?;
    let asset = Object::try_new_mesh(access, [0.0; 3], [0.0; 3])?;
    asset.set_name(py, "ProceduralAsset")?;
    let mesh: Mesh = asset.bind(py).getattr("data")?.extract()?;
    mesh.set_geometry(access, &data.vertices, &[], &data.faces)?;
    mesh.set_uv_map(access, "UVMap", &data.uvs)?;

    let image = Image::try_new(access, "CheckerSource", 64, 64)?;
    image.write_pixels(access, &checker_pixels(options.seed))?;
    let texture_path = output.join("checker.png");
    image.save_as(access, &texture_path)?;
    let material = Material::try_new(access, "CheckerMaterial")?;
    material.set_pbr(access, [1.0; 4], 0.0, 0.55)?;
    material.set_base_color_image(access, &image)?;
    asset.add_material(access, &material)?;
    image.pack_into_blend(access)?;

    let extent = options.height.max(options.radius * 2.0);
    let location = [
        extent * 1.8,
        -extent * 2.6,
        options.height * 0.5 + extent * 1.6,
    ];
    let direction = [
        -location[0],
        -location[1],
        options.height * 0.5 - location[2],
    ];
    // Set Blender's camera axes: local -Z points forward and +Y points up.
    let rotation: [f64; 3] = py
        .import("mathutils")?
        .getattr("Vector")?
        .call1((direction,))?
        .call_method1("to_track_quat", ("-Z", "Y"))?
        .call_method0("to_euler")?
        .extract()?;
    let camera = Object::try_new_camera(access, location, rotation)?;
    camera.set_name(py, "AssetCamera")?;
    let camera_data = camera.camera_data(access)?;
    camera_data.set_lens(py, 50.0)?;
    camera_data.set_sensor(access, 36.0, 24.0)?;
    camera_data.set_clip(access, 0.05, 250.0)?;
    scene.set_active_camera(access, Some(&camera))?;
    let sun = Object::try_new_light(access, Light_type::Sun, [0.0; 3], rotation)?;
    sun.set_name(py, "AssetSun")?;
    sun.light_data(access)?.set_energy(access, 3.0)?;
    scene
        .ensure_world(access)?
        .set_background(access, [0.08, 0.08, 0.08, 1.0], 0.5)?;
    scene.set_render_engine(access, "CYCLES")?;
    scene.set_render_resolution(access, options.resolution, options.resolution)?;
    scene.set_render_format(access, ImageFormatSettings_file_format::Png)?;
    scene.set_render_film_transparent(access, true)?;
    scene.set_frame(access, 1)?;
    let raw_scene = scene.bind(py);
    let cycles = raw_scene.getattr("cycles")?;
    cycles.setattr("device", "CPU")?;
    cycles.setattr("samples", 16)?;
    cycles.setattr("use_denoising", false)?;
    cycles.setattr(
        "seed",
        i32::try_from(options.seed & 0x7fff_ffff).expect("masked seed fits i32"),
    )?;
    let render = raw_scene.getattr("render")?;
    render
        .getattr("image_settings")?
        .setattr("color_mode", "RGBA")?;
    render
        .getattr("image_settings")?
        .setattr("color_depth", "8")?;
    render.setattr("threads_mode", "FIXED")?;
    render.setattr("threads", 4)?;
    let view = raw_scene.getattr("view_settings")?;
    view.setattr("view_transform", "Standard")?;
    view.setattr("look", "None")?;
    view.setattr("exposure", 0.0)?;
    view.setattr("gamma", 1.0)?;
    raw_scene
        .getattr("unit_settings")?
        .setattr("system", "METRIC")?;
    raw_scene
        .getattr("unit_settings")?
        .setattr("scale_length", 1.0)?;
    for object in scene.bind(py).getattr("objects")?.try_iter()? {
        object?.call_method1("select_set", (false,))?;
    }
    asset.bind(py).call_method1("select_set", (true,))?;
    asset.set_active(access)?;
    Ok((scene, image))
}

// Export the saved sRGB PNG, then restore the packed float image before rendering or saving.
pub(crate) fn export_with_checker_image<T>(
    session: &BlenderSession,
    source_image: &Image,
    checker_path: &Path,
    export: impl FnOnce() -> BlResult<T>,
) -> BlResult<T> {
    let export_image = session.with_python(|access| -> BlResult<_> {
        let py = access.raw_python();
        let images = py.import("bpy")?.getattr("data")?.getattr("images")?;
        let kwargs = PyDict::new(py);
        kwargs.set_item("check_existing", false)?;
        let checker_path = checker_path
            .to_str()
            .ok_or_else(|| invalid("checker texture path must be UTF-8"))?;
        Ok(images
            .call_method("load", (checker_path,), Some(&kwargs))?
            .unbind())
    })?;
    let result = session
        .with_python(|access| {
            source_image
                .bind(access.raw_python())
                .call_method1("user_remap", (export_image.bind(access.raw_python()),))?;
            Ok(())
        })
        .and_then(|()| export());
    let cleanup = session.with_python(|access| {
        let py = access.raw_python();
        export_image
            .bind(py)
            .call_method1("user_remap", (source_image.bind(py),))?;
        py.import("bpy")?
            .getattr("data")?
            .getattr("images")?
            .call_method1("remove", (export_image.bind(py),))?;
        Ok(())
    });
    match (result, cleanup) {
        (result, Ok(())) => result,
        (Ok(_), Err(cleanup)) => Err(cleanup),
        (Err(primary), Err(cleanup)) => Err(BlError::PrimaryAndCleanup {
            primary: Box::new(primary),
            cleanup: Box::new(cleanup),
        }),
    }
}

pub(crate) fn sha256(py: Python<'_>, bytes: &[u8]) -> BlResult<String> {
    Ok(py
        .import("hashlib")?
        .getattr("sha256")?
        .call1((PyBytes::new(py, bytes),))?
        .call_method0("hexdigest")?
        .extract()?)
}

pub(crate) fn manifest_record<'py>(
    access: SessionAccess<'_, 'py>,
    options: &Options,
    output: &Path,
    scene: &Scene,
) -> BlResult<Bound<'py, PyDict>> {
    use blr::MeshGeometryExt;

    let py = access.raw_python();
    let record = PyDict::new(py);
    record.set_item("schema_version", 1)?;
    record.set_item("recipe", "procedural_asset")?;
    record.set_item("seed", options.seed)?;
    let parameters = PyDict::new(py);
    parameters.set_item("segments", options.segments)?;
    parameters.set_item("radius", options.radius)?;
    parameters.set_item("height", options.height)?;
    parameters.set_item("resolution", options.resolution)?;
    record.set_item("parameters", parameters)?;
    let source = PyDict::new(py);
    source.set_item("crate_version", env!("CARGO_PKG_VERSION"))?;
    let (revision, dirty) = source_provenance()?;
    source.set_item("revision", revision)?;
    source.set_item("dirty", dirty)?;
    source.set_item(
        "recipe_sha256",
        sha256(py, include_bytes!("procedural_asset.rs"))?,
    )?;
    record.set_item("source", source)?;
    let runtime = PyDict::new(py);
    runtime.set_item("blender", blr::bpy_version(access)?.to_string())?;
    let build_hash: Vec<u8> = py
        .import("bpy")?
        .getattr("app")?
        .getattr("build_hash")?
        .extract()?;
    runtime.set_item(
        "blender_build_hash",
        String::from_utf8_lossy(&build_hash).as_ref(),
    )?;
    runtime.set_item("python", Python::version_str())?;
    runtime.set_item("rustc", env!("BLR_BUILD_RUSTC"))?;
    runtime.set_item("target", env!("BLR_BUILD_TARGET"))?;
    runtime.set_item("engine", "CYCLES")?;
    runtime.set_item("device", "CPU")?;
    runtime.set_item("samples", 16)?;
    runtime.set_item("frame", 1)?;
    record.set_item("runtime", runtime)?;
    let coordinate_system = PyDict::new(py);
    coordinate_system.set_item("scene", "right-handed Z-up; meters")?;
    coordinate_system.set_item("gltf", "right-handed Y-up; meters")?;
    coordinate_system.set_item(
        "camera",
        "local -Z forward, +Y up; row-major camera-to-world matrix",
    )?;
    record.set_item("coordinates", coordinate_system)?;
    let color = PyDict::new(py);
    color.set_item("display", "sRGB")?;
    color.set_item("view_transform", "Standard")?;
    color.set_item("look", "None")?;
    color.set_item("exposure", 0.0)?;
    color.set_item("gamma", 1.0)?;
    record.set_item("color", color)?;
    let camera = scene
        .active_camera(access)?
        .ok_or_else(|| invalid("scene has no camera"))?;
    let matrix: Vec<Vec<f64>> = camera.bind(py).getattr("matrix_world")?.extract()?;
    record.set_item("camera_to_world", matrix)?;
    record.set_item("camera_lens_mm", 50.0)?;
    record.set_item("camera_sensor_mm", [36.0, 24.0])?;
    let asset = Object::from_name(access, "ProceduralAsset")?;
    let depsgraph = bpy::evaluated_depsgraph_get(py)?;
    let (vertices, triangles) =
        asset.with_evaluated_mesh(access, &depsgraph, DataLayers::Minimal, |access, mesh| {
            Ok((mesh.positions(access)?.len(), mesh.triangles(access)?.len()))
        })?;
    let statistics = PyDict::new(py);
    statistics.set_item("vertices", vertices)?;
    statistics.set_item("triangles", triangles)?;
    record.set_item("geometry", statistics)?;
    let files = PyDict::new(py);
    for (name, media_type) in [
        ("asset.blend", "application/x-blender"),
        ("asset.glb", "model/gltf-binary"),
        ("preview.png", "image/png"),
        ("checker.png", "image/png"),
    ] {
        let file = file_record(py, output, name, media_type)?;
        if name == "preview.png" {
            file.set_item("size", [options.resolution; 2])?;
        }
        if name == "checker.png" {
            file.set_item("size", [64; 2])?;
        }
        files.set_item(name, file)?;
    }
    record.set_item("files", files)?;
    Ok(record)
}

fn add_glb_conversion_record(
    py: Python<'_>,
    record: &Bound<'_, PyDict>,
    output: &Path,
    glb_report: &GlbExportReport,
) -> BlResult<()> {
    let conversion = PyDict::new(py);
    conversion.set_item("scene_unit_scale", glb_report.scene_unit_scale)?;
    conversion.set_item("coordinate_policy", &glb_report.coordinate_policy)?;
    conversion.set_item("effective_options", &glb_report.effective_options)?;
    let candidates = PyList::empty(py);
    for object in &glb_report.selected_candidates {
        let observed = PyDict::new(py);
        observed.set_item("name", &object.name)?;
        observed.set_item("type", &object.object_type)?;
        observed.set_item("data_name", &object.data_name)?;
        observed.set_item("matrix_world", &object.matrix_world)?;
        candidates.append(observed)?;
    }
    conversion.set_item("selected_candidates", candidates)?;
    let file = glb_report
        .output_file
        .as_ref()
        .ok_or_else(|| invalid("observed GLB report has no validated output file"))?;
    conversion.set_item(
        "output_path",
        manifest_relative_output_path(output, &file.path)?,
    )?;
    conversion.set_item("output_bytes", file.byte_length)?;
    conversion.set_item("glb_version", file.version)?;
    record.set_item("glb_conversion", conversion)?;
    Ok(())
}

fn manifest_relative_output_path(output: &Path, actual_path: &Path) -> BlResult<String> {
    let relative_path = actual_path
        .strip_prefix(output)
        .map_err(|_| invalid("observed GLB output path is outside the recipe output directory"))?;
    let relative_path = relative_path
        .to_str()
        .ok_or_else(|| invalid("observed GLB output path is not valid UTF-8"))?;
    if Path::new(relative_path).is_absolute() {
        return Err(invalid(
            "manifest GLB output path must be relative to the recipe directory",
        ));
    }
    Ok(relative_path.to_owned())
}

fn manifest_record_with_glb<'py>(
    access: SessionAccess<'_, 'py>,
    options: &Options,
    output: &Path,
    scene: &Scene,
    glb_report: &GlbExportReport,
) -> BlResult<Bound<'py, PyDict>> {
    let py = access.raw_python();
    let record = manifest_record(access, options, output, scene)?;
    add_glb_conversion_record(py, &record, output, glb_report)?;
    Ok(record)
}

fn observed_glb_error(error: GlbConversionError<GlbExportReport>) -> BlError {
    let mut message = format!("GLB export failed at {:?}: {}", error.stage, error.source);
    if let Some(report) = error.report {
        write!(
            message,
            "\nPartial report: output_path={}, output_path_exists={:?}, selected_candidates={}, final_selection_observed={}",
            report.path.display(),
            report.output_path_exists,
            report.selected_candidates.len(),
            report.final_selection.is_some(),
        )
        .expect("formatting into a String cannot fail");
        match report.output_file {
            Some(file) => write!(
                message,
                ", validated_output={} ({} bytes, GLB version {})",
                file.path.display(),
                file.byte_length,
                file.version,
            )
            .expect("formatting into a String cannot fail"),
            None => message.push_str(", validated_output=none"),
        }
    }
    for (index, observation_error) in error.observation_errors.iter().enumerate() {
        write!(
            message,
            "\nObservation error {}: {}",
            index + 1,
            observation_error,
        )
        .expect("formatting into a String cannot fail");
    }
    BlError::ValueError(message)
}

pub(crate) fn file_record<'py>(
    py: Python<'py>,
    output: &Path,
    name: &str,
    media_type: &str,
) -> BlResult<Bound<'py, PyDict>> {
    let bytes = fs::read(output.join(name))?;
    if bytes.is_empty() {
        return Err(invalid(format!("empty output: {name}")));
    }
    let file = PyDict::new(py);
    file.set_item("media_type", media_type)?;
    file.set_item("bytes", bytes.len())?;
    file.set_item("sha256", sha256(py, &bytes)?)?;
    Ok(file)
}

pub(crate) fn write_manifest(output: &Path, record: &Bound<'_, PyDict>) -> BlResult<()> {
    let py = record.py();
    let kwargs = PyDict::new(py);
    kwargs.set_item("indent", 2)?;
    kwargs.set_item("sort_keys", true)?;
    kwargs.set_item("allow_nan", false)?;
    let mut manifest = py
        .import("json")?
        .call_method("dumps", (record,), Some(&kwargs))?
        .extract::<String>()?;
    manifest.push('\n');
    let pending = output.join("manifest.json.pending");
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&pending)?;
    file.write_all(manifest.as_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::rename(pending, output.join("manifest.json"))?;
    Ok(())
}

pub(crate) fn run(options: &Options) -> BlResult<()> {
    run_with_checkpoint(options, |_| Ok(()))
}

// Test hook: fail after export without changing the CLI or library API.
pub(crate) fn run_with_checkpoint(
    options: &Options,
    before_render: impl FnOnce(&Path) -> BlResult<()>,
) -> BlResult<()> {
    options.validate()?;
    fs::create_dir(&options.output)?;
    let output = fs::canonicalize(&options.output)?;
    let session = BlenderSession::initialize()?;
    let project = BlendProject::empty(&session)?;
    let (scene, texture) = session.with_python(|access| author_scene(access, options, &output))?;
    let glb_report =
        export_with_checker_image(&session, &texture, &output.join("checker.png"), || {
            project
                .export_glb_observed(
                    &GlbPreset::StaticMeshInterchange.exporter(),
                    output.join("asset.glb"),
                )
                .map_err(observed_glb_error)
        })?;
    before_render(&output)?;
    session.with_python(|access| scene.render_to_file(access, &output.join("preview.png")))?;
    session.with_python(|access| {
        // Store paths relative to the saved Blender file after writing the requested outputs.
        texture.set_filepath_raw(access.raw_python(), "//checker.png")?;
        scene.set_render_filepath(access, Path::new("//preview.png"))
    })?;
    project.save(output.join("asset.blend"))?;
    session.with_python(|access| {
        write_manifest(
            &output,
            &manifest_record_with_glb(access, options, &output, &scene, &glb_report)?,
        )
    })
}

fn main() -> ExitCode {
    let help = help(
        "procedural_asset",
        "Prism sides",
        "Bottom radius",
        "Square preview size",
    );
    run_cli(&help, "", "Any partial outputs remain in", run)
}

#[cfg(test)]
mod tests {
    use super::*;
    use blr::gltf::GlbConversionStage;

    #[test]
    fn observed_glb_path_is_recorded_as_a_portable_recipe_relative_path() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let actual = directory.path().join("asset.glb");
        let manifest_path = manifest_relative_output_path(directory.path(), &actual)
            .expect("GLB output is inside the recipe directory");
        assert_eq!(manifest_path, "asset.glb");
        assert!(
            !Path::new(&manifest_path).is_absolute(),
            "manifest output path must remain relative"
        );

        assert!(
            manifest_relative_output_path(directory.path(), Path::new("/tmp/asset.glb")).is_err(),
            "absolute GLB output paths must be rejected"
        );
    }

    #[test]
    fn observed_glb_cli_error_keeps_primary_and_partial_observations() {
        let error = GlbConversionError {
            stage: GlbConversionStage::Operation,
            source: BlError::ValueError("export operator failed".to_owned()),
            report: Some(Box::new(GlbExportReport {
                effective_options: Vec::new(),
                path: PathBuf::from("/tmp/asset.glb"),
                scene_unit_scale: 1.0,
                coordinate_policy: "fixture policy".to_owned(),
                selected_candidates: Vec::new(),
                final_selection: None,
                output_file: None,
                output_path_exists: Some(true),
            })),
            observation_errors: vec![BlError::ValueError(
                "selection observation failed".to_owned(),
            )],
        };

        let diagnostic = observed_glb_error(error).to_string();
        assert!(
            diagnostic
                .contains("GLB export failed at Operation: Value error: export operator failed"),
            "GLB error should retain the primary failure"
        );
        assert!(
            diagnostic.contains("output_path=/tmp/asset.glb"),
            "GLB error should retain the output path"
        );
        assert!(
            diagnostic.contains("output_path_exists=Some(true)"),
            "GLB error should retain output existence observation"
        );
        assert!(
            diagnostic.contains("validated_output=none"),
            "GLB error should report missing validated output"
        );
        assert!(
            diagnostic.contains("Observation error 1: Value error: selection observation failed"),
            "GLB error should retain observation failures"
        );
    }
}
