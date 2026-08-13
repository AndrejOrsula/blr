//! Live round-trip for vertex groups — run one-test-per-process in the bpy container
//! (`bpy` is thread-bound). Compile-verified locally with `--no-run`.

#[cfg(test)]
mod tests {
    use blr::prelude::*;
    use blr::Object;
    use pyo3::prelude::*;

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn vertex_groups_round_trip() {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let cube =
                Object::new_mesh_primitive_cube(access, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3])
                    .expect("cube");

            // Create a group and assign three vertices at weight 0.5.
            let group = cube.add_vertex_group(access, "Group").expect("add group");
            assert_eq!(group.name(py).expect("name"), "Group");
            assert_eq!(cube.vertex_group_list(access).expect("groups").len(), 1);
            group
                .assign(access, &[0, 1, 2], 0.5, VertexGroupAssign::Replace)
                .expect("assign");

            let w0 = group.vertex_weight(access, 0).expect("weight 0");
            assert!(
                matches!(w0, Some(w) if (w - 0.5).abs() < 1e-6),
                "vertex 0 weight ~0.5, got {w0:?}"
            );
            // An unassigned vertex reads as None.
            assert_eq!(group.vertex_weight(access, 7).expect("weight 7"), None);

            // Remove one vertex; it drops out, the others remain.
            group.remove_vertices(access, &[0]).expect("remove vertex");
            assert_eq!(
                group
                    .vertex_weight(access, 0)
                    .expect("weight 0 after remove"),
                None
            );
            let w1 = group.vertex_weight(access, 1).expect("weight 1");
            assert!(
                matches!(w1, Some(w) if (w - 0.5).abs() < 1e-6),
                "vertex 1 still ~0.5, got {w1:?}"
            );

            // Lookup by name; then remove the group.
            assert!(cube
                .vertex_group(access, "Group")
                .expect("lookup")
                .is_some());
            assert!(cube
                .vertex_group(access, "Nope")
                .expect("lookup missing")
                .is_none());
            cube.remove_vertex_group(access, &group)
                .expect("remove group");
            assert!(cube
                .vertex_group(access, "Group")
                .expect("lookup after remove")
                .is_none());

            // clear_vertex_groups removes every group.
            cube.add_vertex_group(access, "A").expect("add A");
            cube.add_vertex_group(access, "B").expect("add B");
            cube.clear_vertex_groups(access).expect("clear");
            assert!(cube.vertex_group(access, "A").expect("lookup A").is_none());
            assert!(cube.vertex_group(access, "B").expect("lookup B").is_none());
        });
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn vertex_weight_propagates_removed_group_error() {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let cube =
                Object::new_mesh_primitive_cube(access, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3])
                    .expect("cube");
            let group = cube.add_vertex_group(access, "Group").expect("add group");
            cube.remove_vertex_group(access, &group)
                .expect("remove group");

            let error = group
                .vertex_weight(access, 0)
                .expect_err("a removed group must not look absent");
            assert!(
                matches!(error, blr::BlError::PyError(error) if error.is_instance_of::<pyo3::exceptions::PyReferenceError>(py))
            );
        });
    }
}
