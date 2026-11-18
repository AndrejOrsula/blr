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

crate::enums::impl_string_conversions!(UsdTextureExportMode);
