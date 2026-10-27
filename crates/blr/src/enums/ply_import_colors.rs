//! Vertex-color encoding used by Blender's FBX and PLY importers and exporters.

pub use super::vertex_color_mode::VertexColorMode;

/// Compatibility name for [`VertexColorMode`], the shared vertex-color interpretation enum.
pub type PlyImportColors = VertexColorMode;
