//! Live tests for the mesh-primitive ergonomics: every `ObjectPrimitivesExt` constructor yields a
//! mesh object with geometry, and every `MeshPrimitivesExt` adder grows an existing mesh.
//!
//! `#[ignore]`d because they need a live embedded `bpy`; run with
//! `cargo test -p blr -- --ignored` inside the bpy container.

#[cfg(test)]
mod tests {
    use blr::prelude::*;
    use blr::types::{Mesh, Object};
    use blr::BlResult;
    use pyo3::prelude::*;

    fn object_vertex_count(py: Python, object: &Object) -> BlResult<usize> {
        Ok(object
            .bind(py)
            .getattr("data")?
            .getattr("vertices")?
            .len()?)
    }

    fn mesh_vertex_count(py: Python, mesh: &Mesh) -> BlResult<usize> {
        Ok(mesh.bind(py).getattr("vertices")?.len()?)
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn object_primitive_constructors_yield_geometry() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let z = [0.0, 0.0, 0.0];
            let one = [1.0, 1.0, 1.0];
            let data = py.import("bpy")?.getattr("data")?;
            let objects = data.getattr("objects")?;
            let meshes = data.getattr("meshes")?;
            let object_count = objects.len()?;
            let mesh_count = meshes.len()?;

            // Every constructor must produce a mesh object with vertices.
            let circle =
                Object::new_mesh_primitive_circle(access, 16, 1.0, "NGON", true, z, z, one)?;
            assert!(object_vertex_count(py, &circle)? > 0, "circle has vertices");

            let cone = Object::new_mesh_primitive_cone(
                access, 16, 1.0, 0.0, 2.0, "NGON", true, z, z, one,
            )?;
            assert!(object_vertex_count(py, &cone)? > 0, "cone has vertices");

            let cylinder =
                Object::new_mesh_primitive_cylinder(access, 16, 1.0, 2.0, "NGON", true, z, z, one)?;
            assert!(
                object_vertex_count(py, &cylinder)? > 0,
                "cylinder has vertices"
            );

            let grid = Object::new_mesh_primitive_grid(access, 4, 4, 2.0, true, z, z, one)?;
            assert!(object_vertex_count(py, &grid)? > 0, "grid has vertices");

            let ico = Object::new_mesh_primitive_ico_sphere(access, 2, 1.0, true, z, z, one)?;
            assert!(
                object_vertex_count(py, &ico)? > 0,
                "ico_sphere has vertices"
            );

            let monkey = Object::new_mesh_primitive_monkey(access, 2.0, true, z, z, one)?;
            assert!(object_vertex_count(py, &monkey)? > 0, "monkey has vertices");

            let plane = Object::new_mesh_primitive_plane(access, 2.0, true, z, z, one)?;
            assert!(object_vertex_count(py, &plane)? > 0, "plane has vertices");

            let torus = Object::new_mesh_primitive_torus(
                access,
                z,
                z,
                12,
                6,
                "MAJOR_MINOR",
                1.0,
                0.25,
                1.25,
                0.75,
                true,
            )?;
            assert!(object_vertex_count(py, &torus)? > 0, "torus has vertices");

            let uv = Object::new_mesh_primitive_uv_sphere(access, 16, 8, 1.0, true, z, z, one)?;
            assert!(object_vertex_count(py, &uv)? > 0, "uv_sphere has vertices");
            assert_eq!(objects.len()?, object_count + 9);
            assert_eq!(meshes.len()?, mesh_count + 9);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn mesh_primitive_adders_grow_geometry() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let z = [0.0, 0.0, 0.0];
            let one = [1.0, 1.0, 1.0];

            // Start from a cube object and append primitives to ITS mesh; each adder must strictly
            // grow the vertex count (the new geometry is committed on the edit-mode exit).
            let _cube = Object::new_mesh_primitive_cube(access, 2.0, true, z, z, one)?;
            let mesh = Mesh::from_active(access)?;
            let mut count = mesh_vertex_count(py, &mesh)?;

            mesh.add_primitive_cone(access, 16, 1.0, 0.0, 2.0, "NGON", true, z, z, one)?;
            let next = mesh_vertex_count(py, &mesh)?;
            assert!(next > count, "cone grows geometry");
            count = next;

            mesh.add_primitive_cylinder(access, 16, 1.0, 2.0, "NGON", true, z, z, one)?;
            let next = mesh_vertex_count(py, &mesh)?;
            assert!(next > count, "cylinder grows geometry");
            count = next;

            mesh.add_primitive_grid(access, 4, 4, 2.0, true, z, z, one)?;
            let next = mesh_vertex_count(py, &mesh)?;
            assert!(next > count, "grid grows geometry");
            count = next;

            mesh.add_primitive_ico_sphere(access, 2, 1.0, true, z, z, one)?;
            let next = mesh_vertex_count(py, &mesh)?;
            assert!(next > count, "ico_sphere grows geometry");
            count = next;

            mesh.add_primitive_monkey(access, 1.0, true, z, z, one)?;
            let next = mesh_vertex_count(py, &mesh)?;
            assert!(next > count, "monkey grows geometry");
            count = next;

            mesh.add_primitive_plane(access, 2.0, true, z, z, one)?;
            let next = mesh_vertex_count(py, &mesh)?;
            assert!(next > count, "plane grows geometry");
            count = next;

            mesh.add_primitive_torus(
                access,
                z,
                z,
                12,
                6,
                "MAJOR_MINOR",
                1.0,
                0.25,
                1.25,
                0.75,
                true,
            )?;
            let next = mesh_vertex_count(py, &mesh)?;
            assert!(next > count, "torus grows geometry");
            Ok(())
        })
    }
}
