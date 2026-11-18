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

crate::enums::impl_string_conversions!(UsdTextureImportMode);
