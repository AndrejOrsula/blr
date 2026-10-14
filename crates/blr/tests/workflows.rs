//! Executable recipe regressions. Each native phase gets a fresh Blender process.

#[allow(dead_code)]
#[path = "../examples/procedural_asset.rs"]
mod procedural_asset;

use blr::{BlError, BlResult, BlendProject, BlenderSession, pyo3::prelude::*};
use std::{ffi::OsString, fs, path::Path, process::Command};
use tempfile::tempdir;

#[path = "test_support/native_child.rs"]
mod native_child;

fn options(output: &Path) -> procedural_asset::Options {
    procedural_asset::Options {
        output: output.to_owned(),
        seed: 7,
        segments: 8,
        radius: 1.0,
        height: 2.0,
        resolution: 64,
    }
}

#[test]
fn invalid_asset_parameters_fail_before_creating_outputs() {
    let root = tempdir().expect("test output root");
    let output = root.path().join("asset");
    for (flag, value) in [
        ("--segments", "2"),
        ("--segments", "65"),
        ("--radius", "NaN"),
        ("--height", "inf"),
        ("--height", "-1"),
        ("--resolution", "1025"),
        ("--seed", "4294967296"),
        ("--unknown", "1"),
    ] {
        let args = [
            OsString::from("--output"),
            output.as_os_str().to_owned(),
            flag.into(),
            value.into(),
        ];
        assert!(
            procedural_asset::Options::parse(args).is_err(),
            "{flag} {value}"
        );
        assert!(!output.exists());
    }
    assert!(procedural_asset::Options::parse([]).is_err());
    assert!(procedural_asset::Options::parse(["--output".into()]).is_err());
    assert!(
        procedural_asset::Options::parse(["--help".into()])
            .expect("help")
            .is_none()
    );
}

#[test]
fn asset_output_collision_preserves_existing_content_before_runtime_startup() -> BlResult<()> {
    let root = tempdir()?;
    let output = root.path().join("existing");
    fs::create_dir(&output)?;
    fs::write(output.join("keep"), "user data")?;
    let result = procedural_asset::run(&options(&output));
    assert!(
        matches!(result, Err(BlError::IoError(ref error))
        if error.kind() == std::io::ErrorKind::AlreadyExists),
        "{result:?}"
    );
    assert_eq!(fs::read_to_string(output.join("keep"))?, "user data");
    assert_eq!(fs::read_dir(output)?.count(), 1);
    Ok(())
}

fn verify_saved_asset(output: &Path, gltf: bool) -> BlResult<()> {
    let session = BlenderSession::initialize()?;
    let _project = if gltf {
        let project = BlendProject::empty(&session)?;
        project.import_default(output.join("asset.glb"))?;
        project
    } else {
        BlendProject::open(&session, output.join("asset.blend"))?
    };
    session.with_python(|access| {
        let py = access.raw_python();
        let globals = blr::pyo3::types::PyDict::new(py);
        globals.set_item("bpy", py.import("bpy")?)?;
        globals.set_item("root", output.to_str().expect("test path is UTF-8"))?;
        globals.set_item("gltf", gltf)?;
        py.run(
            c"
import hashlib, json, math, pathlib
from mathutils import Vector

root = pathlib.Path(root)
manifest = json.loads((root / 'manifest.json').read_text())
assert manifest['schema_version'] == 1
assert manifest['recipe'] == 'procedural_asset'
assert manifest['seed'] == 7
assert manifest['geometry'] == {'vertices': 16, 'triangles': 28}
assert manifest['parameters']['resolution'] == 64
for name, record in manifest['files'].items():
    # The separate texture is deliberately hidden during this fresh-process check.
    path = root / (name + '.hidden' if name == 'checker.png' else name)
    data = path.read_bytes()
    assert len(data) == record['bytes'], name
    assert hashlib.sha256(data).hexdigest() == record['sha256'], name

meshes = [obj for obj in bpy.context.scene.objects if obj.type == 'MESH']
assert len(meshes) == 1
obj = meshes[0]
mesh = obj.data
mesh.calc_loop_triangles()
assert len(mesh.loop_triangles) == 28
points = [obj.matrix_world @ vertex.co for vertex in mesh.vertices]
for axis, expected in enumerate(((-1, 1), (-1, 1), (0, 2))):
    actual = (min(v[axis] for v in points), max(v[axis] for v in points))
    assert all(abs(a-b) < 1e-5 for a,b in zip(actual, expected)), (axis, actual)
assert mesh.uv_layers.active is not None
uvs = [loop.uv[:] for loop in mesh.uv_layers.active.data]
assert len(uvs) == len(mesh.loops)
assert all(math.isfinite(v) and -1e-6 <= v <= 1+1e-6 for uv in uvs for v in uv)
assert len(mesh.materials) == 1
nodes = mesh.materials[0].node_tree.nodes
textures = [n for n in nodes if n.bl_idname == 'ShaderNodeTexImage']
assert len(textures) == 1
texture = textures[0].image
assert texture is not None and tuple(texture.size) == (64,64)
assert texture.packed_file is not None, 'asset requires an external texture'
assert len(set(round(v, 3) for v in texture.pixels[:])) >= 4
assert any(link.from_node == textures[0] and link.to_socket.name == 'Base Color'
           for link in mesh.materials[0].node_tree.links)

if not gltf:
    scene = bpy.context.scene
    assert scene.render.filepath == '//preview.png', scene.render.filepath
    assert texture.filepath == '//checker.png', texture.filepath
    assert scene.render.engine == 'CYCLES'
    assert scene.cycles.device == 'CPU'
    assert scene.cycles.samples == 16
    assert scene.frame_current == manifest['runtime']['frame'] == 1
    assert scene.view_settings.view_transform == manifest['color']['view_transform']
    assert scene.view_settings.look == manifest['color']['look']
    assert scene.camera.data.lens == manifest['camera_lens_mm']
    for actual, recorded in zip(scene.camera.matrix_world, manifest['camera_to_world']):
        assert all(abs(a-b) < 1e-6 for a,b in zip(actual,recorded))

preview = bpy.data.images.load(str(root / 'preview.png'), check_existing=False)
assert tuple(preview.size) == (64,64)
assert preview.channels == 4
pixels = list(preview.pixels)
assert len(pixels) == 64*64*4
assert all(math.isfinite(v) for v in pixels)
foreground = [i for i in range(0,len(pixels),4) if pixels[i+3] > 0.99]
assert 0.05*64*64 < len(foreground) < 0.7*64*64, len(foreground)
assert all(pixels[i*4+3] < 0.01 for i in (0,63,63*64,64*64-1))
colors = [pixels[i:i+3] for i in foreground]
assert max(max(rgb) for rgb in colors) > 0.1, 'black foreground'
assert max(rgb[2] for rgb in colors) - min(rgb[2] for rgb in colors) > 0.1
bpy.data.images.remove(preview)
",
            Some(&globals),
            None,
        )?;
        Ok(())
    })
}

#[test]
#[ignore = "requires a live bpy runtime; each recipe phase runs in a fresh child process"]
fn asset_workflow_reopens_and_roundtrips_in_fresh_processes() -> BlResult<()> {
    const PHASE: &str = "BLR_ASSET_TEST_PHASE";
    const OUTPUT: &str = "BLR_ASSET_TEST_OUTPUT";
    if let Ok(phase) = std::env::var(PHASE) {
        let output = std::env::var_os(OUTPUT).expect("child output directory");
        let output = Path::new(&output);
        return match phase.as_str() {
            "create" => procedural_asset::run(&options(output)),
            "reopen" => verify_saved_asset(output, false),
            "gltf" => verify_saved_asset(output, true),
            "failure" => {
                let result = procedural_asset::run_with_checkpoint(&options(output), |directory| {
                    fs::create_dir(directory.join("preview.png"))?;
                    Ok(())
                });
                assert!(result.is_err(), "rendering into a directory must fail");
                assert!(output.join("asset.glb").is_file());
                assert!(output.join("preview.png").is_dir());
                assert!(!output.join("manifest.json").exists());
                Ok(())
            }
            _ => panic!("unknown recipe test phase"),
        };
    }
    let root = tempdir()?;
    let output = root.path().join("asset");
    for phase in ["create", "reopen", "gltf", "failure"] {
        if phase == "reopen" {
            fs::rename(
                output.join("checker.png"),
                output.join("checker.png.hidden"),
            )?;
        }
        let phase_output = if phase == "failure" {
            root.path().join("partial")
        } else {
            output.clone()
        };
        let child = Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "asset_workflow_reopens_and_roundtrips_in_fresh_processes",
                "--ignored",
                "--nocapture",
            ])
            .env(PHASE, phase)
            .env(OUTPUT, phase_output)
            .output()?;
        native_child::assert_passed(
            &child,
            "asset_workflow_reopens_and_roundtrips_in_fresh_processes",
            phase,
        )
        .unwrap_or_else(|error| panic!("{error}"));
    }
    Ok(())
}
