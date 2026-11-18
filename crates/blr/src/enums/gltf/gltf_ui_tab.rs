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

crate::enums::impl_string_conversions!(GltfUiTab);
