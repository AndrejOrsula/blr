use crate::macros::string_enum;
string_enum! {
/// Name collision policy for textures imported from USD.
pub enum UsdTextureCollisionMode {
    /// Reuse a texture with the same name when available.
    UseExisting => "USE_EXISTING",
    /// Replace a texture with the same name.
    Overwrite => "OVERWRITE",
}
}

crate::enums::impl_string_conversions!(UsdTextureCollisionMode);
