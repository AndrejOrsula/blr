#[expect(
    dead_code,
    reason = "this target uses only part of the included example, never its `main`"
)]
#[path = "../examples/geometry_nodes.rs"]
mod recipe;
mod workflow_support;

use blr::prelude::*;
use std::{fs, path::Path};

#[test]
fn node_recipe_rejects_output_collisions_before_startup() -> BlResult<()> {
    let root = tempfile::tempdir()?;
    fs::write(root.path().join("keep"), "user data")?;
    for (output, kind) in workflow_support::colliding_outputs(root.path()) {
        let options = recipe::Options::parse(workflow_support::args(&output))?.expect("options");
        let error = recipe::run(&options).expect_err("a colliding output must be rejected");
        workflow_support::assert_output_rejected(&error, &output, kind);
    }
    assert_eq!(fs::read_to_string(root.path().join("keep"))?, "user data");
    assert_eq!(fs::read_dir(root.path())?.count(), 1);
    Ok(())
}

fn verify(output: &Path, gltf: bool, height: f64) -> BlResult<()> {
    let session = BlenderSession::initialize()?;
    let _project = if gltf {
        let project = BlendProject::empty(&session)?;
        project.import_default(output.join("asset.glb"))?;
        project
    } else {
        BlendProject::open(&session, output.join("asset.blend"))?
    };
    session.with_python(|access| {
        let object = Object::from_name(access, "ProceduralAsset")?;
        let graph = bpy::evaluated_depsgraph_get(access.raw_python())?;
        // A failing reader must release its temporary, allowing immediate reacquisition.
        let failure: BlResult<()> = object.with_evaluated_mesh(access, &graph, false, |_, _| {
            Err(BlError::ValueError("reader failed".into()))
        });
        assert!(
            matches!(&failure, Err(BlError::ValueError(message)) if message == "reader failed"),
            "the reader's own error must be returned unchanged after cleanup: {failure:?}"
        );
        object.with_evaluated_mesh(access, &graph, false, |access, mesh| {
            let points = mesh.positions(access)?;
            if !gltf {
                assert_eq!(points.len(), 41);
            }
            assert_eq!(mesh.triangles(access)?.len(), 64);
            for (axis, (low, high)) in [(-1.0, 1.0), (-1.0, 1.0), (0.0, height)]
                .into_iter()
                .enumerate()
            {
                let min = points
                    .iter()
                    .map(|point| f64::from(point[axis]))
                    .fold(f64::INFINITY, f64::min);
                let max = points
                    .iter()
                    .map(|point| f64::from(point[axis]))
                    .fold(f64::NEG_INFINITY, f64::max);
                assert!(
                    (min - low).abs() < 1e-5 && (max - high).abs() < 1e-5,
                    "axis {axis}: {min}..{max}"
                );
            }
            Ok(())
        })
    })?;
    workflow_support::verify(
        &session,
        output,
        c"
assert manifest['recipe'] == 'geometry_nodes'
assert manifest['geometry'] == {'vertices': 41, 'triangles': 64}
obj = bpy.data.objects['ProceduralAsset']
assert len(obj.data.materials) == 1
assert obj.data.uv_layers.active is not None
assert all(abs(p.normal.length-1) < 1e-5 for p in obj.data.polygons)
pixels('preview.png')
",
    )
}

#[test]
#[ignore = "requires a live bpy runtime; recipe phases run in fresh child processes"]
fn nodes_workflow_evaluates_reopens_and_exports_both_variants() -> BlResult<()> {
    if let Ok(phase) = std::env::var("BLR_WORKFLOW_PHASE") {
        let output = std::env::var_os("BLR_WORKFLOW_OUTPUT").expect("output");
        let output = Path::new(&output);
        let options = recipe::Options::parse(workflow_support::args(output))?.expect("options");
        return match phase.as_str() {
            "create" => recipe::run(&options),
            "low" => verify(&output.join("low"), false, 1.0),
            "high" => verify(&output.join("high"), false, 2.0),
            "low_glb" => verify(&output.join("low"), true, 1.0),
            "high_glb" => verify(&output.join("high"), true, 2.0),
            "failure" => {
                let failure = recipe::run_with_checkpoint(&options, |directory| {
                    fs::create_dir(directory.join("preview.png"))?;
                    Ok(())
                });
                workflow_support::assert_render_to_directory_failed(
                    &failure.expect_err("rendering onto a directory must fail"),
                );
                assert!(output.join("low/asset.glb").is_file());
                assert!(!output.join("low/manifest.json").exists());
                assert!(!output.join("manifest.json").exists());
                Ok(())
            }
            _ => panic!("unknown phase"),
        };
    }
    let root = tempfile::tempdir()?;
    for phase in ["create", "low", "high", "low_glb", "high_glb", "failure"] {
        let output = root.path().join(if phase == "failure" {
            "partial"
        } else {
            "nodes"
        });
        workflow_support::child(
            "nodes_workflow_evaluates_reopens_and_exports_both_variants",
            phase,
            &output,
        )?;
    }
    Ok(())
}
