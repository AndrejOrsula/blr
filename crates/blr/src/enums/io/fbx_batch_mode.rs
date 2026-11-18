use crate::macros::string_enum;
string_enum! {
/// Batch grouping used when exporting multiple FBX files.
pub enum FbxBatchMode {
    /// Export the active scene to one file.
    Off => "OFF",
    /// Export one file per scene.
    Scene => "SCENE",
    /// Export each data-block collection separately, without child collections.
    Collection => "COLLECTION",
    /// Export every collection in every scene, including child collections.
    SceneCollection => "SCENE_COLLECTION",
    /// Export every collection in the active scene, including child collections.
    ActiveSceneCollection => "ACTIVE_SCENE_COLLECTION",
}
}

crate::enums::impl_string_conversions!(FbxBatchMode);
