//! Runs the `camera_turntable` example recipe as a workflow regression: its output preflight
//! rejects path collisions before Blender starts, and the live run reopens the keyed poses and
//! reproduces the rendered pixels.

#[expect(
    dead_code,
    reason = "this target uses only part of the included example, never its `main`"
)]
#[path = "../examples/camera_turntable.rs"]
mod recipe;
mod workflow_support;

use blr::project::BlendProject;
use blr::result::BlResult;
use blr::runtime::BlenderSession;
use std::path::Path;
use std::{env, fs};

#[test]
fn turntable_rejects_output_collisions_before_startup() -> BlResult<()> {
    let root = tempfile::tempdir()?;
    fs::write(root.path().join("keep"), "user data")?;
    for (output, kind) in workflow_support::colliding_outputs(root.path()) {
        let options = recipe::Options::parse(workflow_support::args(&output))?.expect("options");
        let error = recipe::run(&options).expect_err("a colliding output must be rejected");
        workflow_support::assert_output_rejected(&error, &output, kind);
    }
    assert_eq!(
        fs::read_to_string(root.path().join("keep"))?,
        "user data",
        "collision rejection preserves the existing file contents"
    );
    assert_eq!(
        fs::read_dir(root.path())?.count(),
        1,
        "collision rejection leaves the output directory unchanged"
    );
    Ok(())
}

fn verify(output: &Path) -> BlResult<()> {
    let session = BlenderSession::initialize()?;
    let _project = BlendProject::open(&session, output.join("asset.blend"))?;
    workflow_support::verify(
        &session,
        output,
        c"
assert manifest['recipe'] == 'camera_turntable'
scene = bpy.context.scene
assert (scene.frame_start, scene.frame_end, scene.render.fps) == (1,8,8)
assert scene.frame_current == 1
assert scene.render.filepath == '//frames/frame-####'
assert len(manifest['frames']) == manifest['frame_count'] == 8
images = []
for frame, pose in enumerate(manifest['frames'], 1):
    assert pose['frame'] == frame
    scene.frame_set(frame)
    for actual, expected in zip(scene.camera.matrix_world, pose['camera_to_world']):
        assert all(abs(a-b) < 1e-6 for a,b in zip(actual,expected)), frame
    location = scene.camera.matrix_world.translation
    assert abs(location.z-4.2) < 1e-5
    assert abs(math.hypot(location.x,location.y) - 2*math.hypot(1.8,2.6)) < 1e-5
    images.append(pixels(pose['file']))
assert sum(abs(a-b) for a,b in zip(images[0],images[4])) / len(images[0]) > 0.005
scene.frame_set(3)
scene.render.filepath = str(root / 'reproduced.png')
bpy.ops.render.render(write_still=True)
reproduced = pixels('reproduced.png')
errors = [abs(a-b) for a,b in zip(reproduced,images[2])]
assert max(errors) <= 2/255, max(errors)
assert sum(errors)/len(errors) <= 0.25/255
",
    )
}

#[test]
#[ignore = "requires a live bpy runtime; recipe phases run in fresh child processes"]
fn turntable_workflow_reopens_keyed_poses_and_reproduces_pixels() -> BlResult<()> {
    if let Ok(phase) = env::var("BLR_WORKFLOW_PHASE") {
        let output = env::var_os("BLR_WORKFLOW_OUTPUT").expect("output");
        let output = Path::new(&output);
        let options = recipe::Options::parse(workflow_support::args(output))?.expect("options");
        return match phase.as_str() {
            "create" => recipe::run(&options),
            "reopen" => verify(output),
            "failure" => {
                let failure = recipe::run_with_checkpoint(&options, |directory, frame| {
                    if frame == 3 {
                        fs::create_dir(directory.join("frames/frame-0003.png"))?;
                    }
                    Ok(())
                });
                workflow_support::assert_render_to_directory_failed(
                    &failure.expect_err("rendering onto a directory must fail"),
                );
                assert!(
                    output.join("frames/frame-0002.png").is_file(),
                    "the frame before the render failure remains available"
                );
                assert!(
                    output.join("frames/frame-0003.png").is_dir(),
                    "the injected frame-three directory remains after the failure"
                );
                assert!(
                    !output.join("manifest.json").exists(),
                    "a failed render does not publish the manifest"
                );
                Ok(())
            }
            _ => panic!("unknown phase"),
        };
    }
    let root = tempfile::tempdir()?;
    for phase in ["create", "reopen", "failure"] {
        let output = root.path().join(if phase == "failure" {
            "partial"
        } else {
            "turntable"
        });
        workflow_support::child(
            "turntable_workflow_reopens_keyed_poses_and_reproduces_pixels",
            phase,
            &output,
        )?;
    }
    Ok(())
}
