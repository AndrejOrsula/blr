use blr::result::BlResult;
use blr::runtime::SessionAccess;
use blr::types::{DataLayers, Depsgraph, MeshGeometryExt, Object, ObjectExt};

/// Reads the maximum Z coordinate from an object's evaluated mesh.
///
/// Empty meshes retain the existing `f32::NEG_INFINITY` result.
pub fn evaluated_max_z(
    object: &Object,
    access: SessionAccess<'_, '_>,
    depsgraph: &Depsgraph,
) -> BlResult<f32> {
    object.with_evaluated_mesh(access, depsgraph, DataLayers::Minimal, |access, mesh| {
        Ok(mesh
            .positions(access)?
            .iter()
            .map(|position| position[2])
            .fold(f32::NEG_INFINITY, f32::max))
    })
}
