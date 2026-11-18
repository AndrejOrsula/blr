use crate::macros::string_enum;
string_enum! {
/// Heuristic used to identify bones when importing glTF.
pub enum GltfBoneHeuristic {
    /// Place bone tips on local +Y for Blender import/export round trips.
    Blender => "BLENDER",
    /// Place a single-child bone tip on the local axis closest to its child.
    Temperance => "TEMPERANCE",
    /// Place a single-child bone tip at the child's root; scaling may be less accurate.
    Fortune => "FORTUNE",
}
}

crate::enums::impl_string_conversions!(GltfBoneHeuristic);
