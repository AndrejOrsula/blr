//! Vertex-color interpretation for the Blender PLY importer.
use crate::macros::string_enum;

string_enum! {
    /// Color-space handling for vertex colors read from a PLY file.
    pub enum PlyImportColors {
        /// Do not import vertex color attributes.
        None => "NONE",
        /// Interpret vertex colors as sRGB values.
        Srgb => "SRGB",
        /// Interpret vertex colors as linear values.
        Linear => "LINEAR",
    }
}

impl From<PlyImportColors> for crate::domain::OperatorValue {
    fn from(value: PlyImportColors) -> Self {
        Self::String(value.to_string())
    }
}

impl From<PlyImportColors> for String {
    fn from(value: PlyImportColors) -> Self {
        value.to_string()
    }
}

impl From<&PlyImportColors> for String {
    fn from(value: &PlyImportColors) -> Self {
        value.to_string()
    }
}
