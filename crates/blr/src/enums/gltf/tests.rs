use super::*;
use crate::domain::OperatorValue;

#[test]
fn gltf_enum_operator_values_preserve_display_tokens() {
    let values = [
        (OperatorValue::from(GltfFormat::Glb), "GLB"),
        (OperatorValue::from(GltfFormat::Separate), "GLTF_SEPARATE"),
        (OperatorValue::from(GltfImageFormat::Auto), "AUTO"),
        (OperatorValue::from(GltfImageFormat::Jpeg), "JPEG"),
        (OperatorValue::from(GltfImageFormat::Webp), "WEBP"),
        (OperatorValue::from(GltfImageFormat::None), "NONE"),
        (OperatorValue::from(GltfMaterialMode::Export), "EXPORT"),
        (
            OperatorValue::from(GltfMaterialMode::Placeholder),
            "PLACEHOLDER",
        ),
        (OperatorValue::from(GltfMaterialMode::Viewport), "VIEWPORT"),
        (OperatorValue::from(GltfMaterialMode::None), "NONE"),
        (OperatorValue::from(GltfAnimationMode::Actions), "ACTIONS"),
        (
            OperatorValue::from(GltfAnimationMode::ActiveActions),
            "ACTIVE_ACTIONS",
        ),
        (
            OperatorValue::from(GltfAnimationMode::Broadcast),
            "BROADCAST",
        ),
        (
            OperatorValue::from(GltfAnimationMode::NlaTracks),
            "NLA_TRACKS",
        ),
        (OperatorValue::from(GltfAnimationMode::Scene), "SCENE"),
    ];

    for (value, token) in values {
        assert_eq!(value, OperatorValue::String(token.to_owned()));
    }
}

#[test]
fn added_gltf_enum_operator_values_preserve_display_tokens() {
    let values = [
        (OperatorValue::from(GltfLightingMode::Spec), "SPEC"),
        (OperatorValue::from(GltfLightingMode::Compat), "COMPAT"),
        (OperatorValue::from(GltfLightingMode::Raw), "RAW"),
        (OperatorValue::from(GltfImportShading::Normals), "NORMALS"),
        (OperatorValue::from(GltfImportShading::Flat), "FLAT"),
        (OperatorValue::from(GltfImportShading::Smooth), "SMOOTH"),
        (OperatorValue::from(GltfBoneHeuristic::Blender), "BLENDER"),
        (
            OperatorValue::from(GltfBoneHeuristic::Temperance),
            "TEMPERANCE",
        ),
        (OperatorValue::from(GltfBoneHeuristic::Fortune), "FORTUNE"),
        (OperatorValue::from(GltfUiTab::General), "GENERAL"),
        (OperatorValue::from(GltfUiTab::Meshes), "MESHES"),
        (OperatorValue::from(GltfUiTab::Objects), "OBJECTS"),
        (OperatorValue::from(GltfUiTab::Animation), "ANIMATION"),
        (
            OperatorValue::from(GltfVertexColorMode::Material),
            "MATERIAL",
        ),
        (OperatorValue::from(GltfVertexColorMode::Active), "ACTIVE"),
        (OperatorValue::from(GltfVertexColorMode::Name), "NAME"),
        (OperatorValue::from(GltfVertexColorMode::None), "NONE"),
        (OperatorValue::from(GltfNegativeFrameMode::Slide), "SLIDE"),
        (OperatorValue::from(GltfNegativeFrameMode::Crop), "CROP"),
    ];

    for (value, token) in values {
        assert_eq!(value, OperatorValue::String(token.to_owned()));
        assert_eq!(token.parse::<String>(), Ok(token.to_owned()));
    }
}
