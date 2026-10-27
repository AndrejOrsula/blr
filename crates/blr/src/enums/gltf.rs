//! Typed glTF exporter options accepted by Blender's glTF 2.0 add-on.
//!
//! Parsing an unrecognized token with [`TryFrom<&str>`](core::convert::TryFrom) or
//! [`FromStr`](core::str::FromStr) returns [`crate::BlError::ValueError`]. Python extraction
//! returns `PyTypeError` for non-string values and `PyValueError` for unknown tokens.
mod format {
    use crate::macros::string_enum;

    string_enum! {
        /// Output container selected by the glTF exporter.
        pub enum GltfFormat {
            /// Export one binary glTF file (`.glb`).
            Glb => "GLB",
            /// Export JSON glTF with separate resources (`.gltf`).
            Separate => "GLTF_SEPARATE",
        }
    }
}
pub use format::GltfFormat;

mod image_format {
    use crate::macros::string_enum;

    string_enum! {
        /// Texture image encoding selected by the glTF exporter.
        pub enum GltfImageFormat {
            /// Choose an image format automatically.
            Auto => "AUTO",
            /// Encode images as JPEG.
            Jpeg => "JPEG",
            /// Encode images as WebP.
            Webp => "WEBP",
            /// Do not export texture images.
            None => "NONE",
        }
    }
}
pub use image_format::GltfImageFormat;

mod material_mode {
    use crate::macros::string_enum;

    string_enum! {
        /// How the glTF exporter handles materials.
        pub enum GltfMaterialMode {
            /// Export materials and their supported properties.
            Export => "EXPORT",
            /// Export placeholder materials.
            Placeholder => "PLACEHOLDER",
            /// Export viewport material settings.
            Viewport => "VIEWPORT",
            /// Do not export materials.
            None => "NONE",
        }
    }
}
pub use material_mode::GltfMaterialMode;

mod animation_mode {
    use crate::macros::string_enum;

    string_enum! {
        /// Source selection used for glTF animation export.
        pub enum GltfAnimationMode {
            /// Export actions.
            Actions => "ACTIONS",
            /// Export only active actions.
            ActiveActions => "ACTIVE_ACTIONS",
            /// Broadcast actions across matching objects.
            Broadcast => "BROADCAST",
            /// Export NLA tracks.
            NlaTracks => "NLA_TRACKS",
            /// Export scene animation.
            Scene => "SCENE",
        }
    }
}
pub use animation_mode::GltfAnimationMode;

mod import_options {
    mod lighting_mode {
        use crate::macros::string_enum;
        string_enum! {
        /// Lighting units used when importing or exporting glTF materials.
        pub enum GltfLightingMode {
            /// Use physically based glTF lighting units such as candela, lux, and nit.
            Spec => "SPEC",
            /// Use unitless lighting for workflows without exposure controls.
            Compat => "COMPAT",
            /// Use Blender lighting strengths without unit conversion (deprecated by Blender).
            Raw => "RAW",
        }
        }
    }

    mod import_shading {
        use crate::macros::string_enum;
        string_enum! {
        /// Shading assigned to meshes imported from glTF.
        pub enum GltfImportShading {
            /// Use imported normals to determine shading.
            Normals => "NORMALS",
            /// Shade imported faces flat.
            Flat => "FLAT",
            /// Shade imported faces smoothly.
            Smooth => "SMOOTH",
        }
        }
    }

    mod bone_heuristic {
        use crate::macros::string_enum;
        string_enum! {
        /// Heuristic used to identify bones when importing glTF.
        pub enum GltfBoneHeuristic {
            /// Place bone tips on local +Y for Blender import/export round trips.
            Blender => "BLENDER",
            /// Place a single-child bone tip on the local axis closest to its child.
            Temperance => "TEMPERANCE",
            /// Place a single-child bone tip at the child's root; scaling may be less accurate.
            Fortune => "FORTUNE",
        }
        }
    }

    mod ui_tab {
        use crate::macros::string_enum;
        string_enum! {
        /// glTF exporter panel selected when Blender opens the export options.
        pub enum GltfUiTab {
            /// Show general export options.
            General => "GENERAL",
            /// Show mesh export options.
            Meshes => "MESHES",
            /// Show object export options.
            Objects => "OBJECTS",
            /// Show animation export options.
            Animation => "ANIMATION",
        }
        }
    }

    mod vertex_color_mode {
        use crate::macros::string_enum;
        string_enum! {
        /// Source used to export glTF vertex-color data.
        pub enum GltfVertexColorMode {
            /// Export colors from material data.
            Material => "MATERIAL",
            /// Export the active color attribute.
            Active => "ACTIVE",
            /// Export the color attribute with the configured name.
            Name => "NAME",
            /// Do not export vertex colors.
            None => "NONE",
        }
        }
    }

    mod negative_frame_mode {
        use crate::macros::string_enum;
        string_enum! {
        /// Treatment of animation keys before frame zero during glTF export.
        pub enum GltfNegativeFrameMode {
            /// Shift animation so its first frame is at frame zero.
            Slide => "SLIDE",
            /// Remove animation keys before frame zero.
            Crop => "CROP",
        }
        }
    }

    pub use bone_heuristic::GltfBoneHeuristic;
    pub use import_shading::GltfImportShading;
    pub use lighting_mode::GltfLightingMode;
    pub use negative_frame_mode::GltfNegativeFrameMode;
    pub use ui_tab::GltfUiTab;
    pub use vertex_color_mode::GltfVertexColorMode;
}

pub use import_options::{
    GltfBoneHeuristic, GltfImportShading, GltfLightingMode, GltfNegativeFrameMode, GltfUiTab,
    GltfVertexColorMode,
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
    GltfFormat,
    GltfImageFormat,
    GltfMaterialMode,
    GltfAnimationMode,
    GltfLightingMode,
    GltfImportShading,
    GltfBoneHeuristic,
    GltfUiTab,
    GltfVertexColorMode,
    GltfNegativeFrameMode
);

#[cfg(test)]
mod tests {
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
}
