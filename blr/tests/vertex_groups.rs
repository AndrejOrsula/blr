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
            let _blend = BlendProject::empty(py).expect("factory reset");
            let cube = Object::new_mesh_primitive_cube(py, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3])
                .expect("cube");

            // Create a group and assign three vertices at weight 0.5.
            let group = cube.add_vertex_group(py, "Group").expect("add group");
            assert_eq!(group.name(py).expect("name"), "Group");
            assert_eq!(cube.vertex_group_list(py).expect("groups").len(), 1);
            group
                .assign(py, &[0, 1, 2], 0.5, VertexGroupAssign::Replace)
                .expect("assign");

            let w0 = group.vertex_weight(py, 0).expect("weight 0");
            assert!(
                matches!(w0, Some(w) if (w - 0.5).abs() < 1e-6),
                "vertex 0 weight ~0.5, got {w0:?}"
            );
            // An unassigned vertex reads as None.
            assert_eq!(group.vertex_weight(py, 7).expect("weight 7"), None);

            // Remove one vertex; it drops out, the others remain.
            group.remove_vertices(py, &[0]).expect("remove vertex");
            assert_eq!(
                group.vertex_weight(py, 0).expect("weight 0 after remove"),
                None
            );
            let w1 = group.vertex_weight(py, 1).expect("weight 1");
            assert!(
                matches!(w1, Some(w) if (w - 0.5).abs() < 1e-6),
                "vertex 1 still ~0.5, got {w1:?}"
            );

            // Lookup by name; then remove the group.
            assert!(cube.vertex_group(py, "Group").expect("lookup").is_some());
            assert!(cube
                .vertex_group(py, "Nope")
                .expect("lookup missing")
                .is_none());
            cube.remove_vertex_group(py, &group).expect("remove group");
            assert!(cube
                .vertex_group(py, "Group")
                .expect("lookup after remove")
                .is_none());

            // clear_vertex_groups removes every group.
            cube.add_vertex_group(py, "A").expect("add A");
            cube.add_vertex_group(py, "B").expect("add B");
            cube.clear_vertex_groups(py).expect("clear");
            assert!(cube.vertex_group(py, "A").expect("lookup A").is_none());
            assert!(cube.vertex_group(py, "B").expect("lookup B").is_none());
        });
    }
}
