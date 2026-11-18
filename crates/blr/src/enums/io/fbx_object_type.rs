use crate::domain::OperatorValue;
use crate::macros::string_enum;
use std::collections::HashSet;
string_enum! {
/// Object categories available for FBX export.
#[derive(Hash)]
pub enum FbxObjectType {
    /// Export empty objects.
    Empty => "EMPTY",
    /// Export cameras.
    Camera => "CAMERA",
    /// Export lights.
    Light => "LIGHT",
    /// Export armatures.
    Armature => "ARMATURE",
    /// Export meshes.
    Mesh => "MESH",
    /// Export other geometry types, converting them to meshes.
    Other => "OTHER",
}
}

crate::enums::impl_string_conversions!(FbxObjectType);

impl From<HashSet<FbxObjectType>> for OperatorValue {
    fn from(values: HashSet<FbxObjectType>) -> Self {
        Self::StringSet(values.into_iter().map(String::from).collect())
    }
}
