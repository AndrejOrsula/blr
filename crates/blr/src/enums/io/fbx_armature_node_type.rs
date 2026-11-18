use crate::macros::string_enum;
string_enum! {
/// FBX node type used for the armature root.
pub enum FbxArmatureNodeType {
    /// Represent the armature as a null node.
    Null => "NULL",
    /// Represent the armature as a root node.
    Root => "ROOT",
    /// Represent the armature as a limb node.
    LimbNode => "LIMBNODE",
}
}

crate::enums::impl_string_conversions!(FbxArmatureNodeType);
