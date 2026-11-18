use crate::macros::string_enum;
string_enum! {
/// Polygon clipping policy for Alembic n-gon export.
pub enum AlembicNgonMethod {
    /// Choose a visually pleasing clipping result.
    Beauty => "BEAUTY",
    /// Clip n-gons using the standard method.
    Clip => "CLIP",
}
}

crate::enums::impl_string_conversions!(AlembicNgonMethod);
