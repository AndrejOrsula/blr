//! Compile-only smoke test for the ported, `blr_sys`-wired public API (G5).
//!
//! The functions that touch Blender's Python runtime are never executed here (there is no Blender
//! available in CI); they exist purely to type-check that the wired API composes. A small set of
//! assertions that do *not* require Python are run as real tests.
#![allow(dead_code, unused_variables)]

use blr::{
    bpy,
    domain::{
        OperatorArguments, OperatorId, OperatorOutcome, OperatorOutcomeError, OperatorRequest,
        OperatorStatus, OperatorValue,
    },
    export::{
        AbcExporter, BlendExport, BlendExporter, DaeExporter, FbxExporter, GltfExporter,
        ObjExporter, UsdExporter, X3dExporter,
    },
    import::{BlendImport, BlendImporter, DaeImporter, ObjImporter, SvgImporter, X3dImporter},
    prelude::*,
    runtime::{OperatorExecutionError, OperatorExecutor, OperatorResult},
    types::{Mesh, Object},
    BlError,
};
use blr_sys::bpy::types::{Light_type, Object_mode};
use nalgebra::UnitQuaternion;
use pyo3::prelude::*;
use std::{path::PathBuf, process::Command};
use tempfile::tempdir;

struct RecordingOperatorExecutor {
    requests: Vec<OperatorRequest>,
    outcome: OperatorOutcome,
    error: Option<OperatorExecutionError>,
}

impl Default for RecordingOperatorExecutor {
    fn default() -> Self {
        Self {
            requests: Vec::new(),
            outcome: OperatorOutcome::finished(),
            error: None,
        }
    }
}

impl OperatorExecutor for RecordingOperatorExecutor {
    fn execute(&mut self, request: &OperatorRequest) -> OperatorResult<OperatorOutcome> {
        self.requests.push(request.clone());
        if let Some(error) = self.error.take() {
            return Err(error);
        }
        Ok(self.outcome.clone())
    }
}

struct CustomExporter;

impl BlendExport for CustomExporter {
    const EXTENSIONS: &'static [&'static str] = &["custom"];

    fn extension(&self) -> &str {
        "custom"
    }

    fn operator(&self) -> BlResult<OperatorId> {
        Ok(OperatorId::new("wm", "custom_export"))
    }

    fn operator_arguments(&self) -> OperatorArguments {
        OperatorArguments::new().with("quality", 7_i32)
    }
}

struct CustomImporter;

impl BlendImport for CustomImporter {
    const EXTENSIONS: &'static [&'static str] = &["custom"];

    fn operator(&self) -> BlResult<OperatorId> {
        Ok(OperatorId::new("wm", "custom_import"))
    }

    fn operator_arguments(&self) -> OperatorArguments {
        OperatorArguments::new().with("validate", true)
    }
}

/// `BlendProject` facade: open / empty / save / export.
fn smoke_project(py: Python) -> BlResult<()> {
    let session = BlenderSession::from_attached(py)?;
    let project = BlendProject::empty(&session)?;
    let opened = BlendProject::open(&session, "scene.blend")?;
    let _saved = opened.save("out.blend")?;
    opened.export(GltfExporter::default(), "out.glb")?;
    opened.export_default("out.obj")?;
    opened.import_default("in.obj")?;
    Ok(())
}

/// `Object` ergonomics including the math-layer transform helpers.
fn smoke_object(py: Python) -> BlResult<()> {
    let session = BlenderSession::from_attached(py)?;
    let access = session.access(py)?;
    let mesh_obj = Object::new_mesh(access, [0.0, 0.0, 0.0], [0.0, 0.0, 0.0])?;
    let cube = Object::new_mesh_primitive_cube(access, 1.0, true, [0.0; 3], [0.0; 3], [1.0; 3])?;
    let light = Object::new_light(access, Light_type::Point, [0.0; 3], [0.0; 3])?;

    // Transform via the math layer.
    cube.translate(access, [1.0, 2.0, 3.0])?;
    cube.resize(access, [2.0, 2.0, 2.0])?;
    cube.rotate_euler(access, [0.1, 0.2, 0.3])?;
    cube.rotate_quaternion(access, UnitQuaternion::identity())?;
    cube.set_mode(access, Object_mode::Object)?;

    let by_name = Object::from_name(access, "Cube")?;
    // Smoke: Mesh::from_name compiles and accepts the same lookup key type as Object::from_name.
    let _mesh_by_name = Mesh::from_name(access, "Cube")?;
    Ok(())
}

/// Dynamic context accessor: `active_object` -> `Option<Object>`.
fn smoke_context(py: Python) -> BlResult<Option<Object>> {
    let active: Option<Object> = bpy::context_manifest::active_object(py)?;
    let selected: Vec<Object> = bpy::context_manifest::selected_objects(py)?;
    // Tier-1 RNA-backed accessor.
    let _scene = bpy::context::scene(py)?;
    Ok(active)
}

/// Mesh ergonomics: from raw data.
fn smoke_mesh(py: Python, mesh: Mesh) -> BlResult<Mesh> {
    let session = BlenderSession::from_attached(py)?;
    let access = session.access(py)?;
    mesh.from_data(
        access,
        "Generated",
        vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        vec![],
        vec![vec![0, 1, 2]],
    )
}

/// Exporter builder -> keyword dict.
fn smoke_export_kwargs(py: Python) -> BlResult<()> {
    let exporter = GltfExporter::builder().export_format("GLB").build()?;
    let _kwargs = exporter.to_kwargs_raw(py)?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Runnable assertions that do not require a Blender runtime.
// ---------------------------------------------------------------------------------------------

#[test]
fn export_extension_dispatch_is_case_insensitive() {
    // Upper-case extensions must still resolve.
    assert!(matches!(
        BlendExporter::from_filepath_extension("MODEL.OBJ").unwrap(),
        BlendExporter::Obj(_)
    ));
    assert!(matches!(
        BlendImporter::from_filepath_extension("LOGO.SVG").unwrap(),
        BlendImporter::Svg(_)
    ));
}

#[test]
fn gltf_format_string_selects_extension() {
    // glb vs gltf is driven by the export_format string.
    assert_eq!(
        GltfExporter::builder()
            .export_format("GLB")
            .build()
            .expect("defaulted glTF builder")
            .extension(),
        "glb"
    );
    assert_eq!(
        GltfExporter::builder()
            .export_format("GLTF_SEPARATE")
            .build()
            .expect("defaulted glTF builder")
            .extension(),
        "gltf"
    );
}

#[test]
fn unknown_and_missing_extensions_error() {
    assert!(BlendExporter::from_filepath_extension("model.xyz").is_err());
    assert!(BlendExporter::from_filepath_extension("noext").is_err());
    assert!(BlendImporter::from_filepath_extension("model.xyz").is_err());
}

#[test]
fn io_builder_facades_return_results_without_panicking() {
    let importer = std::panic::catch_unwind(|| ObjImporter::builder().build());
    assert!(matches!(importer, Ok(Ok(_))));

    let exporter =
        std::panic::catch_unwind(|| GltfExporter::builder().export_format("GLB").build());
    assert!(matches!(exporter, Ok(Ok(_))));
}

#[test]
fn removed_collada_x3d_report_unsupported() {
    assert!(DaeExporter::default().operator().is_err());
    assert!(X3dExporter::default().operator().is_err());
    assert!(DaeImporter::default().operator().is_err());
    assert!(X3dImporter::default().operator().is_err());

    for path in ["scene.dae", "scene.x3d"] {
        assert!(BlendExporter::from_filepath_extension(path).is_err());
        assert!(BlendImporter::from_filepath_extension(path).is_err());
    }
}

#[test]
fn custom_import_export_implementations_use_the_wire_neutral_contract() {
    let dir = tempdir().unwrap();
    let source = dir.path().join("source.custom");
    std::fs::write(&source, b"custom format fixture").unwrap();
    let mut executor = RecordingOperatorExecutor::default();

    CustomImporter.import_with(&mut executor, &source).unwrap();
    let target = CustomExporter
        .export_with(&mut executor, dir.path().join("target"))
        .unwrap();

    assert_eq!(target.extension().unwrap(), "custom");
    assert_eq!(executor.requests.len(), 2);
    assert_eq!(
        executor.requests[0].operator(),
        &OperatorId::new("wm", "custom_import")
    );
    assert_eq!(
        executor.requests[0].arguments().get("validate"),
        Some(&OperatorValue::Bool(true))
    );
    assert_eq!(
        executor.requests[1].operator(),
        &OperatorId::new("wm", "custom_export")
    );
    assert_eq!(
        executor.requests[1].arguments().get("quality"),
        Some(&OperatorValue::Signed(7))
    );
}

#[test]
fn mtl_is_not_an_importable_scene() {
    // A Wavefront `.mtl` is a companion material file, not an importable scene, so it must not
    // auto-dispatch to the OBJ importer (which would call `wm.obj_import(filepath=<.mtl>)`).
    assert!(BlendImporter::from_filepath_extension("materials.mtl").is_err());
    // The scene file itself still resolves.
    assert!(matches!(
        BlendImporter::from_filepath_extension("scene.obj").unwrap(),
        BlendImporter::Obj(_)
    ));
}

#[test]
fn import_rejects_file_whose_extension_is_outside_the_importer_family() {
    let dir = tempdir().unwrap();

    // Existing file whose extension the importer does not recognize -> rejected before the
    // Blender operator is ever invoked.
    let wrong = dir.path().join("model.txt");
    std::fs::write(&wrong, b"x").unwrap();
    assert!(ObjImporter::default()
        .check_import_filepath(&wrong)
        .is_err());

    // Existing file with a recognized extension -> accepted.
    let right = dir.path().join("model.obj");
    std::fs::write(&right, b"x").unwrap();
    assert!(ObjImporter::default().check_import_filepath(&right).is_ok());

    // Existing file with no extension -> accepted: the importer was chosen explicitly, so there
    // is nothing to infer or contradict.
    let noext = dir.path().join("modelfile");
    std::fs::write(&noext, b"x").unwrap();
    assert!(ObjImporter::default().check_import_filepath(&noext).is_ok());

    // Non-existent file -> still rejected (pre-existing behavior preserved).
    assert!(ObjImporter::default()
        .check_import_filepath(dir.path().join("nope.obj"))
        .is_err());
}

#[test]
fn operator_executor_seam_records_export_without_python() {
    let mut executor = RecordingOperatorExecutor::default();

    let path = ObjExporter::default()
        .export_with(&mut executor, "model")
        .unwrap();

    assert_eq!(path, std::path::PathBuf::from("model.obj"));
    let [request] = executor.requests.as_slice() else {
        panic!("expected exactly one operator request");
    };
    assert_eq!(request.operator(), &OperatorId::new("wm", "obj_export"));
    assert_eq!(
        request.arguments().get("filepath"),
        Some(&OperatorValue::Path(path))
    );
}

#[test]
fn operator_executor_seam_records_import_without_python() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("model.obj");
    std::fs::write(&path, b"# host-only seam test").unwrap();
    let mut executor = RecordingOperatorExecutor::default();

    ObjImporter::default()
        .import_with(&mut executor, &path)
        .unwrap();

    let [request] = executor.requests.as_slice() else {
        panic!("expected exactly one operator request");
    };
    assert_eq!(request.operator(), &OperatorId::new("wm", "obj_import"));
    assert_eq!(
        request.arguments().get("filepath"),
        Some(&OperatorValue::Path(path))
    );
}

#[test]
fn import_rejects_cancelled_recorded_outcome() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("model.obj");
    std::fs::write(&path, b"# host-only cancellation test").unwrap();
    let mut executor = RecordingOperatorExecutor {
        outcome: OperatorOutcome::from_statuses(["CANCELLED"]).unwrap(),
        ..RecordingOperatorExecutor::default()
    };

    let error = ObjImporter::default()
        .import_with(&mut executor, &path)
        .expect_err("CANCELLED must not be reported as a successful import");
    assert!(error.to_string().contains("CANCELLED"));
}

#[test]
fn export_rejects_cancelled_recorded_outcome_and_returns_no_success_path() {
    let dir = tempdir().unwrap();
    let mut executor = RecordingOperatorExecutor {
        outcome: OperatorOutcome::from_statuses(["CANCELLED"]).unwrap(),
        ..RecordingOperatorExecutor::default()
    };

    let path = dir.path().join("cancelled.obj");
    let error = ObjExporter::default()
        .export_with(&mut executor, &path)
        .expect_err("CANCELLED must not be reported as a successful export");
    assert!(error.to_string().contains("CANCELLED"));
    assert!(
        !path.exists(),
        "a cancelled export must not claim an artifact"
    );
}

#[test]
fn operator_execution_errors_convert_structurally_at_the_blr_facade() {
    let original = BlError::PrimaryAndCleanup {
        primary: Box::new(BlError::ValueError("primary".to_owned())),
        cleanup: Box::new(BlError::ValueError("cleanup".to_owned())),
    };
    let converted = BlError::from(OperatorExecutionError::Adapter(Box::new(original)));
    assert!(matches!(converted, BlError::PrimaryAndCleanup { .. }));

    let python_error = pyo3::exceptions::PyValueError::new_err("python adapter failure");
    let converted = BlError::from(OperatorExecutionError::Adapter(Box::new(python_error)));
    assert!(matches!(converted, BlError::PyError(_)));

    let converted = BlError::from(OperatorExecutionError::Outcome(
        OperatorOutcomeError::Cancelled {
            statuses: vec![OperatorStatus::Cancelled],
        },
    ));
    assert!(matches!(converted, BlError::ValueError(message) if message.contains("CANCELLED")));
}

#[test]
fn recording_adapter_errors_reach_import_facade_without_stringification() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("model.obj");
    std::fs::write(&path, b"host-only adapter error test").unwrap();
    let mut executor = RecordingOperatorExecutor {
        error: Some(OperatorExecutionError::Adapter(Box::new(
            BlError::ValueError("preserved adapter value".to_owned()),
        ))),
        ..RecordingOperatorExecutor::default()
    };

    let error = ObjImporter::default()
        .import_with(&mut executor, &path)
        .expect_err("adapter failures must reach the facade");
    assert!(matches!(error, BlError::ValueError(message) if message == "preserved adapter value"));
}

#[test]
fn domain_operator_and_executor_compile_without_external_crates() {
    let temporary = tempdir().unwrap();
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let operator_path = manifest_dir.join("src/domain/operator.rs");
    let executor_path = manifest_dir.join("src/runtime/executor.rs");
    let operator_path = format!("{:?}", operator_path.to_string_lossy());
    let executor_path = format!("{:?}", executor_path.to_string_lossy());
    let fixture = temporary.path().join("operator_seam_oracle.rs");
    let output = temporary.path().join("operator_seam_oracle.rlib");
    let source = format!(
        r#"
#[path = {operator_path}]
mod operator;

mod domain {{
    pub use super::operator::*;
}}

#[path = {executor_path}]
mod runtime;

fn assert_object_safe(
    executor: &mut dyn runtime::OperatorExecutor,
    request: &domain::OperatorRequest,
) -> runtime::OperatorResult<domain::OperatorOutcome> {{
    executor.execute(request)
}}

fn _keep_contract_in_use() {{
    let _ = assert_object_safe;
}}
"#
    );
    std::fs::write(&fixture, source).unwrap();

    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let rustc_output = Command::new(rustc)
        .arg("--edition=2021")
        .arg("--crate-name")
        .arg("blr_operator_seam_oracle")
        .arg("--crate-type=lib")
        .arg(&fixture)
        .arg("-o")
        .arg(&output)
        .output()
        .expect("rustc must be available for the operator seam oracle");

    assert!(
        rustc_output.status.success(),
        "standalone operator seam compile oracle failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&rustc_output.stdout),
        String::from_utf8_lossy(&rustc_output.stderr)
    );
}

#[test]
fn every_supported_format_builds_a_wire_neutral_request() {
    let dir = tempdir().unwrap();
    let mut executor = RecordingOperatorExecutor::default();

    for extension in ["abc", "fbx", "gltf", "obj", "ply", "stl", "svg", "usd"] {
        let path = dir.path().join(format!("source.{extension}"));
        std::fs::write(&path, b"host-only request construction").unwrap();
        BlendImporter::from_filepath_extension(&path)
            .unwrap()
            .import_with(&mut executor, &path)
            .unwrap();
        assert_eq!(
            executor
                .requests
                .last()
                .unwrap()
                .arguments()
                .get("filepath"),
            Some(&OperatorValue::Path(path))
        );
    }

    for extension in ["abc", "fbx", "gltf", "obj", "ply", "stl", "usd"] {
        let path = dir.path().join(format!("target.{extension}"));
        let effective = BlendExporter::from_filepath_extension(&path)
            .unwrap()
            .export_with(&mut executor, &path)
            .unwrap();
        assert_eq!(effective, path);
        assert_eq!(
            executor
                .requests
                .last()
                .unwrap()
                .arguments()
                .get("filepath"),
            Some(&OperatorValue::Path(path))
        );
    }

    assert_eq!(executor.requests.len(), 15);
}

#[test]
fn operator_arguments_preserve_config_fields_and_wire_values() {
    let importer = ObjImporter::builder()
        .global_scale(3.0)
        .forward_axis(blr::enums::DirectionXYZ::NegY)
        .validate_meshes(true)
        .build()
        .expect("defaulted OBJ importer builder");
    let import_arguments = importer.operator_arguments();
    assert_eq!(
        import_arguments
            .iter()
            .map(|(name, _)| name)
            .collect::<Vec<_>>(),
        [
            "global_scale",
            "clamp_size",
            "forward_axis",
            "up_axis",
            "use_split_objects",
            "use_split_groups",
            "import_vertex_groups",
            "validate_meshes",
        ]
    );
    assert_eq!(
        import_arguments.get("global_scale"),
        Some(&OperatorValue::Float(3.0))
    );
    assert_eq!(
        import_arguments.get("forward_axis"),
        Some(&OperatorValue::String("NEGATIVE_Y".to_owned()))
    );
    assert_eq!(
        import_arguments.get("validate_meshes"),
        Some(&OperatorValue::Bool(true))
    );

    let exporter = ObjExporter::builder()
        .export_selected_objects(true)
        .start_frame(-7)
        .global_scale(2.5)
        .forward_axis(blr::enums::DirectionXYZ::NegX)
        .build()
        .expect("defaulted OBJ exporter builder");
    let export_arguments = exporter.operator_arguments();
    assert_eq!(
        export_arguments
            .iter()
            .map(|(name, _)| name)
            .collect::<Vec<_>>(),
        [
            "export_selected_objects",
            "export_animation",
            "start_frame",
            "end_frame",
            "apply_modifiers",
            "apply_transform",
            "export_eval_mode",
            "export_uv",
            "export_normals",
            "export_colors",
            "export_materials",
            "export_pbr_extensions",
            "path_mode",
            "export_triangulated_mesh",
            "export_curves_as_nurbs",
            "export_object_groups",
            "export_material_groups",
            "export_vertex_groups",
            "export_smooth_groups",
            "smooth_group_bitflags",
            "global_scale",
            "forward_axis",
            "up_axis",
        ]
    );
    assert_eq!(
        export_arguments.get("export_selected_objects"),
        Some(&OperatorValue::Bool(true))
    );
    assert_eq!(
        export_arguments.get("start_frame"),
        Some(&OperatorValue::Signed(-7))
    );
    assert_eq!(
        export_arguments.get("global_scale"),
        Some(&OperatorValue::Float(2.5))
    );
    assert_eq!(
        export_arguments.get("forward_axis"),
        Some(&OperatorValue::String("NEGATIVE_X".to_owned()))
    );

    assert!(matches!(
        AbcExporter::default().operator_arguments().get("xsamples"),
        Some(OperatorValue::Unsigned(_))
    ));
    assert!(matches!(
        FbxExporter::default()
            .operator_arguments()
            .get("object_types"),
        Some(OperatorValue::StringSet(values)) if !values.is_empty()
    ));
}

#[test]
fn usd_subformat_extensions_all_validate() {
    // USD selects its ASCII/binary/zip sub-format from the file extension, so every extension in
    // the exporter's family is a legitimate target — export validation must accept all of them,
    // not just the canonical `.usd`.
    for ext in ["usd", "usda", "usdc", "usdz"] {
        assert!(
            UsdExporter::default()
                .check_export_filepath(format!("scene.{ext}"))
                .is_ok(),
            "USD exporter must accept .{ext}"
        );
    }
    // A genuinely foreign extension is still rejected.
    assert!(UsdExporter::default()
        .check_export_filepath("scene.obj")
        .is_err());
}

#[test]
fn smoke_exporter_dispatch_and_operators() {
    // Builder configures the chosen extension.
    let gltf = GltfExporter::builder()
        .export_format("GLB")
        .build()
        .expect("defaulted glTF builder");
    assert_eq!(gltf.extension(), "glb");

    // Extension-based dispatch resolves to the right variant.
    assert!(matches!(
        BlendExporter::from_filepath_extension("model.obj").unwrap(),
        BlendExporter::Obj(_)
    ));
    assert!(matches!(
        BlendImporter::from_filepath_extension("logo.svg").unwrap(),
        BlendImporter::Svg(_)
    ));

    // Supported formats map to a verified operator.
    assert_eq!(
        ObjExporter::default().operator().unwrap(),
        OperatorId::new("wm", "obj_export")
    );
    assert_eq!(
        SvgImporter::default().operator().unwrap(),
        OperatorId::new("import_curve", "svg")
    );

    // COLLADA / X3D were removed in Blender 5.2 and are reported as unsupported.
    assert!(DaeExporter::default().operator().is_err());
    assert!(X3dExporter::default().operator().is_err());
}
