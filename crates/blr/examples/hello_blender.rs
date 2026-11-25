//! Minimal application using the configured Blender 5.3.0 runtime.

use blr::{BlResult, BlendProject, BlenderSession, MeshPrimitive, Object, PrimitivePlacement};

fn main() -> BlResult<()> {
    use blr::ObjectPrimitivesExt;

    let session = BlenderSession::initialize()?;
    let _project = BlendProject::empty(&session)?;
    session.with_python(|access| {
        Object::try_new_mesh_primitive(
            access,
            MeshPrimitive::Cube {
                size: 1.0,
                calc_uvs: true,
            },
            PrimitivePlacement::default(),
        )?;
        Ok(())
    })?;
    println!("Created one cube in Blender.");
    Ok(())
}
