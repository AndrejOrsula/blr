//! Native-process coverage for the observed GLB project workflow.

use blr::gltf::{GlbConversionStage, GlbPreset};
use blr::import::GltfImporter;
use blr::{BlError, BlendProject, BlenderSession};
use pyo3::types::PyAnyMethods;
use pyo3::{PyResult, Python};
use std::ffi::CString;
use std::fs;

fn component(matrix: &[Vec<f64>], row: usize, column: usize) -> f64 {
    matrix[row][column]
}

#[test]
#[ignore = "requires the pinned live Blender runtime"]
#[expect(
    clippy::too_many_lines,
    reason = "linear live-Blender export, import and readback scenario reads best as one sequence"
)]
#[allow(
    clippy::float_cmp,
    reason = "the default unit scale 1.0 is stored exactly, so exact equality is the contract"
)]
fn observed_glb_export_import_preserves_supported_triangle_data() {
    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py).expect("attached Blender session");
        let project = BlendProject::empty(&session).expect("empty Blender project");
        let directory = tempfile::tempdir().expect("temporary directory");
        let glb = directory.path().join("observed.glb");

        session
            .with_python(|access| {
                let py = access.raw_python();
                py.run(
                    cr"import bpy
mesh = bpy.data.meshes.new('E09TriangleMesh')
mesh.from_pydata([(0, 0, 0), (1, 0, 0), (0, 1, 0)], [], [(0, 1, 2)])
mesh.update()
uv = mesh.uv_layers.new(name='UVMap')
for loop, coord in zip(uv.data, [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0)]):
    loop.uv = coord
material = bpy.data.materials.new('E09Material')
material.diffuse_color = (0.2, 0.4, 0.8, 1.0)
mesh.materials.append(material)
obj = bpy.data.objects.new('E09Triangle', mesh)
bpy.context.collection.objects.link(obj)
obj.location = (2.0, 3.0, 4.0)
obj.select_set(True)
bpy.context.view_layer.objects.active = obj
bpy.context.scene.unit_settings.scale_length = 0.01
",
                    None,
                    None,
                )?;
                Ok(())
            })
            .expect("author roundtrip fixture");

        let blend = directory.path().join("source.blend");
        project.save(&blend).expect("save source scene");
        let project = BlendProject::open(&session, &blend).expect("reopen source scene");

        let exported = project
            .export_glb_observed(&GlbPreset::StaticMeshInterchange.exporter(), &glb)
            .expect("observed GLB export");
        assert_eq!(exported.selected_candidates.len(), 1);
        assert_eq!(exported.selected_candidates[0].name, "E09Triangle");
        assert!(
            (exported.scene_unit_scale - 0.01).abs() < 1e-6,
            "observed export should preserve the 0.01 scene scale; got {}",
            exported.scene_unit_scale
        );
        assert!(
            exported
                .coordinate_policy
                .contains("export ignores scene scale_length"),
            "observed export should report its coordinate policy"
        );
        let output_file = exported
            .output_file
            .as_ref()
            .expect("observed export includes output file details");
        assert_eq!(output_file.version, 2);
        assert_eq!(exported.output_path_exists, Some(true));
        let export_selection = exported
            .final_selection
            .as_ref()
            .expect("observed export includes final selection");
        assert_eq!(export_selection.len(), 1);
        assert_eq!(export_selection[0].name, "E09Triangle");
        assert!(
            glb.is_file(),
            "observed GLB export should create the output file"
        );

        let imported_project = BlendProject::empty(&session).expect("fresh import document");
        session
            .with_python(|access| {
                access.raw_python().run(
                    cr"import bpy
sentinel_mesh = bpy.data.meshes.new('E09SentinelMesh')
sentinel = bpy.data.objects.new('E09PreImportSentinel', sentinel_mesh)
bpy.context.collection.objects.link(sentinel)
",
                    None,
                    None,
                )?;
                Ok(())
            })
            .expect("create unchanged pre-import sentinel");
        let imported = imported_project
            .import_glb_observed(&GltfImporter::default(), &glb)
            .expect("observed GLB import");
        let created_objects = imported
            .created_objects
            .as_ref()
            .expect("observed import includes created objects");
        assert_eq!(created_objects.len(), 1);
        assert!(
            created_objects
                .iter()
                .all(|object| object.name != "E09PreImportSentinel"),
            "GLB import should not report the pre-import sentinel as newly created"
        );
        let triangle = created_objects
            .iter()
            .find(|object| object.name == "E09Triangle")
            .expect("import created the triangle object");
        assert_eq!(triangle.object_type, "MESH");
        assert_eq!(triangle.data_name.as_deref(), Some("E09TriangleMesh"));
        let import_selection = imported
            .final_selection
            .as_ref()
            .expect("observed import includes final selection");
        assert_eq!(import_selection.len(), 1);
        assert!(
            import_selection
                .iter()
                .any(|object| object.name == "E09Triangle"),
            "import report should include the imported triangle in final selection"
        );
        assert_eq!(imported.scene_unit_scale_before, 1.0);
        assert_eq!(imported.scene_unit_scale_after, Some(1.0));
        let translation = [
            component(&triangle.matrix_world, 0, 3),
            component(&triangle.matrix_world, 1, 3),
            component(&triangle.matrix_world, 2, 3),
        ];
        for (actual, expected) in translation.into_iter().zip([2.0, 3.0, 4.0]) {
            assert!((actual - expected).abs() < 1e-5, "{translation:?}");
        }

        session
            .with_python(|access| {
                let py = access.raw_python();
                let object = py
                    .import("bpy")?
                    .getattr("data")?
                    .getattr("objects")?
                    .get_item("E09Triangle")?;
                let mesh = object.getattr("data")?;
                let uv_count: usize = mesh.getattr("uv_layers")?.len()?;
                let material_count: usize = mesh.getattr("materials")?.len()?;
                assert_eq!(uv_count, 1);
                assert_eq!(material_count, 1);
                let coordinates: Vec<[f32; 3]> = mesh
                    .getattr("vertices")?
                    .try_iter()?
                    .map(|vertex| vertex?.getattr("co")?.extract::<[f32; 3]>())
                    .collect::<PyResult<_>>()?;
                let min_x = coordinates
                    .iter()
                    .map(|coordinate| coordinate[0])
                    .fold(f32::INFINITY, f32::min);
                let max_y = coordinates
                    .iter()
                    .map(|coordinate| coordinate[1])
                    .fold(f32::NEG_INFINITY, f32::max);
                assert!(
                    min_x.abs() < 1e-5,
                    "imported triangle minimum x should remain near 0; got {min_x}"
                );
                assert!(
                    (max_y - 1.0).abs() < 1e-5,
                    "imported triangle maximum y should remain near 1; got {max_y}"
                );
                let uv = mesh
                    .getattr("uv_layers")?
                    .get_item(0)?
                    .getattr("data")?
                    .get_item(1)?
                    .getattr("uv")?
                    .extract::<[f32; 2]>()?;
                assert!(
                    (uv[0] - 1.0).abs() < 1e-5 && uv[1].abs() < 1e-5,
                    "imported UV should remain near (1, 0); got {uv:?}"
                );
                Ok(())
            })
            .expect("inspect imported UV and material data");

        let failure_project = BlendProject::empty(&session).expect("fresh partial-import document");
        session
            .with_python(|access| {
                access.raw_python().run(
                    cr"import bpy, types
_blr_original_ops = bpy.ops
def _blr_create_then_fail(**kwargs):
    mesh = bpy.data.meshes.new('E09PartialMesh')
    mesh.from_pydata([(0, 0, 0), (1, 0, 0), (0, 1, 0)], [], [(0, 1, 2)])
    obj = bpy.data.objects.new('E09PartialImport', mesh)
    bpy.context.collection.objects.link(obj)
    obj.select_set(True)
    bpy.context.view_layer.objects.active = obj
    raise RuntimeError('E09 injected import failure after object creation')
bpy.ops = types.SimpleNamespace(import_scene=types.SimpleNamespace(gltf=_blr_create_then_fail))
",
                    None,
                    None,
                )?;
                Ok(())
            })
            .expect("patch the real import operator after retaining its original callable");
        let failure = failure_project
            .import_glb_observed(&GltfImporter::default(), &glb)
            .expect_err("injected import failure after object creation");
        assert!(
            matches!(
                &failure.source,
                BlError::PartialMutation { source, .. }
                    if matches!(&**source, BlError::PyError(_))
            ),
            "injected import failure should be reported as a partial Python mutation"
        );
        assert!(
            failure
                .source
                .to_string()
                .contains("E09 injected import failure"),
            "injected Python import failure should remain in the reported cause"
        );
        let partial = failure.report.expect("partial import report retained");
        let created = partial
            .created_objects
            .as_ref()
            .expect("created-object observation succeeded");
        assert_eq!(created.len(), 1);
        assert_eq!(created[0].name, "E09PartialImport");
        assert_eq!(created[0].object_type, "MESH");
        let selection = partial
            .final_selection
            .as_ref()
            .expect("final selection observation succeeded");
        assert!(
            selection
                .iter()
                .any(|object| object.name == "E09PartialImport"),
            "partial import report should include the retained object in final selection"
        );
        assert!(
            failure.observation_errors.is_empty(),
            "partial import should have no observation errors"
        );
        session
            .with_python(|access| {
                access.raw_python().run(
                    c"import bpy\nbpy.ops = _blr_original_ops\n",
                    None,
                    None,
                )?;
                Ok(())
            })
            .expect("restore original import operator");
    });
}

/// A GLB replaced between the path check and Blender's read must not import as if it were
/// the observed file. The replacement persists after the call, so the post-dispatch recheck sees
/// it; the report still names what Blender imported.
#[test]
#[ignore = "requires the pinned live Blender runtime"]
fn observed_glb_import_rejects_a_source_replaced_during_dispatch() {
    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py).expect("attached Blender session");
        let project = BlendProject::empty(&session).expect("empty Blender project");
        let directory = tempfile::tempdir().expect("temporary directory");
        let source = directory.path().join("source.glb");
        let replacement = directory.path().join("replacement.glb");
        let exporter = GlbPreset::StaticMeshInterchange.exporter();
        let make_selected_triangle = |name: &str, x: f64| {
            let script = format!(
                "import bpy
for obj in bpy.context.view_layer.objects:
    obj.select_set(False)
mesh = bpy.data.meshes.new('{name}Mesh')
mesh.from_pydata([({x}, 0, 0), ({x} + 1, 0, 0), ({x}, 1, 0)], [], [(0, 1, 2)])
mesh.update()
obj = bpy.data.objects.new('{name}', mesh)
bpy.context.collection.objects.link(obj)
obj.select_set(True)
bpy.context.view_layer.objects.active = obj
"
            );
            let script = CString::new(script).expect("script has no NUL");
            session
                .with_python(|access| {
                    access.raw_python().run(&script, None, None)?;
                    Ok(())
                })
                .expect("create GLB fixture object");
        };

        make_selected_triangle("B70Original", 0.0);
        project
            .export_glb_observed(&exporter, &source)
            .expect("export original GLB");
        make_selected_triangle("B70Replacement", 4.0);
        project
            .export_glb_observed(&exporter, &replacement)
            .expect("export replacement GLB");
        assert_ne!(
            fs::read(&source).expect("read original GLB"),
            fs::read(&replacement).expect("read replacement GLB"),
            "the two fixtures must differ"
        );

        let import_project = BlendProject::empty(&session).expect("fresh import document");
        let replacement_path = replacement.to_str().expect("temporary path is UTF-8");
        let patch = CString::new(format!(
            "import bpy, os, types
_blr_original_ops = bpy.ops
_blr_original_gltf = bpy.ops.import_scene.gltf
def _blr_replace_then_import(**kwargs):
    bpy.ops = _blr_original_ops
    os.replace({replacement_path:?}, kwargs['filepath'])
    return _blr_original_gltf(**kwargs)
bpy.ops = types.SimpleNamespace(
    import_scene=types.SimpleNamespace(gltf=_blr_replace_then_import)
)
"
        ))
        .expect("patch has no NUL");
        session
            .with_python(|access| {
                access.raw_python().run(&patch, None, None)?;
                Ok(())
            })
            .expect("wrap the real import operator");
        let imported = import_project.import_glb_observed(&GltfImporter::default(), &source);
        session
            .with_python(|access| {
                access.raw_python().run(
                    c"import bpy\nbpy.ops = _blr_original_ops\n",
                    None,
                    None,
                )?;
                Ok(())
            })
            .expect("restore original import operator");

        let failure = imported.expect_err("a source replaced during dispatch must be reported");
        assert_eq!(failure.stage, GlbConversionStage::Observation);
        assert!(
            failure
                .source
                .to_string()
                .contains("GLB import source changed during dispatch"),
            "unexpected failure: {}",
            failure.source
        );
        let report = failure.report.expect("import report retained");
        let created: Vec<_> = report
            .created_objects
            .expect("created-object observation succeeded")
            .into_iter()
            .map(|object| object.name)
            .collect();
        assert!(
            created
                .iter()
                .any(|name| name.starts_with("B70Replacement")),
            "the report must name what Blender imported: {created:?}"
        );
    });
}
