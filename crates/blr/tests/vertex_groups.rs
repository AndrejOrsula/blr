//! Live round-trip for vertex groups — run one-test-per-process in the bpy container
//! (`bpy` is thread-bound). Compile-verified locally with `--no-run`.

#[cfg(test)]
mod tests {
    use blr::error::BlError;
    use blr::project::BlendProject;
    use blr::runtime::BlenderSession;
    use blr::types::{
        Object, ObjectExt, ObjectPrimitivesExt, PrimitiveUvs, VertexGroupAssign, VertexGroupExt,
        VertexGroupMethods,
    };
    use pyo3::exceptions::PyReferenceError;
    use pyo3::{Python, intern};

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn vertex_groups_round_trip() {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let cube = Object::try_new_mesh_primitive_cube(
                access,
                2.0,
                PrimitiveUvs::Generate,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )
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
            assert!(
                cube.vertex_group(access, "Group")
                    .expect("lookup")
                    .is_some(),
                "group lookup should find the existing group"
            );
            assert!(
                cube.vertex_group(access, "Nope")
                    .expect("lookup missing")
                    .is_none(),
                "group lookup should miss an unknown group"
            );
            cube.remove_vertex_group(access, &group)
                .expect("remove group");
            assert!(
                cube.vertex_group(access, "Group")
                    .expect("lookup after remove")
                    .is_none(),
                "removed group should be absent"
            );

            // clear_vertex_groups removes every group.
            cube.add_vertex_group(access, "A").expect("add A");
            cube.add_vertex_group(access, "B").expect("add B");
            cube.clear_vertex_groups(access).expect("clear");
            assert!(
                cube.vertex_group(access, "A").expect("lookup A").is_none(),
                "clearing groups should remove group A"
            );
            assert!(
                cube.vertex_group(access, "B").expect("lookup B").is_none(),
                "clearing groups should remove group B"
            );
        });
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn vertex_group_assignment_rejects_non_finite_and_keeps_blender_clamping() {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let cube = Object::try_new_mesh_primitive_cube(
                access,
                2.0,
                PrimitiveUvs::Generate,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )
            .expect("cube");
            let group = cube.add_vertex_group(access, "Weights").expect("group");

            let nan = group.assign(access, &[0], f64::NAN, VertexGroupAssign::Replace);
            assert!(
                matches!(nan, Err(BlError::ValueError(_))),
                "NaN must fail before Blender dispatch: {nan:?}"
            );
            assert_eq!(
                group.vertex_weight(access, 0).expect("unassigned weight"),
                None
            );

            group
                .assign(access, &[0], 2.0, VertexGroupAssign::Replace)
                .expect("finite weight remains accepted for Blender clamping");
            assert!(
                matches!(
                    group.vertex_weight(access, 0).expect("clamped weight"),
                    Some(weight) if (weight - 1.0).abs() < 1e-6
                ),
                "Blender should clamp the assigned weight to 1.0"
            );
        });
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    #[expect(
        clippy::too_many_lines,
        reason = "linear live-Blender scenario rejects a foreign handle in each group operation"
    )]
    fn foreign_vertex_group_handle_is_rejected_without_mutating_owner() {
        use blr::prelude::PyObjectBase;
        use pyo3::types::PyAnyMethods;

        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let owner = Object::try_new_mesh(access, [0.0; 3], [0.0; 3]).expect("owner");
            let foreign_owner =
                Object::try_new_mesh(access, [3.0, 0.0, 0.0], [0.0; 3]).expect("foreign owner");
            let local = owner
                .add_vertex_group(access, "Shared")
                .expect("local group");
            let foreign = foreign_owner
                .add_vertex_group(access, "Shared")
                .expect("foreign group");
            assert_eq!(
                local.name(py).expect("local name"),
                foreign.name(py).expect("foreign name")
            );

            let local_pointer: usize = local
                .bind(py)
                .as_any()
                .call_method0(intern!(py, "as_pointer"))
                .expect("local pointer")
                .extract()
                .expect("local pointer integer");
            let foreign_pointer: usize = foreign
                .bind(py)
                .as_any()
                .call_method0(intern!(py, "as_pointer"))
                .expect("foreign pointer")
                .extract()
                .expect("foreign pointer integer");
            let owner_before = owner.vertex_group_list(access).expect("owner groups");
            let foreign_before = foreign_owner
                .vertex_group_list(access)
                .expect("foreign groups");
            assert_eq!(owner_before.len(), 1);
            assert_eq!(foreign_before.len(), 1);
            assert_eq!(
                owner_before[0]
                    .bind(py)
                    .as_any()
                    .call_method0(intern!(py, "as_pointer"))
                    .expect("owner group pointer")
                    .extract::<usize>()
                    .expect("owner pointer integer"),
                local_pointer
            );
            assert_eq!(
                foreign_before[0]
                    .bind(py)
                    .as_any()
                    .call_method0(intern!(py, "as_pointer"))
                    .expect("foreign group pointer")
                    .extract::<usize>()
                    .expect("foreign pointer integer"),
                foreign_pointer
            );

            let rejected = owner.remove_vertex_group(access, &foreign);
            assert!(
                matches!(rejected, Err(BlError::ValueError(ref message)) if message.contains("vertex group does not belong")),
                "foreign vertex group must be rejected before collection mutation: {rejected:?}"
            );
            let owner_after_rejection = owner.vertex_group_list(access).expect("owner groups");
            let foreign_after_rejection = foreign_owner
                .vertex_group_list(access)
                .expect("foreign groups");
            assert_eq!(owner_after_rejection.len(), 1);
            assert_eq!(foreign_after_rejection.len(), 1);
            assert_eq!(
                owner_after_rejection[0]
                    .bind(py)
                    .as_any()
                    .call_method0(intern!(py, "as_pointer"))
                    .expect("owner group pointer")
                    .extract::<usize>()
                    .expect("owner pointer integer"),
                local_pointer
            );
            assert_eq!(
                foreign_after_rejection[0]
                    .bind(py)
                    .as_any()
                    .call_method0(intern!(py, "as_pointer"))
                    .expect("foreign group pointer")
                    .extract::<usize>()
                    .expect("foreign pointer integer"),
                foreign_pointer
            );

            owner
                .remove_vertex_group(access, &local)
                .expect("local group removal");
            assert_eq!(
                owner.vertex_group_list(access).expect("owner groups").len(),
                0
            );
            assert_eq!(
                foreign_owner
                    .vertex_group_list(access)
                    .expect("foreign groups")
                    .len(),
                1
            );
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
            let cube = Object::try_new_mesh_primitive_cube(
                access,
                2.0,
                PrimitiveUvs::Generate,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )
            .expect("cube");
            let group = cube.add_vertex_group(access, "Group").expect("add group");
            cube.remove_vertex_group(access, &group)
                .expect("remove group");

            let error = group
                .vertex_weight(access, 0)
                .expect_err("a removed group must not look absent");
            assert!(
                matches!(&error, BlError::PyError(error) if error.is_instance_of::<PyReferenceError>(py)),
                "removed group lookup should preserve Blender's reference error: {error:?}"
            );
        });
    }
}
