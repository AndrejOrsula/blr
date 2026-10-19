//! Minimal application using the configured Blender 5.2 runtime.

use blr::prelude::*;

fn main() -> BlResult<()> {
    let session = BlenderSession::initialize()?;
    let _project = BlendProject::empty(&session)?;
    session.with_python(|access| {
        Object::new_mesh_primitive(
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
