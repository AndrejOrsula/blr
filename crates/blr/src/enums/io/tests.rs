use super::*;
use crate::domain::OperatorValue;
use std::collections::HashSet;

#[test]
fn scalar_io_enum_conversions_preserve_canonical_tokens() {
    macro_rules! check {
        ($($value:expr => $token:literal),+ $(,)?) => {
            $(
                let value = $value;
                assert_eq!(
                    String::from(value),
                    $token,
                    "owned String conversion for {}",
                    stringify!($value)
                );
                assert_eq!(
                    String::from(&value),
                    $token,
                    "borrowed String conversion for {}",
                    stringify!($value)
                );
                assert_eq!(
                    OperatorValue::from(value),
                    OperatorValue::String($token.to_owned()),
                    "OperatorValue conversion for {}",
                    stringify!($value)
                );
            )+
        };
    }

    check!(
        AlembicQuadMethod::Beauty => "BEAUTY",
        AlembicQuadMethod::Fixed => "FIXED",
        AlembicQuadMethod::FixedAlternate => "FIXED_ALTERNATE",
        AlembicQuadMethod::ShortestDiagonal => "SHORTEST_DIAGONAL",
        AlembicQuadMethod::LongestDiagonal => "LONGEST_DIAGONAL",
        AlembicNgonMethod::Beauty => "BEAUTY",
        AlembicNgonMethod::Clip => "CLIP",
        SceneEvaluationMode::Render => "RENDER",
        SceneEvaluationMode::Viewport => "VIEWPORT",
        DependencyGraphEvaluationMode::Render => "DAG_EVAL_RENDER",
        DependencyGraphEvaluationMode::Viewport => "DAG_EVAL_VIEWPORT",
        FbxApplyScaleMode::None => "FBX_SCALE_NONE",
        FbxApplyScaleMode::Units => "FBX_SCALE_UNITS",
        FbxApplyScaleMode::Custom => "FBX_SCALE_CUSTOM",
        FbxApplyScaleMode::All => "FBX_SCALE_ALL",
        FbxObjectType::Empty => "EMPTY",
        FbxObjectType::Camera => "CAMERA",
        FbxObjectType::Light => "LIGHT",
        FbxObjectType::Armature => "ARMATURE",
        FbxObjectType::Mesh => "MESH",
        FbxObjectType::Other => "OTHER",
        FbxMeshSmoothMode::Off => "OFF",
        FbxMeshSmoothMode::Face => "FACE",
        FbxMeshSmoothMode::Edge => "EDGE",
        FbxMeshSmoothMode::SmoothGroup => "SMOOTH_GROUP",
        FbxArmatureNodeType::Null => "NULL",
        FbxArmatureNodeType::Root => "ROOT",
        FbxArmatureNodeType::LimbNode => "LIMBNODE",
        ExportPathMode::Auto => "AUTO",
        ExportPathMode::Absolute => "ABSOLUTE",
        ExportPathMode::Relative => "RELATIVE",
        ExportPathMode::Match => "MATCH",
        ExportPathMode::Strip => "STRIP",
        ExportPathMode::Copy => "COPY",
        FbxBatchMode::Off => "OFF",
        FbxBatchMode::Scene => "SCENE",
        FbxBatchMode::Collection => "COLLECTION",
        FbxBatchMode::SceneCollection => "SCENE_COLLECTION",
        FbxBatchMode::ActiveSceneCollection => "ACTIVE_SCENE_COLLECTION",
        UsdMaterialCollisionMode::MakeUnique => "MAKE_UNIQUE",
        UsdMaterialCollisionMode::ReferenceExisting => "REFERENCE_EXISTING",
        UsdTextureImportMode::None => "IMPORT_NONE",
        UsdTextureImportMode::Pack => "IMPORT_PACK",
        UsdTextureImportMode::Copy => "IMPORT_COPY",
        UsdTextureCollisionMode::UseExisting => "USE_EXISTING",
        UsdTextureCollisionMode::Overwrite => "OVERWRITE",
        UsdTextureExportMode::Keep => "KEEP",
        UsdTextureExportMode::Preserve => "PRESERVE",
        UsdTextureExportMode::New => "NEW",
    );
}

#[test]
fn fbx_object_type_set_serializes_as_wire_token_set() {
    let values = HashSet::from([
        FbxObjectType::Empty,
        FbxObjectType::Camera,
        FbxObjectType::Light,
        FbxObjectType::Armature,
        FbxObjectType::Mesh,
        FbxObjectType::Other,
    ]);
    assert_eq!(
        OperatorValue::from(values),
        OperatorValue::StringSet(
            ["EMPTY", "CAMERA", "LIGHT", "ARMATURE", "MESH", "OTHER"]
                .into_iter()
                .map(str::to_owned)
                .collect()
        )
    );
}
