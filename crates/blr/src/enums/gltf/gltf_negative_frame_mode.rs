use crate::macros::string_enum;
string_enum! {
/// Treatment of animation keys before frame zero during glTF export.
pub enum GltfNegativeFrameMode {
    /// Shift animation so its first frame is at frame zero.
    Slide => "SLIDE",
    /// Remove animation keys before frame zero.
    Crop => "CROP",
}
}

crate::enums::impl_string_conversions!(GltfNegativeFrameMode);
