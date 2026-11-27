//! Importer builders use typed options, keep Rust-side defaults and emit Blender's exact
//! wire tokens; path and axis preflight run before any operator call.

use blr::BlError;
use blr::domain::OperatorValue;
use blr::enums::{
    AxisEnum, DirectionXYZ, GltfBoneHeuristic, GltfImportShading, GltfLightingMode,
    PlyImportColors, UsdMaterialCollisionMode, UsdTextureCollisionMode, UsdTextureImportMode,
    VertexColorMode,
};
use blr::import::{BlendImport, FbxImporter, GltfImporter, PlyImporter, UsdImporter};
use std::fmt::{Debug, Display};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::{any, fs};
use tempfile::TempDir;

fn asset_path() -> (TempDir, PathBuf) {
    let directory = tempfile::tempdir().expect("temporary directory must be created");
    let path = directory.path().join("scene");
    fs::write(&path, b"asset").expect("temporary asset must be written");
    (directory, path)
}

fn assert_request(importer: &impl BlendImport, path: &Path, module: &str, name: &str) {
    let request = importer
        .operator_request(path)
        .expect("valid importer options must produce a request");
    assert_eq!(
        request.operator().module(),
        module,
        "import request must use the expected operator module"
    );
    assert_eq!(
        request.operator().name(),
        name,
        "import request must use the expected operator name"
    );
    assert_eq!(
        request.arguments().get("filepath"),
        Some(&OperatorValue::Path(path.to_path_buf())),
        "import request must forward the asset path unchanged"
    );
}

fn assert_wire_token(importer: &impl BlendImport, field: &str, token: &str) {
    assert_eq!(
        importer.operator_arguments().get(field),
        Some(&OperatorValue::String(token.to_owned())),
        "wrong wire token for {field}"
    );
}

fn assert_tokens_parse<E>(options: &[(E, &str)])
where
    E: Copy + Display + FromStr + PartialEq + Debug,
    E::Err: Debug,
{
    for (option, token) in options {
        assert_eq!(
            option.to_string(),
            *token,
            "option display must match the blender wire token"
        );
        assert_eq!(
            token.parse::<E>().expect("known Blender token"),
            *option,
            "blender wire token must parse to its corresponding option"
        );
    }
    assert!(
        "INVALID".parse::<E>().is_err(),
        "{} parser accepted an invalid Blender token",
        any::type_name::<E>()
    );
}

#[test]
fn fbx_import_uses_typed_vertex_color_mode_and_exact_wire_tokens() {
    let options = [
        (VertexColorMode::None, "NONE"),
        (VertexColorMode::Srgb, "SRGB"),
        (VertexColorMode::Linear, "LINEAR"),
    ];
    assert_tokens_parse(&options);

    let (_directory, path) = asset_path();
    for (mode, token) in options {
        let importer = FbxImporter::builder()
            .colors_type(mode)
            .build()
            .expect("typed FBX color option builds");
        assert_request(&importer, &path, "import_scene", "fbx");
        assert_wire_token(&importer, "colors_type", token);
    }
    assert_eq!(FbxImporter::default().colors_type, VertexColorMode::Srgb);
    assert_wire_token(&FbxImporter::default(), "colors_type", "SRGB");
}

#[test]
fn gltf_import_uses_typed_options_and_preserves_rust_defaults() {
    let lighting = [
        (GltfLightingMode::Spec, "SPEC"),
        (GltfLightingMode::Compat, "COMPAT"),
        (GltfLightingMode::Raw, "RAW"),
    ];
    let shading = [
        (GltfImportShading::Normals, "NORMALS"),
        (GltfImportShading::Flat, "FLAT"),
        (GltfImportShading::Smooth, "SMOOTH"),
    ];
    let bones = [
        (GltfBoneHeuristic::Blender, "BLENDER"),
        (GltfBoneHeuristic::Temperance, "TEMPERANCE"),
        (GltfBoneHeuristic::Fortune, "FORTUNE"),
    ];
    assert_tokens_parse(&lighting);
    assert_tokens_parse(&shading);
    assert_tokens_parse(&bones);

    let (_directory, path) = asset_path();
    for (mode, token) in lighting {
        let importer = GltfImporter::builder()
            .export_import_convert_lighting_mode(mode)
            .build()
            .expect("typed glTF lighting option builds");
        assert_request(&importer, &path, "import_scene", "gltf");
        assert_wire_token(&importer, "export_import_convert_lighting_mode", token);
    }
    for mode in shading {
        let importer = GltfImporter::builder()
            .import_shading(mode.0)
            .build()
            .expect("typed glTF shading option builds");
        assert_wire_token(&importer, "import_shading", mode.1);
    }
    for mode in bones {
        let importer = GltfImporter::builder()
            .bone_heuristic(mode.0)
            .build()
            .expect("typed glTF bone option builds");
        assert_wire_token(&importer, "bone_heuristic", mode.1);
    }

    let defaults = GltfImporter::default();
    assert_eq!(
        defaults.export_import_convert_lighting_mode,
        GltfLightingMode::Spec
    );
    assert_eq!(defaults.import_shading, GltfImportShading::Normals);
    assert_eq!(defaults.bone_heuristic, GltfBoneHeuristic::Temperance);
    assert_wire_token(&defaults, "export_import_convert_lighting_mode", "SPEC");
    assert_wire_token(&defaults, "import_shading", "NORMALS");
    assert_wire_token(&defaults, "bone_heuristic", "TEMPERANCE");
}

#[test]
fn usd_import_uses_typed_options_and_exact_wire_tokens() {
    let materials = [
        (UsdMaterialCollisionMode::MakeUnique, "MAKE_UNIQUE"),
        (
            UsdMaterialCollisionMode::ReferenceExisting,
            "REFERENCE_EXISTING",
        ),
    ];
    let textures = [
        (UsdTextureImportMode::None, "IMPORT_NONE"),
        (UsdTextureImportMode::Pack, "IMPORT_PACK"),
        (UsdTextureImportMode::Copy, "IMPORT_COPY"),
    ];
    let collisions = [
        (UsdTextureCollisionMode::UseExisting, "USE_EXISTING"),
        (UsdTextureCollisionMode::Overwrite, "OVERWRITE"),
    ];
    assert_tokens_parse(&materials);
    assert_tokens_parse(&textures);
    assert_tokens_parse(&collisions);

    let (_directory, path) = asset_path();
    for (mode, token) in materials {
        let importer = UsdImporter::builder()
            .mtl_name_collision_mode(mode)
            .build()
            .expect("typed USD material option builds");
        assert_request(&importer, &path, "wm", "usd_import");
        assert_wire_token(&importer, "mtl_name_collision_mode", token);
    }
    for (mode, token) in textures {
        let importer = UsdImporter::builder()
            .import_textures_mode(mode)
            .build()
            .expect("typed USD texture option builds");
        assert_wire_token(&importer, "import_textures_mode", token);
    }
    for (mode, token) in collisions {
        let importer = UsdImporter::builder()
            .tex_name_collision_mode(mode)
            .build()
            .expect("typed USD collision option builds");
        assert_wire_token(&importer, "tex_name_collision_mode", token);
    }

    let defaults = UsdImporter::default();
    assert_eq!(
        defaults.mtl_name_collision_mode,
        UsdMaterialCollisionMode::MakeUnique
    );
    assert_eq!(defaults.import_textures_mode, UsdTextureImportMode::Pack);
    assert_eq!(
        defaults.tex_name_collision_mode,
        UsdTextureCollisionMode::UseExisting
    );
    assert_wire_token(&defaults, "mtl_name_collision_mode", "MAKE_UNIQUE");
    assert_wire_token(&defaults, "import_textures_mode", "IMPORT_PACK");
    assert_wire_token(&defaults, "tex_name_collision_mode", "USE_EXISTING");
}

#[test]
fn ply_importer_keeps_numeric_axis_and_path_preflight() {
    let (_directory, path) = asset_path();
    for invalid_scale in [0.0, f32::NAN, f32::INFINITY, 1e7] {
        assert!(
            PlyImporter::builder()
                .global_scale(invalid_scale)
                .build()
                .is_err(),
            "invalid scale {invalid_scale} must fail in builder"
        );
    }

    let invalid_axes = PlyImporter::builder()
        .forward_axis(AxisEnum::from(DirectionXYZ::NegZ))
        .up_axis(AxisEnum::from(DirectionXYZ::PosZ))
        .build();
    assert!(
        invalid_axes.is_err(),
        "shared base axis must fail in builder"
    );
    let invalid_direct = PlyImporter {
        forward_axis: AxisEnum::from(DirectionXYZ::NegZ),
        up_axis: AxisEnum::from(DirectionXYZ::PosZ),
        ..PlyImporter::default()
    };
    let error = invalid_direct
        .operator_request(&path)
        .expect_err("direct struct literal must still validate axis pair");
    assert!(
        matches!(error, BlError::ValueError(message) if message.contains("axis pair")),
        "direct struct literal axis pair must be rejected"
    );

    for (mode, token) in [
        (PlyImportColors::None, "NONE"),
        (PlyImportColors::Srgb, "SRGB"),
        (PlyImportColors::Linear, "LINEAR"),
    ] {
        let importer = PlyImporter::builder()
            .import_colors(mode)
            .build()
            .expect("typed PLY color option builds");
        assert_request(&importer, &path, "wm", "ply_import");
        assert_wire_token(&importer, "import_colors", token);
    }
    assert_eq!(PlyImporter::default().import_colors, PlyImportColors::Srgb);
    assert_wire_token(&PlyImporter::default(), "import_colors", "SRGB");

    let wrong_extension = path.with_extension("obj");
    fs::write(&wrong_extension, b"asset").expect("wrong-extension asset");
    let error = PlyImporter::default()
        .operator_request(&wrong_extension)
        .expect_err("wrong importer extension must be rejected before mutation");
    assert!(
        matches!(error, BlError::ValueError(message) if message.contains("extension")),
        "wrong importer extension must be rejected"
    );
}
