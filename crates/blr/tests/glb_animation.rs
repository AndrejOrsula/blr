//! Native-process coverage for animated observed GLB export and import.

use blr::gltf::GlbPreset;
use blr::import::GltfImporter;
use blr::pyo3::types::PyAnyMethods;
use blr::pyo3::{PyResult, Python};
use blr::{BlendProject, BlenderSession};
use std::cmp;

const TRANSFORM_TOLERANCE: f64 = 1e-4;
const GEOMETRY_TOLERANCE: f64 = 1e-4;

#[derive(Debug)]
struct EvaluatedMesh {
    matrix_world: Vec<Vec<f64>>,
    world_vertices: Vec<[f64; 3]>,
}

fn observe_mesh(session: &BlenderSession, name: &str, frame: i32) -> EvaluatedMesh {
    session
        .with_python(|access| {
            let py = access.raw_python();
            let bpy = py.import("bpy")?;
            let scene = bpy.getattr("context")?.getattr("scene")?;
            scene.call_method1("frame_set", (frame,))?;
            bpy.getattr("context")?
                .getattr("view_layer")?
                .call_method0("update")?;

            let object = bpy.getattr("data")?.getattr("objects")?.get_item(name)?;
            let depsgraph = bpy
                .getattr("context")?
                .call_method0("evaluated_depsgraph_get")?;
            let evaluated = object.call_method1("evaluated_get", (depsgraph,))?;
            let matrix_world = evaluated
                .getattr("matrix_world")?
                .extract::<Vec<Vec<f64>>>()?;
            let mesh = evaluated.call_method0("to_mesh")?;
            let vertices = mesh.getattr("vertices")?;
            let world_vertices = vertices
                .try_iter()?
                .map(|vertex| {
                    let vertex = vertex?;
                    let world = evaluated
                        .getattr("matrix_world")?
                        .call_method1("__matmul__", (vertex.getattr("co")?,))?;
                    world.extract::<[f64; 3]>()
                })
                .collect::<PyResult<Vec<_>>>()?;
            evaluated.call_method0("to_mesh_clear")?;
            Ok(EvaluatedMesh {
                matrix_world,
                world_vertices,
            })
        })
        .unwrap_or_else(|error| panic!("observe {name} at frame {frame}: {error}"))
}

fn assert_close(actual: f64, expected: f64, tolerance: f64, context: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{context}: actual {actual}, expected {expected}, tolerance {tolerance}"
    );
}

fn assert_mesh_close(actual: &EvaluatedMesh, expected: &EvaluatedMesh, frame: i32) {
    let unique_vertices = |vertices: &[[f64; 3]]| {
        let mut unique = vertices.to_vec();
        unique.sort_by(|left, right| {
            left.iter()
                .zip(right)
                .find_map(|(left, right)| {
                    let order = left.total_cmp(right);
                    (order != cmp::Ordering::Equal).then_some(order)
                })
                .unwrap_or(cmp::Ordering::Equal)
        });
        unique.dedup_by(|left, right| {
            left.iter()
                .zip(right.iter())
                .all(|(left, right)| (left - right).abs() <= GEOMETRY_TOLERANCE)
        });
        unique
    };
    let actual_vertices = unique_vertices(&actual.world_vertices);
    let expected_vertices = unique_vertices(&expected.world_vertices);
    assert_eq!(
        actual_vertices.len(),
        expected_vertices.len(),
        "frame {frame} unique vertex count"
    );
    for (row, (actual_row, expected_row)) in actual
        .matrix_world
        .iter()
        .zip(&expected.matrix_world)
        .enumerate()
    {
        for (column, (actual, expected)) in actual_row.iter().zip(expected_row).enumerate() {
            assert_close(
                *actual,
                *expected,
                TRANSFORM_TOLERANCE,
                &format!("frame {frame} matrix_world[{row}][{column}]"),
            );
        }
    }
    for (vertex_index, (actual, expected)) in
        actual_vertices.iter().zip(&expected_vertices).enumerate()
    {
        for axis in 0..3 {
            assert_close(
                actual[axis],
                expected[axis],
                GEOMETRY_TOLERANCE,
                &format!("frame {frame} vertex {vertex_index} axis {axis}"),
            );
        }
    }
}

fn assert_linear_midpoint(mesh: &EvaluatedMesh) {
    let expected = [
        [0.939_372_712_847_379, -0.342_897_807_455_451, 0.0, 1.0],
        [0.342_897_807_455_451, 0.939_372_712_847_379, 0.0, 0.5],
        [0.0, 0.0, 1.0, 0.25],
        [0.0, 0.0, 0.0, 1.0],
    ];
    for (row, (actual_row, expected_row)) in mesh.matrix_world.iter().zip(expected).enumerate() {
        for (column, (actual, expected)) in actual_row.iter().zip(expected_row).enumerate() {
            assert_close(
                *actual,
                expected,
                TRANSFORM_TOLERANCE,
                &format!("linear midpoint matrix_world[{row}][{column}]"),
            );
        }
    }
}

#[test]
#[ignore = "requires the pinned live Blender runtime"]
#[allow(
    clippy::float_cmp,
    reason = "a fresh document's unit scale is exactly Blender's 1.0 default"
)]
#[expect(
    clippy::too_many_lines,
    reason = "linear live-Blender scenario reads clearest as one sequence"
)]
fn animated_scene_preset_roundtrips_evaluated_transforms_and_geometry() {
    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py).expect("attached Blender session");
        let project = BlendProject::empty(&session).expect("empty Blender project");
        let directory = tempfile::tempdir().expect("temporary directory");
        let glb = directory.path().join("animated.glb");

        session
            .with_python(|access| {
                access.raw_python().run(
                    cr"import bpy
scene = bpy.context.scene
scene.frame_start = 1
scene.frame_end = 5
scene.frame_set(1)
scene.unit_settings.scale_length = 0.01
mesh = bpy.data.meshes.new('E09AnimatedMesh')
mesh.from_pydata([(-0.5, -0.5, -0.5), (0.5, -0.5, -0.5), (0.5, 0.5, -0.5), (-0.5, 0.5, -0.5), (-0.5, -0.5, 0.5), (0.5, -0.5, 0.5), (0.5, 0.5, 0.5), (-0.5, 0.5, 0.5)], [], [(0, 1, 2, 3), (4, 7, 6, 5), (0, 4, 5, 1), (1, 5, 6, 2), (2, 6, 7, 3), (4, 0, 3, 7)])
mesh.update()
obj = bpy.data.objects.new('E09Animated', mesh)
bpy.context.collection.objects.link(obj)
for frame, location, angle in [(1, (0.0, 0.0, 0.0), 0.0), (3, (2.0, 1.0, 0.5), 0.7), (5, (4.0, 0.0, 1.0), 1.4)]:
    obj.location = location
    obj.rotation_euler = (0.0, 0.0, angle)
    obj.keyframe_insert(data_path='location', frame=frame, group='E09 linear motion')
    obj.keyframe_insert(data_path='rotation_euler', frame=frame, group='E09 linear motion')
action = obj.animation_data.action
for layer in action.layers:
    for strip in layer.strips:
        channelbag = strip.channelbag(obj.animation_data.action_slot)
        for curve in channelbag.fcurves:
            for point in curve.keyframe_points:
                point.interpolation = 'LINEAR'
obj.select_set(True)
bpy.context.view_layer.objects.active = obj
",
                    None,
                    None,
                )?;
                Ok(())
            })
            .expect("author linearly animated mesh fixture");

        // Frame 2 is deliberately unkeyed: it must be evaluated between the frame 1 and 3 keys.
        let expected = [1, 2, 3, 5]
            .into_iter()
            .map(|frame| (frame, observe_mesh(&session, "E09Animated", frame)))
            .collect::<Vec<_>>();
        assert_linear_midpoint(&expected[1].1);
        let blend = directory.path().join("animated-source.blend");
        project.save(&blend).expect("save animated source scene");
        let project = BlendProject::open(&session, &blend).expect("reopen animated source scene");
        let exported = project
            .export_glb_observed(&GlbPreset::AnimatedScene.exporter(), &glb)
            .expect("observed animated GLB export");
        assert_eq!(exported.selected_candidates.len(), 1);
        assert_eq!(exported.selected_candidates[0].name, "E09Animated");
        assert!(
            (exported.scene_unit_scale - 0.01).abs() < 1e-6,
            "animated export reports the source scene unit scale"
        );
        assert!(
            exported
                .coordinate_policy
                .contains("export ignores scene scale_length"),
            "animated export reports its coordinate policy"
        );
        let output_file = exported
            .output_file
            .as_ref()
            .expect("export reports output file");
        assert_eq!(output_file.version, 2);
        assert_eq!(exported.output_path_exists, Some(true));
        let export_selection = exported
            .final_selection
            .as_ref()
            .expect("export reports final selection");
        assert_eq!(export_selection.len(), 1);
        assert!(glb.is_file(), "animated GLB file was created");

        let imported_project = BlendProject::empty(&session).expect("fresh import document");
        let imported = imported_project
            .import_glb_observed(&GltfImporter::default(), &glb)
            .expect("observed animated GLB import");
        let Some(created) = &imported.created_objects else {
            panic!("import missing objects")
        };
        assert_eq!(created.len(), 1);
        assert_eq!(created[0].name, "E09Animated");
        assert_eq!(created[0].object_type, "MESH");
        assert_eq!(imported.scene_unit_scale_before, 1.0);
        assert_eq!(imported.scene_unit_scale_after, Some(1.0));
        let Some(import_selection) = &imported.final_selection else {
            panic!("import reports no final selection")
        };
        assert!(
            import_selection
                .iter()
                .any(|object| object.name == "E09Animated"),
            "animated import final selection contains the imported object"
        );

        for (frame, expected_mesh) in expected {
            let actual = observe_mesh(&session, "E09Animated", frame);
            assert_mesh_close(&actual, &expected_mesh, frame);
            if frame == 2 {
                assert_linear_midpoint(&actual);
            }
        }
    });
}
