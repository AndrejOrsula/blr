//! Compile-only smoke test for the ported, `blr_sys`-wired public API (G5).
//!
//! The functions that touch Blender's Python runtime are never executed by host CI (there is no
//! Blender runtime there); they exist purely to type-check that the wired API composes. A small set
//! of assertions that do *not* require Python are run as real tests.
#![allow(dead_code, unused_variables)]

use blr::{
    BlError, bpy,
    domain::{
        OperatorArguments, OperatorId, OperatorOutcome, OperatorOutcomeError, OperatorRequest,
        OperatorStatus, OperatorValue,
    },
    export::{
        AbcExporter, BlendExport, BlendExporter, DaeExporter, FbxExporter, GltfExporter,
        ObjExporter, PlyExporter, StlExporter, UsdExporter, X3dExporter,
    },
    import::{
        BlendImport, BlendImporter, DaeImporter, ObjImporter, PlyImporter, SvgImporter, X3dImporter,
    },
    prelude::*,
    runtime::{OperatorExecutionError, OperatorExecutor, OperatorResult},
    types::{Mesh, Object},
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

fn assert_valid_export<E: BlendExport>(exporter: E, extension: &str) {
    let mut executor = RecordingOperatorExecutor::default();
    let path = exporter
        .export_with(&mut executor, format!("scene.{extension}"))
        .expect("valid exporter configuration must dispatch");
    assert_eq!(
        path.extension().and_then(|value| value.to_str()),
        Some(extension)
    );
    assert_eq!(executor.requests.len(), 1);
}

fn assert_invalid_export_token<E: BlendExport>(exporter: E, field: &str, extension: &str) {
    let mut executor = RecordingOperatorExecutor::default();
    let error = exporter
        .export_with(&mut executor, format!("scene.{extension}"))
        .expect_err("invalid enum token must fail before dispatch");
    assert!(matches!(
        error,
        BlError::ValueError(message) if message.contains(field)
    ));
    assert!(
        executor.requests.is_empty(),
        "invalid {field} token must fail before executor dispatch"
    );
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
fn gltf_export_format_accepts_only_blender_tokens_at_builder_and_request() {
    for token in ["GLB", "GLTF_SEPARATE"] {
        let exporter = GltfExporter::builder()
            .export_format(token)
            .build()
            .expect("Blender's glTF export_format tokens must build");
        let (path, request) = exporter
            .operator_request("scene.gltf")
            .expect("valid glTF export_format must produce a request");
        assert_eq!(
            request.arguments().get("export_format"),
            Some(&OperatorValue::String(token.to_owned()))
        );
        assert_eq!(
            path.extension().and_then(|ext| ext.to_str()),
            Some(exporter.extension())
        );
    }

    for token in ["", "glb", "gltf", "INVALID"] {
        assert!(
            GltfExporter::builder()
                .export_format(token)
                .build()
                .is_err()
        );

        let exporter = GltfExporter {
            export_format: token.to_owned(),
            ..GltfExporter::default()
        };
        assert!(exporter.check_export_filepath("scene.gltf").is_err());
        assert!(exporter.operator_request("scene.gltf").is_err());

        let mut executor = RecordingOperatorExecutor::default();
        assert!(
            exporter
                .clone()
                .export_with(&mut executor, "scene.gltf")
                .is_err()
        );
        assert!(
            executor.requests.is_empty(),
            "invalid glTF export_format must fail before executor dispatch"
        );
    }
}

#[test]
fn gltf_export_format_is_validated_before_raw_kwargs_conversion() {
    Python::initialize();
    Python::attach(|py| {
        for token in ["GLB", "GLTF_SEPARATE"] {
            let exporter = GltfExporter::builder()
                .export_format(token)
                .build()
                .expect("valid glTF export_format token must build");
            let kwargs = exporter
                .to_kwargs_raw(py)
                .expect("valid glTF export_format token must convert to kwargs");
            let actual: String = kwargs
                .get_item("export_format")
                .expect("kwargs lookup must not fail")
                .expect("export_format must be present")
                .extract()
                .expect("export_format must be a string");
            assert_eq!(actual, token);
        }

        let exporter = GltfExporter {
            export_format: "INVALID".to_owned(),
            ..GltfExporter::default()
        };
        assert!(exporter.to_kwargs_raw(py).is_err());
    });
}

#[test]
fn legacy_exporters_validate_every_string_enum_before_dispatch() {
    assert_valid_export(AbcExporter::default(), "abc");
    assert_valid_export(FbxExporter::default(), "fbx");
    assert_valid_export(ObjExporter::default(), "obj");
    assert_valid_export(PlyExporter::default(), "ply");
    assert_valid_export(StlExporter::default(), "stl");

    let abc = AbcExporter {
        quad_method: "INVALID".to_owned(),
        ..AbcExporter::default()
    };
    assert_invalid_export_token(abc, "quad_method", "abc");
    let abc = AbcExporter {
        ngon_method: "INVALID".to_owned(),
        ..AbcExporter::default()
    };
    assert_invalid_export_token(abc, "ngon_method", "abc");
    let abc = AbcExporter {
        evaluation_mode: "INVALID".to_owned(),
        ..AbcExporter::default()
    };
    assert_invalid_export_token(abc, "evaluation_mode", "abc");

    let fbx = FbxExporter {
        apply_scale_options: "INVALID".to_owned(),
        ..FbxExporter::default()
    };
    assert_invalid_export_token(fbx, "apply_scale_options", "fbx");
    let mut fbx = FbxExporter::default();
    fbx.object_types.insert("INVALID".to_owned());
    assert_invalid_export_token(fbx, "object_types", "fbx");
    let fbx = FbxExporter {
        mesh_smooth_type: "INVALID".to_owned(),
        ..FbxExporter::default()
    };
    assert_invalid_export_token(fbx, "mesh_smooth_type", "fbx");
    let fbx = FbxExporter {
        colors_type: "INVALID".to_owned(),
        ..FbxExporter::default()
    };
    assert_invalid_export_token(fbx, "colors_type", "fbx");
    let fbx = FbxExporter {
        armature_nodetype: "INVALID".to_owned(),
        ..FbxExporter::default()
    };
    assert_invalid_export_token(fbx, "armature_nodetype", "fbx");
    let fbx = FbxExporter {
        path_mode: "INVALID".to_owned(),
        ..FbxExporter::default()
    };
    assert_invalid_export_token(fbx, "path_mode", "fbx");
    let fbx = FbxExporter {
        batch_mode: "INVALID".to_owned(),
        ..FbxExporter::default()
    };
    assert_invalid_export_token(fbx, "batch_mode", "fbx");

    let obj = ObjExporter {
        export_eval_mode: "INVALID".to_owned(),
        ..ObjExporter::default()
    };
    assert_invalid_export_token(obj, "export_eval_mode", "obj");
    let obj = ObjExporter {
        path_mode: "INVALID".to_owned(),
        ..ObjExporter::default()
    };
    assert_invalid_export_token(obj, "path_mode", "obj");

    let ply = PlyExporter {
        export_colors: "INVALID".to_owned(),
        ..PlyExporter::default()
    };
    assert_invalid_export_token(ply, "export_colors", "ply");

    let stl = StlExporter {
        evaluation_mode: "INVALID".to_owned(),
        ..StlExporter::default()
    };
    assert_invalid_export_token(stl, "evaluation_mode", "stl");
}

#[test]
fn legacy_exporter_builders_validate_enum_fields() {
    assert!(
        AbcExporter::builder()
            .quad_method("INVALID")
            .build()
            .is_err()
    );
    assert!(
        FbxExporter::builder()
            .apply_scale_options("INVALID")
            .build()
            .is_err()
    );
    assert!(
        ObjExporter::builder()
            .export_eval_mode("INVALID")
            .build()
            .is_err()
    );
    assert!(
        PlyExporter::builder()
            .export_colors("INVALID")
            .build()
            .is_err()
    );
    assert!(
        StlExporter::builder()
            .evaluation_mode("INVALID")
            .build()
            .is_err()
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
    let ply_importer = std::panic::catch_unwind(|| PlyImporter::builder().build());
    assert!(matches!(ply_importer, Ok(Ok(_))));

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
    assert!(
        ObjImporter::default()
            .check_import_filepath(&wrong)
            .is_err()
    );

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
    assert!(
        ObjImporter::default()
            .check_import_filepath(dir.path().join("nope.obj"))
            .is_err()
    );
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
    assert!(matches!(
        converted,
        BlError::PartialMutation { source, .. }
            if matches!(*source, BlError::PrimaryAndCleanup { .. })
    ));

    let python_error = pyo3::exceptions::PyValueError::new_err("python adapter failure");
    let converted = BlError::from(OperatorExecutionError::Adapter(Box::new(python_error)));
    assert!(matches!(
        converted,
        BlError::PartialMutation { source, .. } if matches!(source.as_ref(), BlError::PyError(_))
    ));

    let converted = BlError::from(OperatorExecutionError::Outcome(
        OperatorOutcomeError::Cancelled {
            statuses: vec![OperatorStatus::Cancelled],
        },
    ));
    assert!(matches!(
        converted,
        BlError::PartialMutation {
            operation: "Blender operator",
            completed_steps: 0,
            source,
        } if matches!(
            source.as_ref(),
            BlError::OperatorOutcome(OperatorOutcomeError::Cancelled { statuses })
                if statuses == &[OperatorStatus::Cancelled]
        )
    ));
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
    assert!(matches!(
        error,
        BlError::PartialMutation {
            operation: "asset import",
            completed_steps: 0,
            source,
        } if matches!(source.as_ref(), BlError::ValueError(message) if message == "preserved adapter value")
    ));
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
fn ply_importer_exposes_blender_52_options_and_wire_values() {
    let importer = PlyImporter::builder()
        .global_scale(2.5)
        .use_scene_unit(true)
        .forward_axis(blr::enums::AxisEnum::from(blr::enums::DirectionXYZ::NegX))
        .up_axis(blr::enums::AxisEnum::from(blr::enums::DirectionXYZ::NegY))
        .merge_verts(true)
        .import_colors(blr::enums::PlyImportColors::None)
        .import_attributes(false)
        .build()
        .expect("defaulted PLY importer builder");
    let arguments = importer.operator_arguments();

    assert_eq!(
        arguments.iter().map(|(name, _)| name).collect::<Vec<_>>(),
        [
            "global_scale",
            "use_scene_unit",
            "forward_axis",
            "up_axis",
            "merge_verts",
            "import_colors",
            "import_attributes",
        ]
    );
    assert_eq!(
        arguments.get("global_scale"),
        Some(&OperatorValue::Float(2.5))
    );
    assert_eq!(
        arguments.get("use_scene_unit"),
        Some(&OperatorValue::Bool(true))
    );
    assert_eq!(
        arguments.get("forward_axis"),
        Some(&OperatorValue::String("NEGATIVE_X".to_owned()))
    );
    assert_eq!(
        arguments.get("up_axis"),
        Some(&OperatorValue::String("NEGATIVE_Y".to_owned()))
    );
    assert_eq!(
        arguments.get("merge_verts"),
        Some(&OperatorValue::Bool(true))
    );
    assert_eq!(
        arguments.get("import_colors"),
        Some(&OperatorValue::String("NONE".to_owned()))
    );
    assert_eq!(
        arguments.get("import_attributes"),
        Some(&OperatorValue::Bool(false))
    );

    let dir = tempdir().unwrap();
    let path = dir.path().join("configured.ply");
    std::fs::write(&path, b"ply\n").unwrap();
    let mut executor = RecordingOperatorExecutor::default();
    importer
        .clone()
        .import_with(&mut executor, &path)
        .expect("recording executor accepts configured PLY request");
    let [request] = executor.requests.as_slice() else {
        panic!("expected exactly one PLY operator request");
    };
    assert_eq!(request.operator(), &OperatorId::new("wm", "ply_import"));
    let mut expected_request_arguments = arguments;
    let _ = expected_request_arguments.insert("filepath", path.clone());
    assert_eq!(request.arguments(), &expected_request_arguments);
}

#[test]
fn ply_importer_valid_options_convert_to_raw_kwargs() {
    let importer = PlyImporter::builder()
        .global_scale(2.5)
        .use_scene_unit(true)
        .forward_axis(blr::enums::AxisEnum::from(blr::enums::DirectionXYZ::NegX))
        .up_axis(blr::enums::AxisEnum::from(blr::enums::DirectionXYZ::NegY))
        .merge_verts(true)
        .import_colors(blr::enums::PlyImportColors::Linear)
        .import_attributes(false)
        .build()
        .expect("valid PLY importer options must build");

    Python::initialize();
    Python::attach(|py| {
        let kwargs = importer
            .to_kwargs_raw(py)
            .expect("valid PLY importer options must convert to raw kwargs");
        assert_eq!(
            kwargs
                .get_item("global_scale")
                .expect("global_scale lookup must not fail")
                .expect("global_scale must be present")
                .extract::<f64>()
                .expect("global_scale must be a Python float"),
            2.5
        );
        assert!(
            kwargs
                .get_item("use_scene_unit")
                .expect("use_scene_unit lookup must not fail")
                .expect("use_scene_unit must be present")
                .extract::<bool>()
                .expect("use_scene_unit must be a Python bool")
        );
        assert_eq!(
            kwargs
                .get_item("forward_axis")
                .expect("forward_axis lookup must not fail")
                .expect("forward_axis must be present")
                .extract::<String>()
                .expect("forward_axis must be a Python string"),
            "NEGATIVE_X"
        );
        assert_eq!(
            kwargs
                .get_item("up_axis")
                .expect("up_axis lookup must not fail")
                .expect("up_axis must be present")
                .extract::<String>()
                .expect("up_axis must be a Python string"),
            "NEGATIVE_Y"
        );
        assert!(
            kwargs
                .get_item("merge_verts")
                .expect("merge_verts lookup must not fail")
                .expect("merge_verts must be present")
                .extract::<bool>()
                .expect("merge_verts must be a Python bool")
        );
        assert_eq!(
            kwargs
                .get_item("import_colors")
                .expect("import_colors lookup must not fail")
                .expect("import_colors must be present")
                .extract::<String>()
                .expect("import_colors must be a Python string"),
            "LINEAR"
        );
        assert!(
            !kwargs
                .get_item("import_attributes")
                .expect("import_attributes lookup must not fail")
                .expect("import_attributes must be present")
                .extract::<bool>()
                .expect("import_attributes must be a Python bool")
        );
    });
}

#[test]
fn ply_importer_rejects_invalid_scale_and_reused_axis_before_dispatch() {
    let invalid_scales = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        -1e-6,
        0.0,
        1e-7,
        1_000_001.0,
    ];
    for scale in invalid_scales {
        assert!(
            PlyImporter::builder().global_scale(scale).build().is_err(),
            "invalid global_scale {scale:?} must fail in the builder"
        );
    }
    for scale in [1e-6, 1.0, 1e6] {
        assert!(
            PlyImporter::builder().global_scale(scale).build().is_ok(),
            "RNA-boundary global_scale {scale} must remain valid"
        );
    }

    let reused_axis_pairs = [
        (
            blr::enums::DirectionXYZ::PosX,
            blr::enums::DirectionXYZ::NegX,
        ),
        (
            blr::enums::DirectionXYZ::NegX,
            blr::enums::DirectionXYZ::PosX,
        ),
        (
            blr::enums::DirectionXYZ::PosY,
            blr::enums::DirectionXYZ::NegY,
        ),
        (
            blr::enums::DirectionXYZ::NegY,
            blr::enums::DirectionXYZ::PosY,
        ),
        (
            blr::enums::DirectionXYZ::PosZ,
            blr::enums::DirectionXYZ::NegZ,
        ),
        (
            blr::enums::DirectionXYZ::NegZ,
            blr::enums::DirectionXYZ::PosZ,
        ),
    ];
    for (forward, up) in reused_axis_pairs {
        assert!(
            PlyImporter::builder()
                .forward_axis(blr::enums::AxisEnum::from(forward))
                .up_axis(blr::enums::AxisEnum::from(up))
                .build()
                .is_err(),
            "forward/up axes sharing {forward:?} base must fail in the builder"
        );
    }

    let dir = tempdir().unwrap();
    let path = dir.path().join("invalid-options.ply");
    std::fs::write(&path, b"ply\n").unwrap();
    let invalid_scale = PlyImporter {
        global_scale: f32::NAN,
        ..PlyImporter::default()
    };
    assert!(
        invalid_scale.operator_request(&path).is_err(),
        "invalid global_scale must fail before an operator request is built"
    );
    let invalid_axes = PlyImporter {
        forward_axis: blr::enums::AxisEnum::from(blr::enums::DirectionXYZ::NegZ),
        up_axis: blr::enums::AxisEnum::from(blr::enums::DirectionXYZ::PosZ),
        ..PlyImporter::default()
    };
    assert!(
        invalid_axes.operator_request(&path).is_err(),
        "reused forward/up base axis must fail before an operator request is built"
    );

    Python::initialize();
    Python::attach(|py| {
        assert!(
            invalid_scale.to_kwargs_raw(py).is_err(),
            "invalid global_scale must fail before raw kwargs conversion"
        );
        assert!(
            invalid_axes.to_kwargs_raw(py).is_err(),
            "reused forward/up base axis must fail before raw kwargs conversion"
        );
    });
}

#[test]
fn ply_importer_rejects_unknown_color_tokens_at_both_boundaries() {
    let builder_error = PlyImporter::builder()
        .import_colors("INVALID")
        .build()
        .expect_err("builder must validate PLY color enum tokens");
    assert!(matches!(
        builder_error,
        BlError::ValueError(message) if message.contains("import_colors")
    ));

    let direct = PlyImporter {
        import_colors: "INVALID".to_owned(),
        ..PlyImporter::default()
    };
    let dir = tempdir().unwrap();
    let path = dir.path().join("invalid-color.ply");
    std::fs::write(&path, b"ply\n").unwrap();
    let request_error = direct
        .operator_request(&path)
        .expect_err("direct struct literals must validate before dispatch");
    assert!(matches!(
        request_error,
        BlError::ValueError(message) if message.contains("import_colors")
    ));

    Python::initialize();
    Python::attach(|py| {
        let raw_error = direct.to_kwargs_raw(py);
        assert!(matches!(
            raw_error,
            Err(BlError::ValueError(message)) if message.contains("import_colors")
        ));
    });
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
    assert!(
        UsdExporter::default()
            .check_export_filepath("scene.obj")
            .is_err()
    );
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
