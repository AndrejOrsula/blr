use crate::macros::string_enum;
string_enum! {
/// Lighting units used when importing or exporting glTF materials.
pub enum GltfLightingMode {
    /// Use physically based glTF lighting units such as candela, lux, and nit.
    Spec => "SPEC",
    /// Use unitless lighting for workflows without exposure controls.
    Compat => "COMPAT",
    /// Use Blender lighting strengths without unit conversion (deprecated by Blender).
    Raw => "RAW",
}
}

crate::enums::impl_string_conversions!(GltfLightingMode);
