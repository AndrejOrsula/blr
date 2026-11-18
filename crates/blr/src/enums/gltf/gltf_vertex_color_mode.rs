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

crate::enums::impl_string_conversions!(GltfVertexColorMode);
