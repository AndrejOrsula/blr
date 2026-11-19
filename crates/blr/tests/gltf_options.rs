//! Import and export option enums preserve Blender's wire tokens and file extensions, reject
//! unknown tokens when parsed, and keep flag-set semantics.

use blr::domain::{OperatorArguments, OperatorValue};
use blr::enums::{
    AlembicNgonMethod, AlembicQuadMethod, DependencyGraphEvaluationMode, ExportPathMode,
    FbxApplyScaleMode, FbxArmatureNodeType, FbxBatchMode, FbxMeshSmoothMode, FbxObjectType,
    GltfAnimationMode, GltfBoneHeuristic, GltfFormat, GltfImageFormat, GltfImportShading,
    GltfLightingMode, GltfMaterialMode, GltfNegativeFrameMode, GltfUiTab, GltfVertexColorMode,
    PlyImportColors, SceneEvaluationMode, UsdMaterialCollisionMode, UsdTextureCollisionMode,
    UsdTextureExportMode, UsdTextureImportMode, VertexColorMode,
};
use blr::export::{
    AbcExporter, BlendExport, ExportRequest, FbxExporter, GltfExporter, ObjExporter, PlyExporter,
    StlExporter, UsdExporter,
};
use blr::import::{BlendImport, FbxImporter, GltfImporter, PlyImporter, UsdImporter};
use std::fmt::Debug;

fn assert_field_variants<T: Copy + Debug>(
    field: &str,
    variants: &[(T, &str)],
    builder_arguments: impl Fn(T) -> OperatorArguments,
    literal_arguments: impl Fn(T) -> OperatorArguments,
) {
    for (value, token) in variants {
        let expected = Some(&OperatorValue::String((*token).to_owned()));
        assert_eq!(
            builder_arguments(*value).get(field),
            expected,
            "builder {field} token {token}"
        );
        assert_eq!(
            literal_arguments(*value).get(field),
            expected,
            "struct literal {field} token {token}"
        );
    }
}

macro_rules! check_field {
    ($config:ident, $field:ident, $enum:ty, $variants:expr) => {
        assert_field_variants(
            stringify!($field),
            $variants,
            |value: $enum| {
                <$config>::builder()
                    .$field(value)
                    .build()
                    .expect("typed builder value")
                    .operator_arguments()
            },
            |value: $enum| {
                $config {
                    $field: value,
                    ..$config::default()
                }
                .operator_arguments()
            },
        )
    };
}

fn assert_option(exporter: &GltfExporter, field: &str, token: &str) {
    let ExportRequest { request, .. } = exporter
        .operator_request("asset.glb")
        .expect("valid glTF options must produce an operator request");
    assert_eq!(
        request.arguments().get(field),
        Some(&OperatorValue::String(token.to_owned())),
        "glTF option {field} token {token}"
    );
}

#[test]
fn typed_format_values_preserve_blender_tokens_and_extensions() {
    assert_eq!(String::from(GltfFormat::Glb), "GLB");
    assert_eq!(String::from(&GltfFormat::Separate), "GLTF_SEPARATE");
    assert_eq!(String::from(GltfImageFormat::Jpeg), "JPEG");
    assert_eq!(String::from(&GltfImageFormat::Webp), "WEBP");
    assert_eq!(String::from(GltfMaterialMode::Placeholder), "PLACEHOLDER");
    assert_eq!(String::from(&GltfMaterialMode::Viewport), "VIEWPORT");
    assert_eq!(
        String::from(GltfAnimationMode::ActiveActions),
        "ACTIVE_ACTIONS"
    );
    assert_eq!(String::from(&GltfAnimationMode::NlaTracks), "NLA_TRACKS");

    for (format, token, extension) in [
        (GltfFormat::Glb, "GLB", "glb"),
        (GltfFormat::Separate, "GLTF_SEPARATE", "gltf"),
    ] {
        let exporter = GltfExporter::builder()
            .export_format(format)
            .build()
            .expect("typed format must build");
        assert_eq!(exporter.extension(), extension);
        assert_option(&exporter, "export_format", token);
    }
}

#[test]
fn typed_image_material_and_animation_values_preserve_blender_tokens() {
    for (format, token) in [
        (GltfImageFormat::Auto, "AUTO"),
        (GltfImageFormat::Jpeg, "JPEG"),
        (GltfImageFormat::Webp, "WEBP"),
        (GltfImageFormat::None, "NONE"),
    ] {
        assert_option(
            &GltfExporter::builder()
                .export_image_format(format)
                .build()
                .expect("typed image format must build"),
            "export_image_format",
            token,
        );
    }

    for (mode, token) in [
        (GltfMaterialMode::Export, "EXPORT"),
        (GltfMaterialMode::Placeholder, "PLACEHOLDER"),
        (GltfMaterialMode::Viewport, "VIEWPORT"),
        (GltfMaterialMode::None, "NONE"),
    ] {
        assert_option(
            &GltfExporter::builder()
                .export_materials(mode)
                .build()
                .expect("typed material mode must build"),
            "export_materials",
            token,
        );
    }

    for (mode, token) in [
        (GltfAnimationMode::Actions, "ACTIONS"),
        (GltfAnimationMode::ActiveActions, "ACTIVE_ACTIONS"),
        (GltfAnimationMode::Broadcast, "BROADCAST"),
        (GltfAnimationMode::NlaTracks, "NLA_TRACKS"),
        (GltfAnimationMode::Scene, "SCENE"),
    ] {
        assert_option(
            &GltfExporter::builder()
                .export_animation_mode(mode)
                .build()
                .expect("typed animation mode must build"),
            "export_animation_mode",
            token,
        );
    }
}

#[test]
fn typed_builders_and_direct_enum_fields_preserve_wire_tokens() {
    let default = GltfExporter::default();
    let ExportRequest { request, .. } = default
        .operator_request("asset.glb")
        .expect("default glTF options must remain valid");
    for (field, token) in [
        ("export_format", "GLB"),
        ("export_image_format", "AUTO"),
        ("export_materials", "EXPORT"),
        ("export_animation_mode", "ACTIONS"),
    ] {
        assert_eq!(
            request.arguments().get(field),
            Some(&OperatorValue::String(token.to_owned()))
        );
    }

    let exporter = GltfExporter::builder()
        .export_format(GltfFormat::Separate)
        .export_image_format(GltfImageFormat::Jpeg)
        .export_materials(GltfMaterialMode::Placeholder)
        .export_animation_mode(GltfAnimationMode::NlaTracks)
        .build()
        .expect("typed builder inputs must build");
    assert_eq!(exporter.extension(), "gltf");
    let ExportRequest { request, .. } = exporter
        .operator_request("asset.glb")
        .expect("typed builder values must remain valid");
    for (field, token) in [
        ("export_format", "GLTF_SEPARATE"),
        ("export_image_format", "JPEG"),
        ("export_materials", "PLACEHOLDER"),
        ("export_animation_mode", "NLA_TRACKS"),
    ] {
        assert_eq!(
            request.arguments().get(field),
            Some(&OperatorValue::String(token.to_owned()))
        );
    }

    let exporter = GltfExporter {
        export_format: GltfFormat::Glb,
        export_image_format: GltfImageFormat::Webp,
        export_materials: GltfMaterialMode::Viewport,
        export_animation_mode: GltfAnimationMode::Scene,
        ..GltfExporter::default()
    };
    let ExportRequest { request, .. } = exporter
        .operator_request("asset.gltf")
        .expect("direct enum fields remain valid");
    for (field, token) in [
        ("export_format", "GLB"),
        ("export_image_format", "WEBP"),
        ("export_materials", "VIEWPORT"),
        ("export_animation_mode", "SCENE"),
    ] {
        assert_eq!(
            request.arguments().get(field),
            Some(&OperatorValue::String(token.to_owned()))
        );
    }
}

#[test]
fn invalid_enum_tokens_fail_at_parsing() {
    assert!(
        "INVALID".parse::<GltfFormat>().is_err(),
        "invalid glTF format token must fail to parse"
    );
    assert!(
        "INVALID".parse::<GltfImageFormat>().is_err(),
        "invalid glTF image format token must fail to parse"
    );
    assert!(
        "INVALID".parse::<GltfMaterialMode>().is_err(),
        "invalid glTF material mode token must fail to parse"
    );
    assert!(
        "INVALID".parse::<GltfAnimationMode>().is_err(),
        "invalid glTF animation mode token must fail to parse"
    );
}

#[test]
fn unknown_tokens_fail_for_every_closed_import_export_enum() {
    macro_rules! reject_unknown {
        ($($enum:ty),+ $(,)?) => { $(
            assert!("UNKNOWN_TOKEN".parse::<$enum>().is_err(), stringify!($enum));
        )+ };
    }

    reject_unknown!(
        GltfFormat,
        GltfImageFormat,
        GltfMaterialMode,
        GltfAnimationMode,
        PlyImportColors,
        VertexColorMode,
        GltfLightingMode,
        GltfImportShading,
        GltfBoneHeuristic,
        UsdMaterialCollisionMode,
        UsdTextureImportMode,
        UsdTextureCollisionMode,
        AlembicQuadMethod,
        AlembicNgonMethod,
        SceneEvaluationMode,
        DependencyGraphEvaluationMode,
        FbxApplyScaleMode,
        FbxObjectType,
        FbxMeshSmoothMode,
        FbxArmatureNodeType,
        ExportPathMode,
        FbxBatchMode,
        GltfUiTab,
        GltfVertexColorMode,
        GltfNegativeFrameMode,
        UsdTextureExportMode,
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one exhaustive variant-to-token table per enum reads clearest in a single test"
)]
fn every_typed_import_export_variant_emits_exact_tokens() {
    const COLOR: &[(VertexColorMode, &str)] = &[
        (VertexColorMode::None, "NONE"),
        (VertexColorMode::Srgb, "SRGB"),
        (VertexColorMode::Linear, "LINEAR"),
    ];
    const LIGHTING: &[(GltfLightingMode, &str)] = &[
        (GltfLightingMode::Spec, "SPEC"),
        (GltfLightingMode::Compat, "COMPAT"),
        (GltfLightingMode::Raw, "RAW"),
    ];
    const SHADING: &[(GltfImportShading, &str)] = &[
        (GltfImportShading::Normals, "NORMALS"),
        (GltfImportShading::Flat, "FLAT"),
        (GltfImportShading::Smooth, "SMOOTH"),
    ];
    const BONE: &[(GltfBoneHeuristic, &str)] = &[
        (GltfBoneHeuristic::Blender, "BLENDER"),
        (GltfBoneHeuristic::Temperance, "TEMPERANCE"),
        (GltfBoneHeuristic::Fortune, "FORTUNE"),
    ];
    const MATERIAL_COLLISION: &[(UsdMaterialCollisionMode, &str)] = &[
        (UsdMaterialCollisionMode::MakeUnique, "MAKE_UNIQUE"),
        (
            UsdMaterialCollisionMode::ReferenceExisting,
            "REFERENCE_EXISTING",
        ),
    ];
    const TEXTURE_IMPORT: &[(UsdTextureImportMode, &str)] = &[
        (UsdTextureImportMode::None, "IMPORT_NONE"),
        (UsdTextureImportMode::Pack, "IMPORT_PACK"),
        (UsdTextureImportMode::Copy, "IMPORT_COPY"),
    ];
    const TEXTURE_COLLISION: &[(UsdTextureCollisionMode, &str)] = &[
        (UsdTextureCollisionMode::UseExisting, "USE_EXISTING"),
        (UsdTextureCollisionMode::Overwrite, "OVERWRITE"),
    ];
    const QUAD: &[(AlembicQuadMethod, &str)] = &[
        (AlembicQuadMethod::Beauty, "BEAUTY"),
        (AlembicQuadMethod::Fixed, "FIXED"),
        (AlembicQuadMethod::FixedAlternate, "FIXED_ALTERNATE"),
        (AlembicQuadMethod::ShortestDiagonal, "SHORTEST_DIAGONAL"),
        (AlembicQuadMethod::LongestDiagonal, "LONGEST_DIAGONAL"),
    ];
    const NGON: &[(AlembicNgonMethod, &str)] = &[
        (AlembicNgonMethod::Beauty, "BEAUTY"),
        (AlembicNgonMethod::Clip, "CLIP"),
    ];
    const SCENE_EVAL: &[(SceneEvaluationMode, &str)] = &[
        (SceneEvaluationMode::Render, "RENDER"),
        (SceneEvaluationMode::Viewport, "VIEWPORT"),
    ];
    const DEP_GRAPH_EVAL: &[(DependencyGraphEvaluationMode, &str)] = &[
        (DependencyGraphEvaluationMode::Render, "DAG_EVAL_RENDER"),
        (DependencyGraphEvaluationMode::Viewport, "DAG_EVAL_VIEWPORT"),
    ];
    const APPLY_SCALE: &[(FbxApplyScaleMode, &str)] = &[
        (FbxApplyScaleMode::None, "FBX_SCALE_NONE"),
        (FbxApplyScaleMode::Units, "FBX_SCALE_UNITS"),
        (FbxApplyScaleMode::Custom, "FBX_SCALE_CUSTOM"),
        (FbxApplyScaleMode::All, "FBX_SCALE_ALL"),
    ];
    const MESH_SMOOTH: &[(FbxMeshSmoothMode, &str)] = &[
        (FbxMeshSmoothMode::Off, "OFF"),
        (FbxMeshSmoothMode::Face, "FACE"),
        (FbxMeshSmoothMode::Edge, "EDGE"),
        (FbxMeshSmoothMode::SmoothGroup, "SMOOTH_GROUP"),
    ];
    const ARMATURE_NODE: &[(FbxArmatureNodeType, &str)] = &[
        (FbxArmatureNodeType::Null, "NULL"),
        (FbxArmatureNodeType::Root, "ROOT"),
        (FbxArmatureNodeType::LimbNode, "LIMBNODE"),
    ];
    const PATH: &[(ExportPathMode, &str)] = &[
        (ExportPathMode::Auto, "AUTO"),
        (ExportPathMode::Absolute, "ABSOLUTE"),
        (ExportPathMode::Relative, "RELATIVE"),
        (ExportPathMode::Match, "MATCH"),
        (ExportPathMode::Strip, "STRIP"),
        (ExportPathMode::Copy, "COPY"),
    ];
    const BATCH: &[(FbxBatchMode, &str)] = &[
        (FbxBatchMode::Off, "OFF"),
        (FbxBatchMode::Scene, "SCENE"),
        (FbxBatchMode::Collection, "COLLECTION"),
        (FbxBatchMode::SceneCollection, "SCENE_COLLECTION"),
        (
            FbxBatchMode::ActiveSceneCollection,
            "ACTIVE_SCENE_COLLECTION",
        ),
    ];
    const UI_TAB: &[(GltfUiTab, &str)] = &[
        (GltfUiTab::General, "GENERAL"),
        (GltfUiTab::Meshes, "MESHES"),
        (GltfUiTab::Objects, "OBJECTS"),
        (GltfUiTab::Animation, "ANIMATION"),
    ];
    const VERTEX_SOURCE: &[(GltfVertexColorMode, &str)] = &[
        (GltfVertexColorMode::Material, "MATERIAL"),
        (GltfVertexColorMode::Active, "ACTIVE"),
        (GltfVertexColorMode::Name, "NAME"),
        (GltfVertexColorMode::None, "NONE"),
    ];
    const NEGATIVE_FRAME: &[(GltfNegativeFrameMode, &str)] = &[
        (GltfNegativeFrameMode::Slide, "SLIDE"),
        (GltfNegativeFrameMode::Crop, "CROP"),
    ];
    const USD_TEXTURE_EXPORT: &[(UsdTextureExportMode, &str)] = &[
        (UsdTextureExportMode::Keep, "KEEP"),
        (UsdTextureExportMode::Preserve, "PRESERVE"),
        (UsdTextureExportMode::New, "NEW"),
    ];

    check_field!(FbxImporter, colors_type, VertexColorMode, COLOR);
    check_field!(
        GltfImporter,
        export_import_convert_lighting_mode,
        GltfLightingMode,
        LIGHTING
    );
    check_field!(GltfImporter, import_shading, GltfImportShading, SHADING);
    check_field!(GltfImporter, bone_heuristic, GltfBoneHeuristic, BONE);
    check_field!(
        UsdImporter,
        mtl_name_collision_mode,
        UsdMaterialCollisionMode,
        MATERIAL_COLLISION
    );
    check_field!(
        UsdImporter,
        import_textures_mode,
        UsdTextureImportMode,
        TEXTURE_IMPORT
    );
    check_field!(
        UsdImporter,
        tex_name_collision_mode,
        UsdTextureCollisionMode,
        TEXTURE_COLLISION
    );
    check_field!(AbcExporter, quad_method, AlembicQuadMethod, QUAD);
    check_field!(AbcExporter, ngon_method, AlembicNgonMethod, NGON);
    check_field!(
        AbcExporter,
        evaluation_mode,
        SceneEvaluationMode,
        SCENE_EVAL
    );
    check_field!(
        FbxExporter,
        apply_scale_options,
        FbxApplyScaleMode,
        APPLY_SCALE
    );
    check_field!(
        FbxExporter,
        mesh_smooth_type,
        FbxMeshSmoothMode,
        MESH_SMOOTH
    );
    check_field!(FbxExporter, colors_type, VertexColorMode, COLOR);
    check_field!(
        FbxExporter,
        armature_nodetype,
        FbxArmatureNodeType,
        ARMATURE_NODE
    );
    check_field!(FbxExporter, path_mode, ExportPathMode, PATH);
    check_field!(FbxExporter, batch_mode, FbxBatchMode, BATCH);
    check_field!(
        GltfExporter,
        export_import_convert_lighting_mode,
        GltfLightingMode,
        LIGHTING
    );
    check_field!(GltfExporter, ui_tab, GltfUiTab, UI_TAB);
    check_field!(
        GltfExporter,
        export_vertex_color,
        GltfVertexColorMode,
        VERTEX_SOURCE
    );
    check_field!(
        GltfExporter,
        export_negative_frame,
        GltfNegativeFrameMode,
        NEGATIVE_FRAME
    );
    check_field!(ObjExporter, path_mode, ExportPathMode, PATH);
    check_field!(
        ObjExporter,
        export_eval_mode,
        DependencyGraphEvaluationMode,
        DEP_GRAPH_EVAL
    );
    check_field!(PlyExporter, export_colors, VertexColorMode, COLOR);
    check_field!(
        StlExporter,
        evaluation_mode,
        DependencyGraphEvaluationMode,
        DEP_GRAPH_EVAL
    );
    check_field!(
        UsdExporter,
        evaluation_mode,
        SceneEvaluationMode,
        SCENE_EVAL
    );
    check_field!(
        UsdExporter,
        export_textures_mode,
        UsdTextureExportMode,
        USD_TEXTURE_EXPORT
    );

    // The existing glTF finite enums and PLY import compatibility alias remain typed too.
    check_field!(
        GltfExporter,
        export_format,
        GltfFormat,
        &[
            (GltfFormat::Glb, "GLB"),
            (GltfFormat::Separate, "GLTF_SEPARATE"),
        ]
    );
    check_field!(
        GltfExporter,
        export_image_format,
        GltfImageFormat,
        &[
            (GltfImageFormat::Auto, "AUTO"),
            (GltfImageFormat::Jpeg, "JPEG"),
            (GltfImageFormat::Webp, "WEBP"),
            (GltfImageFormat::None, "NONE"),
        ]
    );
    check_field!(
        GltfExporter,
        export_materials,
        GltfMaterialMode,
        &[
            (GltfMaterialMode::Export, "EXPORT"),
            (GltfMaterialMode::Placeholder, "PLACEHOLDER"),
            (GltfMaterialMode::Viewport, "VIEWPORT"),
            (GltfMaterialMode::None, "NONE"),
        ]
    );
    check_field!(
        GltfExporter,
        export_animation_mode,
        GltfAnimationMode,
        &[
            (GltfAnimationMode::Actions, "ACTIONS"),
            (GltfAnimationMode::ActiveActions, "ACTIVE_ACTIONS"),
            (GltfAnimationMode::Broadcast, "BROADCAST"),
            (GltfAnimationMode::NlaTracks, "NLA_TRACKS"),
            (GltfAnimationMode::Scene, "SCENE"),
        ]
    );
    check_field!(PlyImporter, import_colors, PlyImportColors, COLOR);
}

#[test]
fn fbx_object_type_flag_set_preserves_membership_and_set_semantics() {
    use std::collections::HashSet;

    let all: HashSet<FbxObjectType> = [
        FbxObjectType::Empty,
        FbxObjectType::Camera,
        FbxObjectType::Light,
        FbxObjectType::Armature,
        FbxObjectType::Mesh,
        FbxObjectType::Other,
    ]
    .into_iter()
    .collect();
    let all_tokens: HashSet<String> = all.iter().map(ToString::to_string).collect();
    let defaults = FbxExporter::default().operator_arguments();
    assert_eq!(
        defaults.get("object_types"),
        Some(&OperatorValue::StringSet(all_tokens.clone()))
    );

    let subset = HashSet::from([FbxObjectType::Mesh, FbxObjectType::Camera]);
    let subset_tokens = HashSet::from(["MESH".to_owned(), "CAMERA".to_owned()]);
    let built = FbxExporter::builder()
        .object_types(subset.clone())
        .build()
        .expect("typed object set")
        .operator_arguments();
    let literal = FbxExporter {
        object_types: subset,
        ..FbxExporter::default()
    }
    .operator_arguments();
    assert_eq!(
        built.get("object_types"),
        Some(&OperatorValue::StringSet(subset_tokens.clone()))
    );
    assert_eq!(
        literal.get("object_types"),
        Some(&OperatorValue::StringSet(subset_tokens))
    );
}
