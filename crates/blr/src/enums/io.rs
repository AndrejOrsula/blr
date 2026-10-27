//! Finite options shared by Blender's file import and export operators.

use crate::domain::OperatorValue;
use std::collections::HashSet;

mod enums {
    mod alembic_quad_method {
        use crate::macros::string_enum;
        string_enum! {
        /// Polygon triangulation policy for Alembic export.
        pub enum AlembicQuadMethod {
            /// Choose a visually pleasing triangulation.
            Beauty => "BEAUTY",
            /// Use the fixed triangulation pattern.
            Fixed => "FIXED",
            /// Use the alternate fixed triangulation pattern.
            FixedAlternate => "FIXED_ALTERNATE",
            /// Split each quad along its shorter diagonal.
            ShortestDiagonal => "SHORTEST_DIAGONAL",
            /// Split each quad along its longer diagonal.
            LongestDiagonal => "LONGEST_DIAGONAL",
        }
        }
    }

    mod alembic_ngon_method {
        use crate::macros::string_enum;
        string_enum! {
        /// Polygon clipping policy for Alembic n-gon export.
        pub enum AlembicNgonMethod {
            /// Choose a visually pleasing clipping result.
            Beauty => "BEAUTY",
            /// Clip n-gons using the standard method.
            Clip => "CLIP",
        }
        }
    }

    mod scene_evaluation_mode {
        use crate::macros::string_enum;
        string_enum! {
        /// Evaluation state used to gather scene objects for export.
        pub enum SceneEvaluationMode {
            /// Evaluate objects as they appear in a render.
            Render => "RENDER",
            /// Evaluate objects as they appear in the viewport.
            Viewport => "VIEWPORT",
        }
        }
    }

    mod dependency_graph_evaluation_mode {
        use crate::macros::string_enum;
        string_enum! {
        /// Object evaluation source used by the OBJ and STL exporters.
        pub enum DependencyGraphEvaluationMode {
            /// Export objects evaluated for rendering.
            Render => "DAG_EVAL_RENDER",
            /// Export objects evaluated for the viewport.
            Viewport => "DAG_EVAL_VIEWPORT",
        }
        }
    }

    mod fbx_apply_scale_mode {
        use crate::macros::string_enum;
        string_enum! {
        /// FBX unit scaling policy.
        pub enum FbxApplyScaleMode {
            /// Apply custom and unit scaling to each object; keep FBX scale at `1.0`.
            None => "FBX_SCALE_NONE",
            /// Apply custom scaling to objects and unit scaling to the FBX scale.
            Units => "FBX_SCALE_UNITS",
            /// Apply custom scale to the FBX scale and unit scaling to each object.
            Custom => "FBX_SCALE_CUSTOM",
            /// Apply custom and unit scaling to the FBX scale.
            All => "FBX_SCALE_ALL",
        }
        }
    }

    mod fbx_object_type {
        use crate::macros::string_enum;
        string_enum! {
        /// Object categories available for FBX export.
        #[derive(Hash)]
        pub enum FbxObjectType {
            /// Export empty objects.
            Empty => "EMPTY",
            /// Export cameras.
            Camera => "CAMERA",
            /// Export lights.
            Light => "LIGHT",
            /// Export armatures.
            Armature => "ARMATURE",
            /// Export meshes.
            Mesh => "MESH",
            /// Export other geometry types, converting them to meshes.
            Other => "OTHER",
        }
        }
    }

    mod fbx_mesh_smooth_mode {
        use crate::macros::string_enum;
        string_enum! {
        /// How the FBX exporter writes mesh smoothing information.
        pub enum FbxMeshSmoothMode {
            /// Export normals only, without edge or face smoothing data.
            Off => "OFF",
            /// Export smoothing per face.
            Face => "FACE",
            /// Export smoothing per edge.
            Edge => "EDGE",
            /// Export smoothing groups.
            SmoothGroup => "SMOOTH_GROUP",
        }
        }
    }

    mod fbx_armature_node_type {
        use crate::macros::string_enum;
        string_enum! {
        /// FBX node type used for the armature root.
        pub enum FbxArmatureNodeType {
            /// Represent the armature as a null node.
            Null => "NULL",
            /// Represent the armature as a root node.
            Root => "ROOT",
            /// Represent the armature as a limb node.
            LimbNode => "LIMBNODE",
        }
        }
    }

    mod export_path_mode {
        use crate::macros::string_enum;
        string_enum! {
        /// How file paths are written into exported files.
        pub enum ExportPathMode {
            /// Write relative paths, including subdirectories, when possible.
            Auto => "AUTO",
            /// Write absolute paths.
            Absolute => "ABSOLUTE",
            /// Write paths relative to the export file.
            Relative => "RELATIVE",
            /// Match the absolute or relative style of the input path.
            Match => "MATCH",
            /// Write only the file name.
            Strip => "STRIP",
            /// Copy the resource to the destination path or subdirectory.
            Copy => "COPY",
        }
        }
    }

    mod fbx_batch_mode {
        use crate::macros::string_enum;
        string_enum! {
        /// Batch grouping used when exporting multiple FBX files.
        pub enum FbxBatchMode {
            /// Export the active scene to one file.
            Off => "OFF",
            /// Export one file per scene.
            Scene => "SCENE",
            /// Export each data-block collection separately, without child collections.
            Collection => "COLLECTION",
            /// Export every collection in every scene, including child collections.
            SceneCollection => "SCENE_COLLECTION",
            /// Export every collection in the active scene, including child collections.
            ActiveSceneCollection => "ACTIVE_SCENE_COLLECTION",
        }
        }
    }

    mod usd_material_collision_mode {
        use crate::macros::string_enum;
        string_enum! {
        /// Name collision policy for materials imported from USD.
        pub enum UsdMaterialCollisionMode {
            /// Make imported material names unique.
            MakeUnique => "MAKE_UNIQUE",
            /// Reuse an existing material with the same name.
            ReferenceExisting => "REFERENCE_EXISTING",
        }
        }
    }

    mod usd_texture_import_mode {
        use crate::macros::string_enum;
        string_enum! {
        /// How textures are brought into the project when importing USD.
        pub enum UsdTextureImportMode {
            /// Do not import texture files.
            None => "IMPORT_NONE",
            /// Import textures as packed project data.
            Pack => "IMPORT_PACK",
            /// Copy texture files into the textures directory.
            Copy => "IMPORT_COPY",
        }
        }
    }

    mod usd_texture_collision_mode {
        use crate::macros::string_enum;
        string_enum! {
        /// Name collision policy for textures imported from USD.
        pub enum UsdTextureCollisionMode {
            /// Reuse a texture with the same name when available.
            UseExisting => "USE_EXISTING",
            /// Replace a texture with the same name.
            Overwrite => "OVERWRITE",
        }
        }
    }

    mod usd_texture_export_mode {
        use crate::macros::string_enum;
        string_enum! {
        /// How USD export handles textures referenced by materials.
        pub enum UsdTextureExportMode {
            /// Use the original locations of textures.
            Keep => "KEEP",
            /// Preserve paths of textures from imported USD; export others to a sibling textures folder.
            Preserve => "PRESERVE",
            /// Export textures to a sibling textures folder.
            New => "NEW",
        }
        }
    }

    pub use alembic_ngon_method::AlembicNgonMethod;
    pub use alembic_quad_method::AlembicQuadMethod;
    pub use dependency_graph_evaluation_mode::DependencyGraphEvaluationMode;
    pub use export_path_mode::ExportPathMode;
    pub use fbx_apply_scale_mode::FbxApplyScaleMode;
    pub use fbx_armature_node_type::FbxArmatureNodeType;
    pub use fbx_batch_mode::FbxBatchMode;
    pub use fbx_mesh_smooth_mode::FbxMeshSmoothMode;
    pub use fbx_object_type::FbxObjectType;
    pub use scene_evaluation_mode::SceneEvaluationMode;
    pub use usd_material_collision_mode::UsdMaterialCollisionMode;
    pub use usd_texture_collision_mode::UsdTextureCollisionMode;
    pub use usd_texture_export_mode::UsdTextureExportMode;
    pub use usd_texture_import_mode::UsdTextureImportMode;
}

pub use enums::{
    AlembicNgonMethod, AlembicQuadMethod, DependencyGraphEvaluationMode, ExportPathMode,
    FbxApplyScaleMode, FbxArmatureNodeType, FbxBatchMode, FbxMeshSmoothMode, FbxObjectType,
    SceneEvaluationMode, UsdMaterialCollisionMode, UsdTextureCollisionMode, UsdTextureExportMode,
    UsdTextureImportMode,
};

macro_rules! impl_string_conversions {
    ($($enum:ty),+ $(,)?) => {
        $(
            impl From<$enum> for String {
                fn from(value: $enum) -> Self {
                    value.to_string()
                }
            }

            impl From<&$enum> for String {
                fn from(value: &$enum) -> Self {
                    value.to_string()
                }
            }

            impl From<$enum> for crate::domain::OperatorValue {
                fn from(value: $enum) -> Self {
                    Self::String(value.to_string())
                }
            }
        )+
    };
}

impl_string_conversions!(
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
    UsdMaterialCollisionMode,
    UsdTextureImportMode,
    UsdTextureCollisionMode,
    UsdTextureExportMode,
);

impl From<HashSet<FbxObjectType>> for OperatorValue {
    fn from(values: HashSet<FbxObjectType>) -> Self {
        Self::StringSet(values.into_iter().map(String::from).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
