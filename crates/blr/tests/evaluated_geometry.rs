//! Live round-trip for evaluated-geometry readback — run one-test-per-process in the bpy
//! container (`bpy` is thread-bound). Compile-verified locally with `--no-run`.

#[cfg(test)]
mod tests {
    use blr::prelude::*;
    use blr::{Mesh, Modifier_type, Object};
    use pyo3::prelude::*;
    use std::panic::{catch_unwind, AssertUnwindSafe};

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn evaluated_geometry_round_trip() {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let cube =
                Object::new_mesh_primitive_cube(access, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3])
                    .expect("cube");

            // Base mesh readers: cube is 8 verts, 12 triangles, 6 quad faces.
            let base = Mesh::from_active(access).expect("active mesh");
            assert_eq!(base.positions(access).expect("base positions").len(), 8);
            assert_eq!(base.normals(access).expect("base normals").len(), 8);
            assert_eq!(base.triangles(access).expect("base triangles").len(), 12);
            let base_faces = base.polygon_indices(access).expect("base faces");
            assert_eq!(base_faces.len(), 6);
            assert!(base_faces.iter().all(|f| f.len() == 4));

            // A Subsurf level-1 modifier subdivides on evaluation.
            let modifier = cube
                .add_modifier(access, Modifier_type::Subsurf)
                .expect("add subsurf");
            modifier
                .as_subsurf(access)
                .expect("as subsurf")
                .set_levels(py, 1)
                .expect("set levels");

            let depsgraph = blr::bpy::evaluated_depsgraph_get(py).expect("depsgraph");

            // Evaluated view: modifier applied -> more than 8 vertices.
            let mut evaluated = cube
                .evaluated_mesh(access, &depsgraph)
                .expect("evaluated mesh");
            let eval_positions = evaluated.positions(access).expect("eval positions");
            assert!(
                eval_positions.len() > 8,
                "subsurf must add vertices (got {})",
                eval_positions.len()
            );
            assert_eq!(
                evaluated.normals(access).expect("eval normals").len(),
                eval_positions.len()
            );
            assert!(!evaluated
                .triangles(access)
                .expect("eval triangles")
                .is_empty());
            let eval_faces = evaluated.polygon_indices(access).expect("eval faces");
            assert!(!eval_faces.is_empty());
            assert!(eval_faces.iter().all(|f| f.len() >= 3));
            evaluated.close(access).expect("close evaluated mesh");
            assert!(evaluated.close(access).is_ok(), "close must be idempotent");
            assert!(matches!(
                evaluated.positions(access),
                Err(BlError::ResourceClosed {
                    resource: "EvaluatedMesh"
                })
            ));

            // Owned snapshot path: same vertex count, auto-cleared, closure Result propagates.
            let owned_count = cube
                .with_evaluated_mesh(access, &depsgraph, false, |access, mesh| {
                    Ok(mesh.positions(access)?.len())
                })
                .expect("with_evaluated_mesh");
            assert_eq!(owned_count, eval_positions.len());
        });
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run with `--ignored` inside the bpy container"]
    fn with_evaluated_mesh_closes_after_callback_panic() {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let cube =
                Object::new_mesh_primitive_cube(access, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3])
                    .expect("cube");
            let depsgraph = blr::bpy::evaluated_depsgraph_get(py).expect("depsgraph");

            let panic_result = catch_unwind(AssertUnwindSafe(|| {
                cube.with_evaluated_mesh(
                    access,
                    &depsgraph,
                    false,
                    |_access, _mesh| -> BlResult<()> { panic!("callback panic") },
                )
                .expect("callback should panic");
            }));
            assert!(panic_result.is_err(), "callback panic must be resumed");

            let count = cube
                .with_evaluated_mesh(access, &depsgraph, false, |access, mesh| {
                    Ok(mesh.positions(access)?.len())
                })
                .expect("a second owned evaluation should work after panic cleanup");
            assert_eq!(count, 8);
        });
    }

    /// Regression test for the mesh-parent identity bug: before the fix, `find_parent_object`
    /// matched by name substring so an object named "Cube" would be returned for a mesh that
    /// belongs to "Cube.001".  The fix uses Python pointer identity (`.is()`), which correctly
    /// distinguishes the two objects even when one name is a prefix of the other.
    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn find_parent_object_uses_identity_not_substring() {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");

            // Create two cubes; Blender auto-names them "Cube" and "Cube.001" — the second name
            // starts with the first, which was the trigger for the old name-substring bug.
            let cube1 =
                Object::new_mesh_primitive_cube(access, 1.0, true, [0.0; 3], [0.0; 3], [1.0; 3])
                    .expect("cube1");
            let cube2 = Object::new_mesh_primitive_cube(
                access,
                1.0,
                true,
                [3.0, 0.0, 0.0],
                [0.0; 3],
                [1.0; 3],
            )
            .expect("cube2");

            let name1 = cube1.name(py).expect("cube1 name");
            let name2 = cube2.name(py).expect("cube2 name");
            // Guard: name2 must start with name1 (classic bug trigger: "Cube.001" starts with "Cube").
            assert!(
                name2.starts_with(&name1),
                "test precondition: '{name2}' must start with '{name1}'"
            );

            // Retrieve each object's mesh data-block.
            let mesh1: Mesh = cube1
                .bind(py)
                .getattr("data")
                .expect("cube1 data")
                .extract()
                .expect("mesh1");
            let mesh2: Mesh = cube2
                .bind(py)
                .getattr("data")
                .expect("cube2 data")
                .extract()
                .expect("mesh2");

            // find_parent_object on mesh2 must return cube2, NOT cube1 (which is what the old
            // substring match would have returned, since "Cube" is a prefix of "Cube.001").
            let parent2 = mesh2
                .find_parent_object(access)
                .expect("find_parent_object mesh2")
                .expect("mesh2 must have a parent object");
            assert!(
                parent2.bind(py).is(cube2.bind(py)),
                "find_parent_object must use pointer identity: expected '{name2}', \
                 but a substring match would return '{name1}'"
            );

            // And mesh1's parent must be cube1.
            let parent1 = mesh1
                .find_parent_object(access)
                .expect("find_parent_object mesh1")
                .expect("mesh1 must have a parent object");
            assert!(
                parent1.bind(py).is(cube1.bind(py)),
                "find_parent_object for mesh1 must return cube1"
            );
        });
    }

    /// Regression test for bug #7: `add_primitive_*` methods entered edit mode but never exited,
    /// so (a) the new geometry was not committed back to the mesh data-block and (b) the object
    /// was left stranded in edit mode. After the fix the geometry must be immediately readable and
    /// the object's mode must be `"OBJECT"`.
    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn add_primitive_exits_edit_mode_and_commits_geometry() {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");

            // Create an empty mesh object (no geometry yet — 0 vertices).
            let obj = Object::new_mesh(access, [0.0; 3], [0.0; 3]).expect("new empty mesh object");
            let mesh: Mesh = obj
                .bind(py)
                .getattr(pyo3::intern!(py, "data"))
                .expect("obj.data")
                .extract()
                .expect("Mesh");

            // Before: no vertices.
            let verts_before = mesh
                .bind(py)
                .getattr(pyo3::intern!(py, "vertices"))
                .expect("vertices")
                .len()
                .expect("len");
            assert_eq!(verts_before, 0, "fresh mesh must start with 0 vertices");

            // Act: add a 32-vertex circle into the mesh.
            mesh.add_primitive_circle(
                access, 32, 1.0, "NOTHING", false, [0.0; 3], [0.0; 3], [1.0; 3],
            )
            .expect("add_primitive_circle");

            // Assert (a): geometry was committed — vertices are now readable immediately.
            let verts_after = mesh
                .bind(py)
                .getattr(pyo3::intern!(py, "vertices"))
                .expect("vertices after")
                .len()
                .expect("len after");
            assert_eq!(
                verts_after, 32,
                "circle primitive must commit 32 vertices; got {verts_after}"
            );

            // Assert (b): object mode was restored to OBJECT (no mode leak).
            let mode: String = obj
                .bind(py)
                .getattr(pyo3::intern!(py, "mode"))
                .expect("mode attr")
                .extract()
                .expect("mode string");
            assert_eq!(
                mode, "OBJECT",
                "add_primitive_circle must leave object in OBJECT mode"
            );
        });
    }
}
