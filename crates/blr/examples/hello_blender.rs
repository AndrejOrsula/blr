//! Create one cube in Blender 5.3.0.

use blr::{BlResult, BlendProject, BlenderSession, MeshPrimitive, Object, PrimitivePlacement};

fn main() -> BlResult<()> {
    use blr::ObjectPrimitivesExt;

    let session = BlenderSession::initialize()?;
    let _project = BlendProject::empty(&session)?;
    session.run(|bl| {
        Object::new_mesh_primitive(
            bl,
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
