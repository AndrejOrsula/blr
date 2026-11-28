//! Typed glTF exporter options accepted by Blender's glTF 2.0 add-on.
//!
//! Parsing an unrecognized token with [`TryFrom<&str>`](core::convert::TryFrom) or
//! [`FromStr`](core::str::FromStr) returns [`crate::BlError::ValueError`]. Python extraction
//! returns `PyTypeError` for non-string values and `PyValueError` for unknown tokens.

mod gltf_animation_mode;
mod gltf_bone_heuristic;
mod gltf_format;
mod gltf_image_format;
mod gltf_import_shading;
mod gltf_lighting_mode;
mod gltf_material_mode;
mod gltf_negative_frame_mode;
mod gltf_ui_tab;
mod gltf_vertex_color_mode;
#[cfg(test)]
mod tests;

pub use gltf_animation_mode::GltfAnimationMode;
pub use gltf_bone_heuristic::GltfBoneHeuristic;
pub use gltf_format::GltfFormat;
pub use gltf_image_format::GltfImageFormat;
pub use gltf_import_shading::GltfImportShading;
pub use gltf_lighting_mode::GltfLightingMode;
pub use gltf_material_mode::GltfMaterialMode;
pub use gltf_negative_frame_mode::GltfNegativeFrameMode;
pub use gltf_ui_tab::GltfUiTab;
pub use gltf_vertex_color_mode::GltfVertexColorMode;
