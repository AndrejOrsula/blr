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

crate::enums::impl_string_conversions!(GltfImportShading);
