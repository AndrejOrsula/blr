//! Compile-time check for the public API wired through `blr_sys` (G5).
//!
//! The functions that touch Blender's Python runtime are never executed by host CI (there is no
//! Blender runtime there); they exist purely to type-check that the wired API composes. A small set
//! of assertions that do *not* require Python are run as real tests.
#![expect(
    dead_code,
    unused_variables,
    reason = "type-check-only scenarios are never called and bind values they do not use"
)]

use blr::domain::{OperatorOutcome, OperatorOutcomeError, OperatorStatus};
use blr::export::{
    AbcExporter, BlendExport, BlendExporter, DaeExporter, ExportRequest, FbxExporter, GltfExporter,
    ObjExporter, PlyExporter, StlExporter, UsdExporter, X3dExporter,
};
use blr::import::{
    BlendImport, BlendImporter, DaeImporter, ObjImporter, PlyImporter, SvgImporter, X3dImporter,
};
use blr::prelude::{
    BlError, BlResult, BlendProject, BlenderSession, Light_type, Object, Object_mode,
    OperatorArguments, OperatorId, OperatorValue, PrimitiveUvs, PyObjectBase, bpy,
};
use blr::pyo3::types::{PyAnyMethods, PyDictMethods};
use blr::runtime::OperatorExecutionError;
use blr::types::Mesh;
use nalgebra::UnitQuaternion;
use pyo3::Python;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;

mod common;

use common::RecordingOperatorExecutor;
#[cfg(unix)]
use std::ffi::OsStr;

use blr::enums::{
    AlembicNgonMethod, AlembicQuadMethod, AxisEnum, DependencyGraphEvaluationMode, DirectionXYZ,
    ExportPathMode, FbxApplyScaleMode, FbxArmatureNodeType, FbxBatchMode, FbxMeshSmoothMode,
    FbxObjectType, GltfAnimationMode, GltfFormat, GltfImageFormat, GltfLightingMode,
    GltfMaterialMode, GltfNegativeFrameMode, GltfUiTab, GltfVertexColorMode, PlyImportColors,
    SceneEvaluationMode, UsdTextureExportMode, VertexColorMode,
};
use pyo3::exceptions::PyValueError;
use std::process::Output;
use std::{env, fs};

fn assert_valid_export<E: BlendExport>(exporter: &E, extension: &str) {
    let mut executor = RecordingOperatorExecutor::default();
    let path = exporter
        .export_with(&mut executor, format!("scene.{extension}"))
        .expect("valid exporter configuration must dispatch");
    assert_eq!(
        path.extension().and_then(|value| value.to_str()),
        Some(extension),
        "exported path must retain the requested extension"
    );
    assert_eq!(
        executor.requests.len(),
        1,
        "valid export must dispatch exactly one operator request"
    );
}

struct CustomExporter;

impl BlendExport for CustomExporter {
    const EXTENSIONS: &'static [&'static str] = &["custom"];

    fn extension(&self) -> &'static str {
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
fn smoke_project(py: Python<'_>) -> BlResult<()> {
    let session = BlenderSession::from_attached(py)?;
    let project = BlendProject::empty(&session)?;
    let opened = BlendProject::open(&session, "scene.blend")?;
    let _saved = opened.save("out.blend")?;
    opened.export(&GltfExporter::default(), "out.glb")?;
    opened.export_default("out.obj")?;
    opened.import_default("in.obj")?;
    Ok(())
}

/// `Object` ergonomics including the math-layer transform helpers.
fn smoke_object(py: Python<'_>) -> BlResult<()> {
    use blr::{MeshExt, ObjectExt, ObjectPrimitivesExt};
    let session = BlenderSession::from_attached(py)?;
    let access = session.access(py)?;
    let mesh_obj = Object::try_new_mesh(access, [0.0, 0.0, 0.0], [0.0, 0.0, 0.0])?;
    let cube = Object::try_new_mesh_primitive_cube(
        access,
        1.0,
        PrimitiveUvs::Generate,
        [0.0; 3],
        [0.0; 3],
        [1.0; 3],
    )?;
    let light = Object::try_new_light(access, Light_type::Point, [0.0; 3], [0.0; 3])?;

    // Transform via the math layer.
    cube.translate(access, [1.0, 2.0, 3.0])?;
    cube.resize(access, [2.0, 2.0, 2.0])?;
    cube.rotate_euler(access, [0.1, 0.2, 0.3])?;
    cube.rotate_quaternion(access, UnitQuaternion::identity())?;
    cube.set_mode(access, Object_mode::Object)?;

    let by_name = Object::from_name(access, "Cube")?;
    let optional_by_name = Object::try_from_name(access, "Cube")?.expect("existing object");
    let missing_optional = Object::try_from_name(access, "MissingOptionalLookup")?;
    assert!(
        missing_optional.is_none(),
        "optional lookup must return none for a missing object"
    );
    let missing_required = Object::from_name(access, "MissingRequiredLookup");
    assert!(
        matches!(missing_required, Err(BlError::ValueError(_))),
        "required lookup must return a value error for a missing object"
    );
    let _same_object = optional_by_name;
    // Check that Mesh::from_name accepts the same key type as Object::from_name.
    let _mesh_by_name = Mesh::from_name(access, "Cube")?;
    Ok(())
}

#[test]
#[ignore = "requires live bpy runtime; run one test per process in the bpy container"]
fn object_name_lookup_contract() -> BlResult<()> {
    use blr::ObjectExt;

    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let session = BlenderSession::from_attached(py)?;
        let _blend = BlendProject::empty(&session)?;
        let access = session.access(py)?;
        let object = Object::try_new_mesh(access, [0.0; 3], [0.0; 3])?;
        object.bind(py).setattr("name", "LookupProbe")?;

        assert!(
            Object::try_from_name(access, "LookupProbe")?.is_some(),
            "existing object lookup must succeed"
        );
        assert!(
            Object::try_from_name(access, "MissingOptionalLookup")?.is_none(),
            "optional lookup must return none for a missing object"
        );
        assert!(
            matches!(
                Object::from_name(access, "MissingRequiredLookup"),
                Err(BlError::ValueError(_))
            ),
            "missing required object lookup must return a value error"
        );
        Ok(())
    })
}

/// Dynamic context accessor: `active_object` -> `Option<Object>`.
fn smoke_context(py: Python<'_>) -> BlResult<Option<Object>> {
    let active: Option<Object> = bpy::context_manifest::active_object(py)?;
    let selected: Vec<Object> = bpy::context_manifest::selected_objects(py)?;
    // Tier-1 RNA-backed accessor.
    let _scene = bpy::context::scene(py)?;
    Ok(active)
}

/// Mesh ergonomics: from raw data.
fn smoke_mesh(py: Python<'_>, mesh: &Mesh) -> BlResult<Mesh> {
    use blr::MeshExt;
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
fn smoke_export_kwargs(py: Python<'_>) -> BlResult<()> {
    let exporter = GltfExporter::builder()
        .export_format(GltfFormat::Glb)
        .build()?;
    let _kwargs = exporter.to_kwargs_raw(py)?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Runnable assertions that do not require a Blender runtime.
// ---------------------------------------------------------------------------------------------

#[test]
fn export_extension_dispatch_is_case_insensitive() {
    // Upper-case extensions must still resolve.
    assert!(
        matches!(
            BlendExporter::from_filepath_extension("MODEL.OBJ")
                .expect("uppercase OBJ extension must dispatch to the exporter"),
            BlendExporter::Obj(_)
        ),
        "uppercase obj extension must select the obj exporter"
    );
    assert!(
        matches!(
            BlendImporter::from_filepath_extension("LOGO.SVG")
                .expect("uppercase SVG extension must dispatch to the importer"),
            BlendImporter::Svg(_)
        ),
        "uppercase svg extension must select the svg importer"
    );
}

#[test]
fn typed_gltf_format_selects_extension() {
    // glb vs gltf is driven by the export_format string.
    assert_eq!(
        GltfExporter::builder()
            .export_format(GltfFormat::Glb)
            .build()
            .expect("defaulted glTF builder")
            .extension(),
        "glb"
    );
    assert_eq!(
        GltfExporter::builder()
            .export_format(GltfFormat::Separate)
            .build()
            .expect("defaulted glTF builder")
            .extension(),
        "gltf"
    );
}

#[test]
fn gltf_export_format_accepts_only_blender_tokens_at_builder_and_request() {
    for (format, token) in [
        (GltfFormat::Glb, "GLB"),
        (GltfFormat::Separate, "GLTF_SEPARATE"),
    ] {
        let exporter = GltfExporter::builder()
            .export_format(format)
            .build()
            .expect("Blender's glTF export_format tokens must build");
        let ExportRequest {
            filepath: path,
            request,
        } = exporter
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

    assert!(
        "INVALID".parse::<GltfFormat>().is_err(),
        "unknown gltf format token must be rejected"
    );
}

#[test]
fn gltf_export_format_preserves_wire_token_in_raw_kwargs() {
    Python::initialize();
    Python::attach(|py| {
        for (format, token) in [
            (GltfFormat::Glb, "GLB"),
            (GltfFormat::Separate, "GLTF_SEPARATE"),
        ] {
            let exporter = GltfExporter::builder()
                .export_format(format)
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
    });
}

#[test]
fn active_exporter_defaults_preserve_enum_wire_tokens() {
    fn assert_token(arguments: &OperatorArguments, field: &str, expected: &str) {
        assert_eq!(
            arguments.get(field),
            Some(&OperatorValue::String(expected.to_owned())),
            "{field} must retain its Blender wire token"
        );
    }

    let abc = AbcExporter::default().operator_arguments();
    assert_token(&abc, "quad_method", "SHORTEST_DIAGONAL");
    assert_token(&abc, "ngon_method", "BEAUTY");
    assert_token(&abc, "evaluation_mode", "RENDER");

    let fbx = FbxExporter::default().operator_arguments();
    assert_token(&fbx, "apply_scale_options", "FBX_SCALE_NONE");
    assert_token(&fbx, "mesh_smooth_type", "OFF");
    assert_token(&fbx, "colors_type", "SRGB");
    assert_token(&fbx, "armature_nodetype", "NULL");
    assert_token(&fbx, "path_mode", "AUTO");
    assert_token(&fbx, "batch_mode", "OFF");
    let expected_types = HashSet::from([
        "EMPTY".to_owned(),
        "CAMERA".to_owned(),
        "LIGHT".to_owned(),
        "ARMATURE".to_owned(),
        "MESH".to_owned(),
        "OTHER".to_owned(),
    ]);
    assert_eq!(
        fbx.get("object_types"),
        Some(&OperatorValue::StringSet(expected_types)),
        "FBX object types remain a canonical wire string set"
    );

    let gltf = GltfExporter::default().operator_arguments();
    assert_token(&gltf, "export_import_convert_lighting_mode", "SPEC");
    assert_token(&gltf, "export_format", "GLB");
    assert_token(&gltf, "ui_tab", "GENERAL");
    assert_token(&gltf, "export_image_format", "AUTO");
    assert_token(&gltf, "export_materials", "EXPORT");
    assert_token(&gltf, "export_vertex_color", "MATERIAL");
    assert_token(&gltf, "export_animation_mode", "ACTIONS");
    assert_token(&gltf, "export_negative_frame", "SLIDE");

    let obj = ObjExporter::default().operator_arguments();
    assert_token(&obj, "export_eval_mode", "DAG_EVAL_VIEWPORT");
    assert_token(&obj, "path_mode", "AUTO");
    assert_token(
        &PlyExporter::default().operator_arguments(),
        "export_colors",
        "SRGB",
    );
    assert_token(
        &StlExporter::default().operator_arguments(),
        "evaluation_mode",
        "DAG_EVAL_VIEWPORT",
    );
    let usd = UsdExporter::default().operator_arguments();
    assert_token(&usd, "evaluation_mode", "RENDER");
    assert_token(&usd, "export_textures_mode", "NEW");

    assert!(
        "INVALID".parse::<AlembicQuadMethod>().is_err(),
        "unknown alembic quad method must be rejected"
    );
    assert!(
        "INVALID".parse::<FbxObjectType>().is_err(),
        "unknown fbx object type must be rejected"
    );
    assert!(
        "INVALID".parse::<VertexColorMode>().is_err(),
        "unknown vertex color mode must be rejected"
    );

    assert_valid_export(&AbcExporter::default(), "abc");
    assert_valid_export(&FbxExporter::default(), "fbx");
    assert_valid_export(&GltfExporter::default(), "glb");
    assert_valid_export(&ObjExporter::default(), "obj");
    assert_valid_export(&PlyExporter::default(), "ply");
    assert_valid_export(&StlExporter::default(), "stl");
    assert_valid_export(&UsdExporter::default(), "usd");
}

#[test]
fn exporter_builders_accept_typed_enum_values_and_emit_their_tokens() {
    fn assert_token(arguments: &OperatorArguments, field: &str, expected: &str) {
        assert_eq!(
            arguments.get(field),
            Some(&OperatorValue::String(expected.to_owned()))
        );
    }

    let abc = AbcExporter::builder()
        .quad_method(AlembicQuadMethod::Fixed)
        .ngon_method(AlembicNgonMethod::Clip)
        .evaluation_mode(SceneEvaluationMode::Viewport)
        .build()
        .expect("valid Alembic exporter options must build")
        .operator_arguments();
    assert_token(&abc, "quad_method", "FIXED");
    assert_token(&abc, "ngon_method", "CLIP");
    assert_token(&abc, "evaluation_mode", "VIEWPORT");

    let fbx = FbxExporter::builder()
        .apply_scale_options(FbxApplyScaleMode::All)
        .object_types(HashSet::from([FbxObjectType::Camera, FbxObjectType::Mesh]))
        .mesh_smooth_type(FbxMeshSmoothMode::SmoothGroup)
        .colors_type(VertexColorMode::Linear)
        .armature_nodetype(FbxArmatureNodeType::LimbNode)
        .path_mode(ExportPathMode::Copy)
        .batch_mode(FbxBatchMode::SceneCollection)
        .build()
        .expect("valid FBX exporter options must build")
        .operator_arguments();
    assert_token(&fbx, "apply_scale_options", "FBX_SCALE_ALL");
    assert_token(&fbx, "mesh_smooth_type", "SMOOTH_GROUP");
    assert_token(&fbx, "colors_type", "LINEAR");
    assert_token(&fbx, "armature_nodetype", "LIMBNODE");
    assert_token(&fbx, "path_mode", "COPY");
    assert_token(&fbx, "batch_mode", "SCENE_COLLECTION");
    assert_eq!(
        fbx.get("object_types"),
        Some(&OperatorValue::StringSet(
            ["CAMERA", "MESH"].into_iter().map(str::to_owned).collect()
        ))
    );

    let gltf = GltfExporter::builder()
        .export_import_convert_lighting_mode(GltfLightingMode::Raw)
        .export_format(GltfFormat::Separate)
        .ui_tab(GltfUiTab::Animation)
        .export_image_format(GltfImageFormat::Jpeg)
        .export_materials(GltfMaterialMode::Viewport)
        .export_vertex_color(GltfVertexColorMode::Name)
        .export_animation_mode(GltfAnimationMode::Scene)
        .export_negative_frame(GltfNegativeFrameMode::Crop)
        .build()
        .expect("valid glTF exporter options must build")
        .operator_arguments();
    assert_token(&gltf, "export_import_convert_lighting_mode", "RAW");
    assert_token(&gltf, "export_format", "GLTF_SEPARATE");
    assert_token(&gltf, "ui_tab", "ANIMATION");
    assert_token(&gltf, "export_image_format", "JPEG");
    assert_token(&gltf, "export_materials", "VIEWPORT");
    assert_token(&gltf, "export_vertex_color", "NAME");
    assert_token(&gltf, "export_animation_mode", "SCENE");
    assert_token(&gltf, "export_negative_frame", "CROP");

    let obj = ObjExporter::builder()
        .export_eval_mode(DependencyGraphEvaluationMode::Render)
        .path_mode(ExportPathMode::Relative)
        .build()
        .expect("valid OBJ exporter options must build")
        .operator_arguments();
    assert_token(&obj, "export_eval_mode", "DAG_EVAL_RENDER");
    assert_token(&obj, "path_mode", "RELATIVE");

    let ply = PlyExporter::builder()
        .export_colors(VertexColorMode::None)
        .build()
        .expect("valid PLY exporter options must build")
        .operator_arguments();
    assert_token(&ply, "export_colors", "NONE");

    let stl = StlExporter::builder()
        .evaluation_mode(DependencyGraphEvaluationMode::Render)
        .build()
        .expect("valid STL exporter options must build")
        .operator_arguments();
    assert_token(&stl, "evaluation_mode", "DAG_EVAL_RENDER");

    let usd = UsdExporter::builder()
        .evaluation_mode(SceneEvaluationMode::Viewport)
        .export_textures_mode(UsdTextureExportMode::Keep)
        .build()
        .expect("valid USD exporter options must build")
        .operator_arguments();
    assert_token(&usd, "evaluation_mode", "VIEWPORT");
    assert_token(&usd, "export_textures_mode", "KEEP");
}

#[test]
fn unknown_and_missing_extensions_error() {
    assert!(
        BlendExporter::from_filepath_extension("model.xyz").is_err(),
        "unknown export extension must be rejected"
    );
    assert!(
        BlendExporter::from_filepath_extension("noext").is_err(),
        "missing export extension must be rejected"
    );
    assert!(
        BlendImporter::from_filepath_extension("model.xyz").is_err(),
        "unknown import extension must be rejected"
    );
}

#[test]
fn extension_dispatch_selects_container_variants_case_insensitively() {
    for (path, extension) in [
        ("scene.glb", "glb"),
        ("SCENE.GLB", "glb"),
        ("scene.gltf", "gltf"),
    ] {
        let exporter = BlendExporter::from_filepath_extension(path).expect(path);
        assert!(matches!(exporter, BlendExporter::Gltf(_)), "{path}");
        assert_eq!(exporter.extension(), extension, "{path}");
        assert!(
            matches!(
                BlendImporter::from_filepath_extension(path).expect(path),
                BlendImporter::Gltf(_)
            ),
            "{path}"
        );
    }
    for path in ["scene.usd", "scene.usda", "scene.usdc", "scene.USDZ"] {
        let exporter = BlendExporter::from_filepath_extension(path).expect(path);
        assert!(matches!(exporter, BlendExporter::Usd(_)), "{path}");
        assert_eq!(exporter.extension(), "usd", "{path}");
        assert!(
            matches!(
                BlendImporter::from_filepath_extension(path).expect(path),
                BlendImporter::Usd(_)
            ),
            "{path}"
        );
    }
    let wrl = BlendImporter::from_filepath_extension("scene.wrl")
        .expect_err("VRML maps to the unavailable X3D importer");
    assert!(
        wrl.to_string().contains("X3D import is unavailable"),
        "{wrl}"
    );
}

#[cfg(unix)]
#[test]
fn extension_dispatch_rejects_a_non_utf8_extension() {
    use std::os::unix::ffi::OsStrExt;
    let path = Path::new(OsStr::from_bytes(b"scene.\xff"));
    let export = BlendExporter::from_filepath_extension(path).expect_err("non-UTF-8 export");
    let import = BlendImporter::from_filepath_extension(path).expect_err("non-UTF-8 import");
    for error in [export, import] {
        assert!(error.to_string().contains("not valid UTF-8"), "{error}");
    }
}

#[test]
fn io_builder_facades_return_results_without_panicking() {
    let importer = ObjImporter::builder().build();
    assert!(importer.is_ok(), "default obj importer options must build");
    let ply_importer = PlyImporter::builder().build();
    assert!(
        ply_importer.is_ok(),
        "default ply importer options must build"
    );

    let exporter = GltfExporter::builder()
        .export_format(GltfFormat::Glb)
        .build();
    assert!(exporter.is_ok(), "default gltf exporter options must build");
}

#[test]
fn removed_collada_x3d_report_unsupported() {
    fn assert_value_error(result: BlResult<impl Sized>, expected: &str) {
        let error = result.err().expect("expected unsupported format error");
        match error {
            BlError::ValueError(detail) => assert_eq!(detail, expected),
            error => panic!("expected ValueError({expected:?}), got {error:?}"),
        }
    }

    assert_value_error(
        DaeExporter::default().operator(),
        "COLLADA export is unavailable",
    );
    assert_value_error(
        X3dExporter::default().operator(),
        "X3D export is unavailable",
    );
    assert_value_error(
        DaeImporter::default().operator(),
        "COLLADA import is unavailable",
    );
    assert_value_error(
        X3dImporter::default().operator(),
        "X3D import is unavailable",
    );

    for (path, format) in [("scene.dae", "COLLADA"), ("scene.x3d", "X3D")] {
        assert_value_error(
            BlendExporter::from_filepath_extension(path),
            &format!("{format} export is unavailable"),
        );
        assert_value_error(
            BlendImporter::from_filepath_extension(path),
            &format!("{format} import is unavailable"),
        );
    }
}

#[test]
fn custom_import_export_implementations_use_the_wire_neutral_contract() {
    let dir =
        tempfile::tempdir().expect("custom import/export fixture needs a temporary directory");
    let source = dir.path().join("source.custom");
    fs::write(&source, b"custom format fixture")
        .expect("custom importer fixture file must be written");
    let mut executor = RecordingOperatorExecutor::default();

    CustomImporter
        .import_with(&mut executor, &source)
        .expect("custom importer must accept its .custom fixture");
    let target = CustomExporter
        .export_with(&mut executor, dir.path().join("target"))
        .expect("custom exporter must return its requested target path");

    assert_eq!(
        target
            .extension()
            .expect("custom export target has a .custom extension"),
        "custom"
    );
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
    assert!(
        BlendImporter::from_filepath_extension("materials.mtl").is_err(),
        "material sidecar must not dispatch as a scene import"
    );
    // The scene file itself still resolves.
    assert!(
        matches!(
            BlendImporter::from_filepath_extension("scene.obj")
                .expect("OBJ scene extension must dispatch to the importer"),
            BlendImporter::Obj(_)
        ),
        "obj scene extension must select the obj importer"
    );
}

#[test]
fn import_rejects_file_whose_extension_is_outside_the_importer_family() {
    let dir = tempfile::tempdir()
        .expect("import filepath validation fixture needs a temporary directory");

    // Existing file whose extension the importer does not recognize -> rejected before the
    // Blender operator is ever invoked.
    let wrong = dir.path().join("model.txt");
    fs::write(&wrong, b"x").expect("wrong-extension import fixture must exist");
    assert!(
        ObjImporter::default()
            .check_import_filepath(&wrong)
            .is_err(),
        "wrong-extension import must be rejected before operator dispatch"
    );

    // Existing file with a recognized extension -> accepted.
    let right = dir.path().join("model.obj");
    fs::write(&right, b"x").expect("recognized-extension import fixture must exist");
    assert!(
        ObjImporter::default().check_import_filepath(&right).is_ok(),
        "existing recognized obj path must be accepted"
    );

    // Existing file with no extension -> accepted: the importer was chosen explicitly, so there
    // is nothing to infer or contradict.
    let noext = dir.path().join("modelfile");
    fs::write(&noext, b"x").expect("explicit-import no-extension fixture must exist");
    assert!(
        ObjImporter::default().check_import_filepath(&noext).is_ok(),
        "explicit obj importer must accept a path without an extension"
    );

    // Non-existent file -> still rejected (pre-existing behavior preserved).
    assert!(
        ObjImporter::default()
            .check_import_filepath(dir.path().join("nope.obj"))
            .is_err(),
        "a missing import file must remain rejected"
    );
}

#[test]
fn operator_executor_seam_records_export_without_python() {
    let mut executor = RecordingOperatorExecutor::default();

    let path = ObjExporter::default()
        .export_with(&mut executor, "model")
        .expect("recording executor must accept the OBJ export request");

    assert_eq!(path, PathBuf::from("model.obj"));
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
    let dir = tempfile::tempdir().expect("recorded OBJ import fixture needs a temporary directory");
    let path = dir.path().join("model.obj");
    fs::write(&path, b"# host-only seam test")
        .expect("recorded OBJ import fixture file must be written");
    let mut executor = RecordingOperatorExecutor::default();

    ObjImporter::default()
        .import_with(&mut executor, &path)
        .expect("recording executor must accept the OBJ import request");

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
    let dir = tempfile::tempdir().expect("cancelled import fixture needs a temporary directory");
    let path = dir.path().join("model.obj");
    fs::write(&path, b"# host-only cancellation test")
        .expect("cancelled OBJ import fixture file must be written");
    let mut executor = RecordingOperatorExecutor::new_with_outcome(
        OperatorOutcome::from_statuses(["CANCELLED"])
            .expect("CANCELLED is a valid recorded operator status"),
    );

    let error = ObjImporter::default()
        .import_with(&mut executor, &path)
        .expect_err("CANCELLED must not be reported as a successful import");
    assert!(
        error.to_string().contains("CANCELLED"),
        "import error must retain the cancelled status"
    );
}

#[test]
fn export_rejects_cancelled_recorded_outcome_and_returns_no_success_path() {
    let dir = tempfile::tempdir().expect("cancelled export fixture needs a temporary directory");
    let mut executor = RecordingOperatorExecutor::new_with_outcome(
        OperatorOutcome::from_statuses(["CANCELLED"])
            .expect("CANCELLED is a valid recorded operator status"),
    );

    let path = dir.path().join("cancelled.obj");
    let error = ObjExporter::default()
        .export_with(&mut executor, &path)
        .expect_err("CANCELLED must not be reported as a successful export");
    assert!(
        error.to_string().contains("CANCELLED"),
        "export error must retain the cancelled status"
    );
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
    assert!(
        matches!(
            converted,
            BlError::PartialMutation { source, .. }
                if matches!(*source, BlError::PrimaryAndCleanup { .. })
        ),
        "partial mutation must retain the paired adapter failure"
    );

    let python_error = PyValueError::new_err("python adapter failure");
    let converted = BlError::from(OperatorExecutionError::Adapter(Box::new(python_error)));
    assert!(
        matches!(
            converted,
            BlError::PartialMutation { source, .. } if matches!(source.as_ref(), BlError::PyError(_))
        ),
        "partial mutation must retain the python adapter failure"
    );

    let converted = BlError::from(OperatorExecutionError::Outcome(
        OperatorOutcomeError::Cancelled {
            statuses: vec![OperatorStatus::Cancelled],
        },
    ));
    assert!(
        matches!(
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
        ),
        "partial mutation must retain operation context"
    );
}

#[test]
fn recording_adapter_errors_reach_import_facade_without_stringification() {
    let dir =
        tempfile::tempdir().expect("recorded adapter-error fixture needs a temporary directory");
    let path = dir.path().join("model.obj");
    fs::write(&path, b"host-only adapter error test")
        .expect("adapter-error OBJ fixture file must be written");
    let mut executor = RecordingOperatorExecutor::new_with_error(OperatorExecutionError::Adapter(
        Box::new(BlError::ValueError("preserved adapter value".to_owned())),
    ));

    let error = ObjImporter::default()
        .import_with(&mut executor, &path)
        .expect_err("adapter failures must reach the facade");
    assert!(
        matches!(
            error,
            BlError::PartialMutation {
                operation: "asset import",
                completed_steps: 0,
                source,
            } if matches!(source.as_ref(), BlError::ValueError(message) if message == "preserved adapter value")
        ),
        "asset import adapter failure must report partial mutation"
    );
}

/// Every `domain/*.rs` file except `mod.rs`, by module name, read from the directory itself.
fn domain_module_names(domain: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(domain)
        .expect("the domain directory must be readable")
        .map(|entry| entry.expect("a domain entry must be readable").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "rs"))
        .map(|path| {
            path.file_stem()
                .expect("a .rs file has a stem")
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| name != "mod")
        .collect();
    names.sort();
    names
}

/// Compiles the domain module tree in `domain` and the operator executor as one standalone
/// library with no external crates, returning the compiler output.
fn compile_domain_oracle(domain: &Path, executor: &Path, scratch: &Path) -> Output {
    let domain_path = format!("{:?}", domain.join("mod.rs").to_string_lossy());
    let executor_path = format!("{:?}", executor.to_string_lossy());
    let fixture = scratch.join("domain_purity_oracle.rs");
    let output = scratch.join("domain_purity_oracle.rlib");
    // `domain/mod.rs` is the module root, so every `mod` it declares compiles from its directory.
    let source = format!(
        r"
#[path = {domain_path}]
mod domain;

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
"
    );
    fs::write(&fixture, source).expect("the purity oracle fixture must be writable");

    let rustc = env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    Command::new(rustc)
        .arg("--edition=2024")
        .arg("--crate-name")
        .arg("blr_domain_purity_oracle")
        .arg("--crate-type=lib")
        .arg(&fixture)
        .arg("-o")
        .arg(&output)
        .output()
        .expect("rustc must be available for the domain purity oracle")
}

#[test]
fn domain_operator_and_executor_compile_without_external_crates() {
    let temporary =
        tempfile::tempdir().expect("operator seam compile oracle needs a temporary directory");
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let operator_path = format!(
        "{:?}",
        manifest_dir
            .join("src/domain/operator.rs")
            .to_string_lossy()
    );
    let execution_path = format!(
        "{:?}",
        manifest_dir
            .join("src/domain/execution.rs")
            .to_string_lossy()
    );
    let executor_path = format!(
        "{:?}",
        manifest_dir
            .join("src/runtime/executor.rs")
            .to_string_lossy()
    );
    let fixture = temporary.path().join("operator_seam_oracle.rs");
    let output = temporary.path().join("operator_seam_oracle.rlib");
    let source = format!(
        r"
#[path = {operator_path}]
mod operator;

mod domain {{
    pub use super::operator::*;

    #[path = {execution_path}]
    pub(crate) mod execution;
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
"
    );
    fs::write(&fixture, source).expect("operator seam oracle source must be written");
    let compiled = Command::new(env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .arg("--edition=2024")
        .arg("--crate-name")
        .arg("blr_operator_seam_oracle")
        .arg("--crate-type=lib")
        .arg(&fixture)
        .arg("-o")
        .arg(&output)
        .output()
        .expect("rustc must be available for the operator seam oracle");
    assert!(
        compiled.status.success(),
        "operator seam oracle failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&compiled.stdout),
        String::from_utf8_lossy(&compiled.stderr)
    );
}

/// Copies `domain/*.rs` into a fresh directory so a negative control can edit one file.
fn copy_domain(domain: &Path, target: &Path) {
    fs::create_dir_all(target).expect("the domain copy directory must be creatable");
    for entry in fs::read_dir(domain).expect("the domain directory must be readable") {
        let path = entry.expect("a domain entry must be readable").path();
        if path.extension().is_some_and(|extension| extension == "rs") {
            let name = path.file_name().expect("a domain entry has a file name");
            fs::copy(&path, target.join(name)).expect("a domain file must be copyable");
        }
    }
}

#[test]
fn every_domain_module_and_the_executor_compile_without_external_crates() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let domain = manifest_dir.join("src/domain");
    let executor = manifest_dir.join("src/runtime/executor.rs");
    let modules = domain_module_names(&domain);
    assert!(
        modules.len() >= 3,
        "the domain directory must still hold its modules: {modules:?}"
    );

    // Every file in the directory is part of the module tree the oracle compiles.
    let root = fs::read_to_string(domain.join("mod.rs")).expect("domain/mod.rs is readable");
    for module in &modules {
        assert!(
            root.lines().any(|line| {
                let line = line.trim();
                line == format!("mod {module};") || line == format!("pub(crate) mod {module};")
            }),
            "domain/mod.rs must declare `mod {module};` (or `pub(crate) mod {module};`) so the \
             purity oracle compiles it"
        );
    }

    let temporary = tempfile::tempdir().expect("a temporary directory can be created");
    let pure = compile_domain_oracle(&domain, &executor, temporary.path());
    assert!(
        pure.status.success(),
        "standalone domain purity oracle failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&pure.stdout),
        String::from_utf8_lossy(&pure.stderr)
    );

    // Negative control: an external crate in any one domain file must fail the oracle.
    let files = modules.iter().map(String::as_str).chain(["mod"]);
    for file in files {
        let scratch = temporary.path().join(format!("impure_{file}"));
        let copy = scratch.join("domain");
        copy_domain(&domain, &copy);
        let path = copy.join(format!("{file}.rs"));
        let mut source = fs::read_to_string(&path).expect("the copied domain file is readable");
        source.push_str("\nuse pyo3 as _;\n");
        fs::write(&path, source).expect("the copied domain file is writable");
        let impure = compile_domain_oracle(&copy, &executor, &scratch);
        assert!(
            !impure.status.success(),
            "the purity oracle must reject an external crate in domain/{file}.rs"
        );
    }
}

#[test]
fn every_supported_format_builds_a_wire_neutral_request() {
    let dir =
        tempfile::tempdir().expect("wire-neutral request fixtures need a temporary directory");
    let mut executor = RecordingOperatorExecutor::default();

    for extension in ["abc", "fbx", "gltf", "obj", "ply", "stl", "svg", "usd"] {
        let path = dir.path().join(format!("source.{extension}"));
        fs::write(&path, b"host-only request construction")
            .expect("supported import request fixture file must be written");
        BlendImporter::from_filepath_extension(&path)
            .expect("supported source extension must select an importer")
            .import_with(&mut executor, &path)
            .expect("recording executor must accept each supported import request");
        assert_eq!(
            executor
                .requests
                .last()
                .expect("each supported import must append a recorded request")
                .arguments()
                .get("filepath"),
            Some(&OperatorValue::Path(path))
        );
    }

    for extension in ["abc", "fbx", "gltf", "obj", "ply", "stl", "usd"] {
        let path = dir.path().join(format!("target.{extension}"));
        let effective = BlendExporter::from_filepath_extension(&path)
            .expect("supported target extension must select an exporter")
            .export_with(&mut executor, &path)
            .expect("recording executor must accept each supported export request");
        assert_eq!(effective, path);
        assert_eq!(
            executor
                .requests
                .last()
                .expect("each supported export must append a recorded request")
                .arguments()
                .get("filepath"),
            Some(&OperatorValue::Path(path))
        );
    }

    assert_eq!(executor.requests.len(), 15);
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one case matrix reads clearest in sequence; each case carries its own context string"
)]
fn operator_arguments_preserve_config_fields_and_wire_values() {
    let importer = ObjImporter::builder()
        .global_scale(3.0)
        .forward_axis(DirectionXYZ::NegY)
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
        .forward_axis(DirectionXYZ::NegX)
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

    assert!(
        matches!(
            AbcExporter::default().operator_arguments().get("xsamples"),
            Some(OperatorValue::Unsigned(_))
        ),
        "alembic samples must use unsigned wire values"
    );
    assert!(
        matches!(
            FbxExporter::default()
                .operator_arguments()
                .get("object_types"),
            Some(OperatorValue::StringSet(values)) if !values.is_empty()
        ),
        "fbx object types must contain wire values"
    );
}

#[test]
fn ply_importer_exposes_options_and_wire_values() {
    let importer = PlyImporter::builder()
        .global_scale(2.5)
        .use_scene_unit(true)
        .forward_axis(AxisEnum::from(DirectionXYZ::NegX))
        .up_axis(AxisEnum::from(DirectionXYZ::NegY))
        .merge_verts(true)
        .import_colors(PlyImportColors::None)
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

    let dir =
        tempfile::tempdir().expect("configured PLY request fixture needs a temporary directory");
    let path = dir.path().join("configured.ply");
    fs::write(&path, b"ply\n").expect("configured PLY import fixture file must be written");
    let mut executor = RecordingOperatorExecutor::default();
    importer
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
#[allow(
    clippy::float_cmp,
    reason = "the binary-exact 2.5 scale converts to a Python float without rounding"
)]
fn ply_importer_valid_options_convert_to_raw_kwargs() {
    let importer = PlyImporter::builder()
        .global_scale(2.5)
        .use_scene_unit(true)
        .forward_axis(AxisEnum::from(DirectionXYZ::NegX))
        .up_axis(AxisEnum::from(DirectionXYZ::NegY))
        .merge_verts(true)
        .import_colors(PlyImportColors::Linear)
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
                .expect("use_scene_unit must be a Python bool"),
            "use_scene_unit must remain enabled in raw kwargs"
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
                .expect("merge_verts must be a Python bool"),
            "merge_verts must remain enabled in raw kwargs"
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
                .expect("import_attributes must be a Python bool"),
            "import_attributes must remain disabled in raw kwargs"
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
        (DirectionXYZ::PosX, DirectionXYZ::NegX),
        (DirectionXYZ::NegX, DirectionXYZ::PosX),
        (DirectionXYZ::PosY, DirectionXYZ::NegY),
        (DirectionXYZ::NegY, DirectionXYZ::PosY),
        (DirectionXYZ::PosZ, DirectionXYZ::NegZ),
        (DirectionXYZ::NegZ, DirectionXYZ::PosZ),
    ];
    for (forward, up) in reused_axis_pairs {
        assert!(
            PlyImporter::builder()
                .forward_axis(AxisEnum::from(forward))
                .up_axis(AxisEnum::from(up))
                .build()
                .is_err(),
            "forward/up axes sharing {forward:?} base must fail in the builder"
        );
    }

    let dir = tempfile::tempdir().expect("invalid PLY option fixture needs a temporary directory");
    let path = dir.path().join("invalid-options.ply");
    fs::write(&path, b"ply\n").expect("invalid-option PLY fixture file must be written");
    let invalid_scale = PlyImporter {
        global_scale: f32::NAN,
        ..PlyImporter::default()
    };
    assert!(
        invalid_scale.operator_request(&path).is_err(),
        "invalid global_scale must fail before an operator request is built"
    );
    let invalid_axes = PlyImporter {
        forward_axis: AxisEnum::from(DirectionXYZ::NegZ),
        up_axis: AxisEnum::from(DirectionXYZ::PosZ),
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
fn ply_importer_color_parser_rejects_unknown_tokens() {
    assert!(
        "INVALID".parse::<PlyImportColors>().is_err(),
        "unknown ply import color token must be rejected"
    );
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
            .is_err(),
        "usd exporter must reject a foreign extension"
    );
}

#[test]
fn smoke_exporter_dispatch_and_operators() {
    // Builder configures the chosen extension.
    let gltf = GltfExporter::builder()
        .export_format(GltfFormat::Glb)
        .build()
        .expect("defaulted glTF builder");
    assert_eq!(gltf.extension(), "glb");

    // Extension-based dispatch resolves to the right variant.
    assert!(
        matches!(
            BlendExporter::from_filepath_extension("model.obj")
                .expect("OBJ extension must dispatch to the exporter"),
            BlendExporter::Obj(_)
        ),
        "obj extension must select the obj exporter"
    );
    assert!(
        matches!(
            BlendImporter::from_filepath_extension("logo.svg")
                .expect("SVG extension must dispatch to the importer"),
            BlendImporter::Svg(_)
        ),
        "svg extension must select the svg importer"
    );

    // Supported formats map to a verified operator.
    assert_eq!(
        ObjExporter::default()
            .operator()
            .expect("OBJ exporter has a supported Blender operator"),
        OperatorId::new("wm", "obj_export")
    );
    assert_eq!(
        SvgImporter::default()
            .operator()
            .expect("SVG importer has a supported Blender operator"),
        OperatorId::new("import_curve", "svg")
    );

    // COLLADA / X3D have no matching Blender operators and are reported as unavailable.
    assert!(
        DaeExporter::default().operator().is_err(),
        "collada export must be unsupported"
    );
    assert!(
        X3dExporter::default().operator().is_err(),
        "x3d export must be unsupported"
    );
}
