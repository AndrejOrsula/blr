//! Minimal application using the configured Blender 5.2 runtime.

use blr::{prelude::*, types::Object};

fn main() -> BlResult<()> {
    let session = BlenderSession::initialize()?;
    let _project = BlendProject::empty(&session)?;
    session.with_python(|access| {
        Object::new_mesh_primitive_cube(access, 1.0, true, [0.0; 3], [0.0; 3], [1.0; 3])?;
        Ok(())
    })?;
    println!("Created one cube in Blender.");
    Ok(())
}
