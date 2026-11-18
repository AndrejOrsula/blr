//! Hand-authored types for finite Blender operator options and common Rust-facing enums.
//!
//! Raw RNA enum bindings and RNA-derived string-ID values live in `blr_sys`. This module contains
//! the checked hand layer's operator option enums, whose tokens are serialized into operator
//! arguments, plus shared convenience enums such as [`Alignment`].

/// Implements `From<Enum>` and `From<&Enum>` for `String` and `From<Enum>` for
/// [`OperatorValue`](crate::domain::OperatorValue) from each enum's `Display` token.
macro_rules! impl_string_conversions {
    ($enum:ty) => {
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
    };
}
pub(crate) use impl_string_conversions;

pub mod alignment;
pub mod direction_xyz;
pub mod gltf;
pub mod io;
pub mod origin_center;
pub mod origin_type;
pub mod ply_import_colors;
mod vertex_color_mode;

pub use alignment::Alignment;
pub use direction_xyz::{AxisEnum, DirectionXYZ};
pub use gltf::{
    GltfAnimationMode, GltfBoneHeuristic, GltfFormat, GltfImageFormat, GltfImportShading,
    GltfLightingMode, GltfMaterialMode, GltfNegativeFrameMode, GltfUiTab, GltfVertexColorMode,
};
pub use io::{
    AlembicNgonMethod, AlembicQuadMethod, DependencyGraphEvaluationMode, ExportPathMode,
    FbxApplyScaleMode, FbxArmatureNodeType, FbxBatchMode, FbxMeshSmoothMode, FbxObjectType,
    SceneEvaluationMode, UsdMaterialCollisionMode, UsdTextureCollisionMode, UsdTextureExportMode,
    UsdTextureImportMode,
};
pub use origin_center::OriginCenter;
pub use origin_type::OriginType;
pub use ply_import_colors::{PlyImportColors, VertexColorMode};
