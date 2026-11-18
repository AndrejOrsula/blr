use crate::macros::string_enum;
string_enum! {
/// FBX unit scaling policy.
pub enum FbxApplyScaleMode {
    /// Apply custom and unit scaling to each object; keep FBX scale at `1.0`.
    None => "FBX_SCALE_NONE",
    /// Apply custom scaling to objects and unit scaling to the FBX scale.
    Units => "FBX_SCALE_UNITS",
    /// Apply custom scale to the FBX scale and unit scaling to each object.
    Custom => "FBX_SCALE_CUSTOM",
    /// Apply custom and unit scaling to the FBX scale.
    All => "FBX_SCALE_ALL",
}
}

crate::enums::impl_string_conversions!(FbxApplyScaleMode);
