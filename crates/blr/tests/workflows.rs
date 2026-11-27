//! Executable recipe regressions. Each native phase gets a fresh Blender process.

#[expect(
    dead_code,
    reason = "this target uses only part of the included example, never its `main`"
)]
#[path = "../examples/procedural_asset.rs"]
mod procedural_asset;

use blr::prelude::PyObjectBase;
use blr::{BlError, BlResult, BlendProject, BlenderSession, Image, ImageExt};
use pyo3::types::{PyAnyMethods, PyDict};
use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;
use std::{env, fs};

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
    let root = tempfile::tempdir().expect("test output root");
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
        assert!(
            !output.exists(),
            "invalid {flag} {value} must not create output"
        );
    }
    assert!(
        procedural_asset::Options::parse([]).is_err(),
        "empty arguments are rejected"
    );
    assert!(
        procedural_asset::Options::parse(["--output".into()]).is_err(),
        "missing output value is rejected"
    );
    assert!(
        procedural_asset::Options::parse(["--help".into()])
            .expect("help")
            .is_none(),
        "help parsing returns no options"
    );
}

#[test]
fn asset_output_collision_preserves_existing_content_before_runtime_startup() -> BlResult<()> {
    let root = tempfile::tempdir()?;
    let output = root.path().join("existing");
    fs::create_dir(&output)?;
    fs::write(output.join("keep"), "user data")?;
    let result = procedural_asset::run(&options(&output));
    assert!(
        matches!(result, Err(BlError::IoError(ref error))
        if error.kind() == ErrorKind::AlreadyExists),
        "{result:?}"
    );
    assert_eq!(fs::read_to_string(output.join("keep"))?, "user data");
    assert_eq!(fs::read_dir(output)?.count(), 1);
    Ok(())
}

#[expect(
    clippy::too_many_lines,
    reason = "the fresh-process asset checks are one embedded Python verification script"
)]
fn verify_saved_asset(output: &Path, gltf: bool) -> BlResult<()> {
    use pyo3::types::PyDictMethods;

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
        let globals = PyDict::new(py);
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
links = mesh.materials[0].node_tree.links
assert any(link.from_node.as_pointer() == textures[0].as_pointer()
           and link.to_socket.name == 'Base Color' for link in links), [
    (link.from_node.name, link.from_node.as_pointer(), link.to_socket.name,
     textures[0].as_pointer()) for link in links
]

encoded = bpy.data.images.load(str(root / 'checker.png.hidden'), check_existing=False)
assert encoded.colorspace_settings.name == 'sRGB'
png_pixels = list(encoded.pixels)
assert len(png_pixels) == 64*64*4
bpy.data.images.remove(encoded)

if not gltf:
    scene = bpy.context.scene
    # The generated image must be the material's image; loading checker.png again would leave a
    # second image datablock in the saved scene. The external file is hidden in this phase, so the
    # decoded pixels also prove that packing preserved the image through the .blend roundtrip.
    asset_images = [image for image in bpy.data.images if image.name != 'Render Result']
    assert len(asset_images) == 1, [image.name for image in asset_images]
    assert texture.name == 'CheckerSource', texture.name
    assert texture.is_float
    assert texture.colorspace_settings.name == 'Linear Rec.709'
    packed_pixels = list(texture.pixels)
    assert len(png_pixels) == len(packed_pixels) == 64*64*4
    max_png_delta = max(abs(a-b) for a,b in zip(packed_pixels, png_pixels))
    assert max_png_delta <= 2e-5, max_png_delta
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
else:
    # Compare linear values after converting RGB back to sRGB code values. This gives the
    # 8-bit PNG's half-step quantization tolerance without a fixed linear-space epsilon.
    def linear_to_srgb(value):
        return 12.92 * value if value <= 0.0031308 else 1.055 * value ** (1 / 2.4) - 0.055

    glb_pixels = texture.pixels
    assert len(glb_pixels) == len(png_pixels) == 64*64*4
    tolerance = 0.5 / 255 + 1e-6
    for index, (actual, expected) in enumerate(zip(glb_pixels, png_pixels)):
        actual = actual if index % 4 == 3 else linear_to_srgb(actual)
        expected = expected if index % 4 == 3 else linear_to_srgb(expected)
        delta = abs(actual - expected)
        assert delta <= tolerance, (
            f'GLB texture differs from checker.png at component {index}: '
            f'{actual} vs {expected} (delta {delta}, tolerance {tolerance})'
        )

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

#[derive(Debug, PartialEq)]
struct CheckerImageState {
    material_pointer: u64,
    image_count: usize,
    packed: bool,
    filepath: String,
    source_pointer: u64,
}

fn checker_image_state(
    session: &BlenderSession,
    source_image: &Image,
) -> BlResult<CheckerImageState> {
    use pyo3::types::PyDictMethods;

    session.with_python(|access| {
        let py = access.raw_python();
        let globals = PyDict::new(py);
        globals.set_item("bpy", py.import("bpy")?)?;
        globals.set_item("source_image", source_image.bind(py))?;
        py.run(
            c"
material = bpy.data.materials['CheckerMaterial']
texture = next(node for node in material.node_tree.nodes
               if node.bl_idname == 'ShaderNodeTexImage')
image = texture.image
image_state = (
    image.as_pointer() if image else 0,
    len(bpy.data.images),
    image.packed_file is not None if image else False,
    image.filepath if image else '',
    source_image.as_pointer(),
)
",
            Some(&globals),
            None,
        )?;
        let (material_pointer, image_count, packed, filepath, source_pointer) =
            py.eval(c"image_state", Some(&globals), None)?.extract()?;
        Ok(CheckerImageState {
            material_pointer,
            image_count,
            packed,
            filepath,
            source_pointer,
        })
    })
}

fn verify_export_error_restores_checker(output: &Path) -> BlResult<()> {
    let session = BlenderSession::initialize()?;
    let _project = BlendProject::open(&session, output.join("asset.blend"))?;
    let source_image = session.with_python(|access| {
        Image::try_from_name(access, "CheckerSource")?
            .ok_or_else(|| BlError::ValueError("missing CheckerSource image".to_owned()))
    })?;
    let checker_path = output.join("checker.png.hidden");
    let before = checker_image_state(&session, &source_image)?;
    assert_eq!(
        before.material_pointer, before.source_pointer,
        "the saved material must reference CheckerSource"
    );
    assert!(
        before.packed,
        "source image must remain packed before export"
    );
    assert_eq!(
        before.filepath, "//checker.png",
        "the packed checker path must be relative to the saved scene"
    );
    let export: BlResult<()> =
        procedural_asset::export_with_checker_image(&session, &source_image, &checker_path, || {
            let alternate = checker_image_state(&session, &source_image)?;
            assert_ne!(
                alternate.material_pointer, before.material_pointer,
                "callback must see alternate image"
            );
            assert_eq!(
                alternate.image_count,
                before.image_count + 1,
                "temporary PNG must be owned"
            );
            assert!(!alternate.packed, "alternate PNG must be file-backed");
            assert_eq!(
                Path::new(&alternate.filepath).canonicalize()?,
                checker_path.canonicalize()?,
                "the exporter must read the saved checker PNG"
            );
            Err(BlError::ValueError("sentinel exporter failure".to_owned()))
        });
    assert!(
        matches!(export, Err(BlError::ValueError(ref message)) if message == "sentinel exporter failure"),
        "export helper must return the original exporter error: {export:?}"
    );
    let after = checker_image_state(&session, &source_image)?;
    assert_eq!(
        after, before,
        "packed image and datablock inventory must restore"
    );
    Ok(())
}

#[test]
#[ignore = "requires a live bpy runtime; each recipe phase runs in a fresh child process"]
fn asset_workflow_reopens_and_roundtrips_in_fresh_processes() -> BlResult<()> {
    const PHASE: &str = "BLR_ASSET_TEST_PHASE";
    const OUTPUT: &str = "BLR_ASSET_TEST_OUTPUT";
    if let Ok(phase) = env::var(PHASE) {
        let output = env::var_os(OUTPUT).expect("child output directory");
        let output = Path::new(&output);
        return match phase.as_str() {
            "create" => procedural_asset::run(&options(output)),
            "reopen" => verify_saved_asset(output, false),
            "gltf" => verify_saved_asset(output, true),
            "export-failure" => verify_export_error_restores_checker(output),
            "failure" => {
                let result = procedural_asset::run_with_checkpoint(&options(output), |directory| {
                    fs::create_dir(directory.join("preview.png"))?;
                    Ok(())
                });
                assert!(result.is_err(), "rendering into a directory must fail");
                assert!(
                    output.join("asset.glb").is_file(),
                    "partial workflow keeps the glb artifact"
                );
                assert!(
                    output.join("preview.png").is_dir(),
                    "failed render leaves preview path as directory"
                );
                assert!(
                    !output.join("manifest.json").exists(),
                    "failed workflow does not write manifest"
                );
                Ok(())
            }
            _ => panic!("unknown recipe test phase"),
        };
    }
    let root = tempfile::tempdir()?;
    let output = root.path().join("asset");
    for phase in ["create", "reopen", "export-failure", "gltf", "failure"] {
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
        let child = Command::new(env::current_exe()?)
            .args([
                "--exact",
                "asset_workflow_reopens_and_roundtrips_in_fresh_processes",
                "--ignored",
                "--nocapture",
            ])
            .env(PHASE, phase)
            .env(OUTPUT, phase_output)
            .output()?;
        if phase == "create" {
            let stdout = String::from_utf8_lossy(&child.stdout);
            let stderr = String::from_utf8_lossy(&child.stderr);
            assert!(
                !stdout.contains("ERROR: Image \"\" not available. Keeping packed image")
                    && !stderr.contains("ERROR: Image \"\" not available. Keeping packed image"),
                "Blender emitted the packed-image lookup diagnostic during shutdown:\n{stdout}{stderr}"
            );
        }
        native_child::assert_passed(
            &child,
            "asset_workflow_reopens_and_roundtrips_in_fresh_processes",
            phase,
        )
        .unwrap_or_else(|error| panic!("{error}"));
    }
    Ok(())
}
