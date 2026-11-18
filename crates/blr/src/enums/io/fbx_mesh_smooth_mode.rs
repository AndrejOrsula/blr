use crate::macros::string_enum;
string_enum! {
/// How the FBX exporter writes mesh smoothing information.
pub enum FbxMeshSmoothMode {
    /// Export normals only, without edge or face smoothing data.
    Off => "OFF",
    /// Export smoothing per face.
    Face => "FACE",
    /// Export smoothing per edge.
    Edge => "EDGE",
    /// Export smoothing groups.
    SmoothGroup => "SMOOTH_GROUP",
}
}

crate::enums::impl_string_conversions!(FbxMeshSmoothMode);
