use crate::macros::string_enum;
string_enum! {
/// Name collision policy for materials imported from USD.
pub enum UsdMaterialCollisionMode {
    /// Make imported material names unique.
    MakeUnique => "MAKE_UNIQUE",
    /// Reuse an existing material with the same name.
    ReferenceExisting => "REFERENCE_EXISTING",
}
}

crate::enums::impl_string_conversions!(UsdMaterialCollisionMode);
