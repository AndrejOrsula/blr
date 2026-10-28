//! Eight keyed camera poses around the asymmetric procedural asset; CPU PNGs and a saved scene.

#[expect(
    dead_code,
    reason = "this target uses only part of the included example, never its `main`"
)]
mod procedural_asset;

use blr::export::GltfExporter;
use blr::project::BlendProject;
use blr::pyo3::types::PyList;
use blr::result::BlResult;
use blr::runtime::BlenderSession;
use blr::types::Object;
pub(crate) use procedural_asset::Options;
use std::fs;
use std::path::Path;
use std::process::ExitCode;

pub(crate) const FRAME_COUNT: i32 = 8;

pub(crate) fn run(options: &Options) -> BlResult<()> {
    run_with_checkpoint(options, |_, _| Ok(()))
}

#[expect(
    clippy::too_many_lines,
    reason = "the example reads as one linear scene, keyframe, render and export walkthrough"
)]
pub(crate) fn run_with_checkpoint(
    options: &Options,
    mut before_render: impl FnMut(&Path, i32) -> BlResult<()>,
) -> BlResult<()> {
    use blr::prelude::PyObjectBase;
    use blr::raw::blr_sys::bpy::types::{ImageMethods, ObjectMethods};
    use blr::types::{ObjectExt, SceneExt};
    use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods, PyListMethods};

    options.validate()?;
    fs::create_dir(&options.output)?;
    let output = fs::canonicalize(&options.output)?;
    fs::create_dir(output.join("frames"))?;
    let session = BlenderSession::initialize()?;
    let project = BlendProject::empty(&session)?;
    let (scene, texture) =
        session.with_python(|access| procedural_asset::author_scene(access, options, &output))?;
    session.with_python(|access| {
        let py = access.raw_python();
        let camera = scene
            .active_camera(access)?
            .ok_or_else(|| procedural_asset::invalid("missing camera"))?;
        let sun = Object::from_name(access, "AssetSun")?;
        let extent = options.height.max(2.0 * options.radius);
        let start_angle = (-2.6_f64).atan2(1.8);
        for frame in 1..=FRAME_COUNT {
            let angle =
                start_angle + std::f64::consts::TAU * f64::from(frame - 1) / f64::from(FRAME_COUNT);
            let radius = extent * 1.8_f64.hypot(2.6);
            let location = [
                radius * angle.cos(),
                radius * angle.sin(),
                options.height * 0.5 + extent * 1.6,
            ];
            let direction = [
                -location[0],
                -location[1],
                options.height * 0.5 - location[2],
            ];
            let rotation: [f64; 4] = py
                .import("mathutils")?
                .getattr("Vector")?
                .call1((direction,))?
                .call_method1("to_track_quat", ("-Z", "Y"))?
                .extract()?;
            camera.set_location(py, &location)?;
            camera.bind(py).setattr("rotation_mode", "QUATERNION")?;
            camera.set_rotation_quaternion(py, &rotation)?;
            let inserted = camera.keyframe_transform_for_rotation_mode(access, Some(frame))?;
            if !inserted.all_inserted() {
                return Err(procedural_asset::invalid(
                    "camera keyframe insertion returned false",
                ));
            }
            // A camera-aligned sun makes all eight views useful; each rendered pose is keyed.
            let light_rotation: [f64; 3] = py
                .import("mathutils")?
                .getattr("Quaternion")?
                .call1((rotation,))?
                .call_method0("to_euler")?
                .extract()?;
            sun.set_rotation_euler(py, &light_rotation)?;
            let light_inserted = sun.keyframe_transform_for_rotation_mode(access, Some(frame))?;
            if !light_inserted.all_inserted() {
                return Err(procedural_asset::invalid(
                    "light keyframe insertion returned false",
                ));
            }
        }
        scene.set_frame_range(access, 1, FRAME_COUNT)?;
        scene
            .bind(py)
            .getattr("render")?
            .setattr("fps", FRAME_COUNT)?;
        Ok(())
    })?;
    project.export(
        &GltfExporter {
            use_selection: true,
            ..GltfExporter::default()
        },
        output.join("asset.glb"),
    )?;
    let mut matrices = Vec::<Vec<Vec<f64>>>::new();
    for frame in 1..=FRAME_COUNT {
        before_render(&output, frame)?;
        let matrix = session.with_python(|access| {
            scene.set_frame(access, frame)?;
            scene.render_to_file(access, &output.join(format!("frames/frame-{frame:04}.png")))?;
            let py = access.raw_python();
            Ok(scene
                .active_camera(access)?
                .ok_or_else(|| procedural_asset::invalid("missing camera"))?
                .bind(py)
                .getattr("matrix_world")?
                .extract()?)
        })?;
        matrices.push(matrix);
    }
    fs::copy(
        output.join("frames/frame-0001.png"),
        output.join("preview.png"),
    )?;
    session.with_python(|access| {
        scene.set_frame(access, 1)?;
        scene.set_render_filepath(access, Path::new("//frames/frame-####"))?;
        texture.set_filepath(access.raw_python(), "//checker.png")?;
        Ok(())
    })?;
    project.save(output.join("asset.blend"))?;
    session.with_python(|access| {
        let py = access.raw_python();
        let record = procedural_asset::manifest_record(access, options, &output, &scene)?;
        record.set_item("recipe", "camera_turntable")?;
        record.set_item("frame_count", FRAME_COUNT)?;
        record.set_item("fps", FRAME_COUNT)?;
        record.set_item("lighting", "sun orientation keyed to camera; fixed world")?;
        let source = record
            .get_item("source")?
            .ok_or_else(|| procedural_asset::invalid("missing source"))?;
        source.set_item(
            "shared_recipe_sha256",
            procedural_asset::sha256(py, include_bytes!("procedural_asset.rs"))?,
        )?;
        source.set_item(
            "recipe_sha256",
            procedural_asset::sha256(py, include_bytes!("camera_turntable.rs"))?,
        )?;
        let files = record
            .get_item("files")?
            .ok_or_else(|| procedural_asset::invalid("missing files"))?;
        let frames = PyList::empty(py);
        for (frame, matrix) in (1..=FRAME_COUNT).zip(matrices) {
            let name = format!("frames/frame-{frame:04}.png");
            let file = procedural_asset::file_record(py, &output, &name, "image/png")?;
            file.set_item("size", [options.resolution; 2])?;
            files.set_item(&name, file)?;
            let pose = PyDict::new(py);
            pose.set_item("frame", frame)?;
            pose.set_item("file", name)?;
            pose.set_item("camera_to_world", matrix)?;
            frames.append(pose)?;
        }
        record.set_item("frames", frames)?;
        procedural_asset::write_manifest(&output, &record)
    })
}

fn main() -> ExitCode {
    let help = procedural_asset::help(
        "camera_turntable",
        "Prism sides",
        "Bottom radius",
        "Square frame size",
    );
    match Options::parse(std::env::args_os().skip(1)) {
        Ok(None) => {
            println!("{help}\nCreates eight keyed orbit frames at 8 fps.");
            ExitCode::SUCCESS
        }
        Ok(Some(options)) => match run(&options) {
            Ok(()) => {
                println!("Created {}", options.output.display());
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!(
                    "{error}\nPartial outputs remain in {}",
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
