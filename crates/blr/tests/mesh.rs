//! Runtime regressions for mesh receiver ownership and mutation truth.
//!
//! These tests require the embedded Blender Python module and run one test per process. They
//! assert both the returned [`BlError`] shape and the Blender-side datablock/geometry state after
//! each operation.

mod common;

#[cfg(test)]
mod tests {
    use crate::common;
    use blr::prelude::PyObjectBase;
    use blr::{
        BlError, BlResult, BlendProject, BlenderSession, Collection, Mesh, MeshExt,
        MeshGeometryExt, Object, Object_mode, ObjectExt, SessionAccess, ShapeKeySource, bpy,
    };
    use pyo3::intern;
    use pyo3::prelude::{Bound, PyAny, PyModule, Python};
    use pyo3::types::PyAnyMethods;
    use std::collections::HashSet;

    #[derive(Debug, Eq, PartialEq)]
    struct ContextSnapshot {
        selected: HashSet<usize>,
        active: Option<usize>,
    }

    fn context_snapshot(py: Python<'_>) -> BlResult<ContextSnapshot> {
        let selected = bpy::context_manifest::selected_objects(py)?
            .iter()
            .map(|object| common::rna_pointer(object.bind(py).as_any()))
            .collect::<BlResult<HashSet<_>>>()?;
        let active = bpy::context_manifest::active_object(py)?
            .as_ref()
            .map(|object| common::rna_pointer(object.bind(py).as_any()))
            .transpose()?;
        Ok(ContextSnapshot { selected, active })
    }

    fn select_object(py: Python<'_>, object: &Object, state: bool) -> BlResult<()> {
        object
            .bind(py)
            .call_method1(intern!(py, "select_set"), (state,))?;
        Ok(())
    }
    fn new_mesh(py: Python<'_>, name: &str) -> BlResult<Mesh> {
        Ok(py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "meshes"))?
            .call_method1(intern!(py, "new"), (name,))?
            .extract()?)
    }

    fn mesh_counts(mesh: &Mesh, py: Python<'_>) -> BlResult<(usize, usize, usize)> {
        let bound = mesh.bind(py);
        Ok((
            bound.getattr(intern!(py, "vertices"))?.len()?,
            bound.getattr(intern!(py, "edges"))?.len()?,
            bound.getattr(intern!(py, "polygons"))?.len()?,
        ))
    }

    fn mesh_positions(mesh: &Mesh, py: Python<'_>) -> BlResult<Vec<[f64; 3]>> {
        mesh.bind(py)
            .getattr(intern!(py, "vertices"))?
            .try_iter()?
            .map(|vertex| {
                let vertex = vertex?;
                let coordinates = vertex.getattr(intern!(py, "co"))?;
                Ok([
                    coordinates.get_item(0)?.extract::<f64>()?,
                    coordinates.get_item(1)?.extract::<f64>()?,
                    coordinates.get_item(2)?.extract::<f64>()?,
                ])
            })
            .collect()
    }

    fn mesh_is_present(mesh: &Mesh, py: Python<'_>) -> BlResult<bool> {
        let receiver_pointer = common::rna_pointer(mesh.bind(py).as_any())?;
        let meshes = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "meshes"))?;
        for candidate in meshes.try_iter()? {
            if common::rna_pointer(&candidate?)? == receiver_pointer {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn link_mesh_object<'py>(
        py: Python<'py>,
        mesh: &Mesh,
        name: &str,
    ) -> BlResult<Bound<'py, PyAny>> {
        let bpy = py.import(intern!(py, "bpy"))?;
        let object = bpy
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "objects"))?
            .call_method1(intern!(py, "new"), (name, mesh.bind(py)))?;
        bpy.getattr(intern!(py, "context"))?
            .getattr(intern!(py, "scene"))?
            .getattr(intern!(py, "collection"))?
            .getattr(intern!(py, "objects"))?
            .call_method1(intern!(py, "link"), (&object,))?;
        Ok(object)
    }

    fn link_mesh_object_via_collection(
        access: SessionAccess<'_, '_>,
        mesh: &Mesh,
        name: &str,
    ) -> BlResult<Object> {
        use blr::CollectionExt;

        let py = access.raw_python();
        let bpy = py.import(intern!(py, "bpy"))?;
        let object: Object = bpy
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "objects"))?
            .call_method1(intern!(py, "new"), (name, mesh.bind(py)))?
            .extract()?;
        let collection: Collection = bpy
            .getattr(intern!(py, "context"))?
            .getattr(intern!(py, "scene"))?
            .getattr(intern!(py, "collection"))?
            .extract()?;
        collection.link_object(access, &object)?;
        Ok(object)
    }

    fn unlinked_mesh_object(py: Python<'_>, mesh: &Mesh, name: &str) -> BlResult<Object> {
        Ok(py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "objects"))?
            .call_method1(intern!(py, "new"), (name, mesh.bind(py)))?
            .extract()?)
    }

    fn setup() -> BlResult<(BlenderSession, Mesh)> {
        let session = BlenderSession::initialize()?;
        let _project = BlendProject::empty(&session)?;
        let mesh = session.with_python(|access| {
            let py = access.raw_python();
            new_mesh(py, "MeshReceiver")
        })?;
        Ok((session, mesh))
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone inside the bpy container"]
    fn from_data_rejects_knowable_shape_and_index_errors_before_mutation() -> BlResult<()> {
        let (session, mesh) = setup()?;
        session.with_python(|access| {
            let py = access.raw_python();
            let before = mesh_counts(&mesh, py)?;
            let receiver_pointer_before = common::rna_pointer(mesh.bind(py).as_any())?;

            let error = mesh
                .from_data(
                    access,
                    "prevalidation",
                    vec![[0.0, 0.0, 0.0]],
                    vec![[0, 1]],
                    vec![],
                )
                .expect_err("out-of-range edge must be rejected before Blender mutation");
            assert!(
                matches!(error, BlError::ValueError(message) if message.contains("edge 0")),
                "invalid edge must be rejected before any Blender mutation"
            );
            assert_eq!(
                mesh_counts(&mesh, py)?,
                before,
                "rejecting the invalid edge must preserve the mesh geometry"
            );
            assert!(
                mesh_is_present(&mesh, py)?,
                "invalid edge input must preserve the receiver"
            );
            assert_eq!(
                common::rna_pointer(mesh.bind(py).as_any())?,
                receiver_pointer_before
            );

            let error = mesh
                .from_data(
                    access,
                    "prevalidation",
                    vec![[0.0, 0.0, 0.0]],
                    vec![],
                    vec![vec![0, 0]],
                )
                .expect_err("too-short face must be rejected before Blender mutation");
            assert!(
                matches!(error, BlError::ValueError(message) if message.contains("face 0")),
                "invalid face must be rejected before any Blender mutation"
            );
            assert_eq!(
                mesh_counts(&mesh, py)?,
                before,
                "rejecting the invalid face must preserve the mesh geometry"
            );
            assert!(
                mesh_is_present(&mesh, py)?,
                "invalid face input must preserve the receiver"
            );
            assert_eq!(
                common::rna_pointer(mesh.bind(py).as_any())?,
                receiver_pointer_before
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone inside the bpy container"]
    fn from_data_preflight_preserves_evaluation_but_dispatch_invalidates_it() -> BlResult<()> {
        let session = BlenderSession::initialize()?;
        let _project = BlendProject::empty(&session)?;
        let mesh = session.with_python(|access| {
            let py = access.raw_python();
            new_mesh(py, "MeshEvaluationBoundary")
        })?;
        session.with_python(|access| {
            let py = access.raw_python();
            mesh.from_data(
                access,
                "evaluation-boundary-initial",
                vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
                vec![],
                vec![vec![0, 1, 2]],
            )?;
            let owner: Object = link_mesh_object(py, &mesh, "MeshEvaluationBoundary")?.extract()?;
            let depsgraph = bpy::evaluated_depsgraph_get(py)?;
            let mut evaluated = owner.evaluated_mesh(access, &depsgraph)?;
            assert_eq!(evaluated.positions(access)?.len(), 3, "initial eval retains seeded triangle");

            let preflight_error = mesh
                .from_data(
                    access,
                    "evaluation-boundary-repeated-face-index",
                    vec![[2.0, 0.0, 0.0], [3.0, 0.0, 0.0], [2.0, 1.0, 0.0]],
                    vec![],
                    vec![vec![0, 1, 0]],
                )
                .expect_err("repeated face index must be rejected before mutation");
            assert!(matches!(
                preflight_error,
                BlError::ValueError(message)
                    if message == "face 0 repeats vertex index 0 at corner 2; face corners must form a simple cycle"
            ), "repeated face index must be rejected before any Blender mutation");
            assert_eq!(
                evaluated.positions(access)?.len(),
                3,
                "rejecting the input must preserve a held evaluated mesh"
            );

            mesh.from_data(
                access,
                "evaluation-boundary-success",
                vec![[2.0, 0.0, 0.0], [3.0, 0.0, 0.0], [2.0, 1.0, 0.0]],
                vec![],
                vec![vec![0, 1, 2]],
            )?;
            let stale_read = evaluated.positions(access);
            assert!(matches!(
                stale_read,
                Err(BlError::ValueError(message)) if message.contains("owner was invalidated")
            ), "successful mesh replacement must invalidate prior evaluation");
            assert!(matches!(
                evaluated.close(access),
                Err(BlError::ValueError(message)) if message.contains("owner was invalidated")
            ), "closing invalidated evaluation must report the invalidated owner");

            let failed_mesh = new_mesh(py, "MeshEvaluationBoundaryFailed")?;
            failed_mesh.from_data(
                access,
                "evaluation-boundary-failed-initial",
                vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
                vec![],
                vec![vec![0, 1, 2]],
            )?;
            let failed_owner: Object =
                link_mesh_object(py, &failed_mesh, "MeshEvaluationBoundaryFailedObject")?
                    .extract()?;
            let failed_depsgraph = bpy::evaluated_depsgraph_get(py)?;
            let mut failed_evaluated = failed_owner.evaluated_mesh(access, &failed_depsgraph)?;
            assert_eq!(
                failed_evaluated.positions(access)?.len(),
                3,
                "failed-repair scenario starts with a three-vertex evaluation"
            );

            let post_mutation_error = failed_mesh
                .from_data(
                    access,
                    "evaluation-boundary-repair",
                    vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
                    vec![],
                    vec![vec![0, 1, 2], vec![0, 1, 2]],
                )
                .expect_err("Blender repair must report post-mutation partial state");
            assert!(matches!(
                post_mutation_error,
                BlError::PartialMutation {
                    operation: "populate mesh from data",
                    completed_steps: 3,
                    source,
                } if matches!(*source, BlError::ValueError(_))
            ), "post-mutation repair failure must report the completed partial mutation");
            assert!(matches!(
                failed_evaluated.positions(access),
                Err(BlError::ValueError(message)) if message.contains("owner was invalidated")
            ), "successful mesh replacement must invalidate held evaluation");
            assert!(matches!(
                failed_evaluated.close(access),
                Err(BlError::ValueError(message)) if message.contains("owner was invalidated")
            ), "closing invalidated evaluation must report its owner");
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone inside the bpy container"]
    fn from_data_reports_repaired_geometry_as_partial_and_keeps_receiver() -> BlResult<()> {
        use blr::IdExt;

        let (session, mesh) = setup()?;
        session.with_python(|access| {
            let py = access.raw_python();
            let meshes = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "meshes"))?;
            mesh.set_custom_property(access, "receiver_marker", "keep")?;
            let mesh_count_before = meshes.len()?;
            let receiver_pointer_before = common::rna_pointer(mesh.bind(py).as_any())?;

            let error = mesh
                .from_data(
                    access,
                    "repaired",
                    vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
                    vec![],
                    vec![vec![0, 1, 2], vec![0, 1, 2]],
                )
                .expect_err("Blender repair must not be reported as success");
            assert!(
                matches!(
                    error,
                    BlError::PartialMutation {
                        operation: "populate mesh from data",
                        completed_steps: 3,
                        source,
                    } if matches!(*source, BlError::ValueError(_))
                ),
                "repaired geometry must report partial mutation"
            );
            assert_eq!(meshes.len()?, mesh_count_before);
            assert!(
                mesh_is_present(&mesh, py)?,
                "repaired receiver must remain present"
            );
            assert_eq!(
                common::rna_pointer(mesh.bind(py).as_any())?,
                receiver_pointer_before,
                "malformed input must not replace the borrowed receiver"
            );
            assert_eq!(mesh_counts(&mesh, py)?, (3, 3, 1));
            assert_eq!(
                mesh.custom_property::<String>(access, "receiver_marker")?,
                Some("keep".to_owned())
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone inside the bpy container"]
    #[expect(
        clippy::too_many_lines,
        reason = "linear live-Blender scenario seeds custom state, replaces geometry, checks both"
    )]
    fn from_data_on_nonempty_receiver_replaces_geometry_and_preserves_custom_state() -> BlResult<()>
    {
        use blr::IdExt;

        let (session, mesh) = setup()?;
        session.with_python(|access| {
            let py = access.raw_python();
            mesh.from_data(
                access,
                "initial",
                vec![
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [1.0, 1.0, 0.0],
                    [0.0, 1.0, 0.0],
                ],
                vec![[0, 1], [1, 2], [2, 3], [3, 0]],
                vec![vec![0, 1, 2, 3]],
            )?;
            mesh.set_custom_property(access, "receiver_marker", "keep")?;
            let parent = link_mesh_object(py, &mesh, "MeshReceiverNonEmpty")?;
            let state_before = mesh_counts(&mesh, py)?;
            let positions_before = mesh_positions(&mesh, py)?;
            let users_before: i32 = mesh.bind(py).getattr(intern!(py, "users"))?.extract()?;
            let mesh_count_before = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "meshes"))?
                .len()?;
            let receiver_pointer_before = common::rna_pointer(mesh.bind(py).as_any())?;

            let oversized = 1e308_f64;
            assert!(
                oversized.is_finite(),
                "oversized test coordinate must be finite"
            );
            let error = mesh
                .from_data(
                    access,
                    "oversized-existing",
                    vec![[oversized, 0.0, 0.0]],
                    vec![],
                    vec![],
                )
                .expect_err("finite coordinates that overflow Blender f32 must be rejected");
            assert!(
                matches!(error, BlError::ValueError(message) if message.contains("f32")),
                "overflowing coordinate must be rejected before any Blender mutation"
            );
            assert_eq!(mesh_counts(&mesh, py)?, state_before);
            assert_eq!(mesh_positions(&mesh, py)?, positions_before);
            assert_eq!(
                mesh.bind(py)
                    .getattr(intern!(py, "users"))?
                    .extract::<i32>()?,
                users_before
            );
            assert_eq!(
                common::rna_pointer(mesh.bind(py).as_any())?,
                receiver_pointer_before
            );
            assert_eq!(
                common::rna_pointer(&parent.getattr(intern!(py, "data"))?)?,
                receiver_pointer_before,
                "prevalidation must not detach the existing parent"
            );
            assert_eq!(
                py.import(intern!(py, "bpy"))?
                    .getattr(intern!(py, "data"))?
                    .getattr(intern!(py, "meshes"))?
                    .len()?,
                mesh_count_before
            );
            assert_eq!(
                mesh.custom_property::<String>(access, "receiver_marker")?,
                Some("keep".to_owned())
            );

            let error = mesh
                .from_data(
                    access,
                    "invalid-existing",
                    vec![[0.0, 0.0, 0.0]],
                    vec![[0, 4]],
                    vec![],
                )
                .expect_err("knowable invalid input must be rejected before mutation");
            assert!(
                matches!(error, BlError::ValueError(message) if message.contains("edge 0")),
                "invalid existing geometry must be rejected before any Blender mutation"
            );
            assert_eq!(mesh_counts(&mesh, py)?, state_before);
            assert_eq!(
                common::rna_pointer(mesh.bind(py).as_any())?,
                receiver_pointer_before
            );
            assert_eq!(
                mesh.custom_property::<String>(access, "receiver_marker")?,
                Some("keep".to_owned())
            );
            assert_eq!(
                py.import(intern!(py, "bpy"))?
                    .getattr(intern!(py, "data"))?
                    .getattr(intern!(py, "meshes"))?
                    .len()?,
                mesh_count_before
            );
            assert!(
                mesh_is_present(&mesh, py)?,
                "invalid existing geometry must preserve the receiver"
            );

            let replacement_positions = vec![[10.0, 0.0, 0.0], [20.0, 0.0, 0.0], [10.0, 10.0, 0.0]];
            let returned = mesh.from_data(
                access,
                "replacement",
                replacement_positions.clone(),
                vec![[0, 1], [1, 2], [2, 0]],
                vec![vec![0, 1, 2]],
            )?;
            assert_eq!(
                common::rna_pointer(returned.bind(py).as_any())?,
                receiver_pointer_before,
                "replacement must return the borrowed receiver"
            );
            assert_eq!(
                common::rna_pointer(mesh.bind(py).as_any())?,
                receiver_pointer_before,
                "replacement must retain the borrowed receiver identity"
            );
            assert_eq!(mesh_counts(&mesh, py)?, (3, 3, 1));
            assert_eq!(mesh_positions(&mesh, py)?, replacement_positions);
            assert!(
                mesh_is_present(&mesh, py)?,
                "successful replacement must retain the receiver"
            );
            assert_eq!(
                mesh.bind(py)
                    .getattr(intern!(py, "users"))?
                    .extract::<i32>()?,
                users_before
            );
            assert_eq!(
                common::rna_pointer(&parent.getattr(intern!(py, "data"))?)?,
                receiver_pointer_before,
                "replacement must retain every parent object's data identity"
            );
            assert_eq!(
                mesh.custom_property::<String>(access, "receiver_marker")?,
                Some("keep".to_owned())
            );
            assert_eq!(
                py.import(intern!(py, "bpy"))?
                    .getattr(intern!(py, "data"))?
                    .getattr(intern!(py, "meshes"))?
                    .len()?,
                mesh_count_before
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone inside the bpy container"]
    #[expect(
        clippy::too_many_lines,
        reason = "linear live-Blender scenario builds a linked library before checking rejection"
    )]
    fn from_data_linked_receiver_rejects_library_override() -> BlResult<()> {
        use blr::raw::blr_sys::bpy::types::IDMethods;
        let session = BlenderSession::initialize()?;
        let project = BlendProject::empty(&session)?;
        let directory = tempfile::tempdir()?;
        let filepath = directory.path().join("mesh_receiver_linked.blend");
        let source = session.with_python(|access| {
            let py = access.raw_python();
            let source = new_mesh(py, "LinkedMesh")?;
            source.from_data(
                access,
                "source",
                vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
                vec![],
                vec![vec![0, 1, 2]],
            )?;
            assert!(
                source.bind(py).getattr(intern!(py, "library"))?.is_none(),
                "new local mesh must not have a Library"
            );
            assert!(source.is_editable(py)?, "new local mesh must be editable");
            source
                .bind(py)
                .setattr(intern!(py, "use_fake_user"), true)?;
            Ok(source)
        })?;
        project.save(&filepath)?;
        drop(source);

        // A fresh document makes the loaded mesh unambiguously library-linked rather than the
        // local source mesh that was just saved.
        let _current_project = BlendProject::empty(&session)?;
        let (linked, overridden) = session.with_python(|access| {
            let py = access.raw_python();
            let loader = PyModule::from_code(
                py,
                c"import bpy
def load_linked_mesh(path, name):
    with bpy.data.libraries.load(path, link=True, create_liboverrides=True) as (data_from, data_to):
        if name not in data_from.meshes:
            raise RuntimeError('linked mesh is absent from source file')
        data_to.meshes = [name]
    linked = next((mesh for mesh in bpy.data.meshes if mesh.name == name and mesh.library is not None), None)
    return linked, data_to.meshes[0]
",
                c"mesh_receiver_linked.py",
                c"mesh_receiver_linked",
            )?;
            loader
                .getattr(intern!(py, "load_linked_mesh"))?
                .call1((
                    filepath.to_str().ok_or_else(|| {
                        BlError::ValueError("temporary linked-mesh path is not UTF-8".to_owned())
                    })?,
                    "LinkedMesh",
                ))?
                .extract::<(Mesh, Mesh)>()
                .map_err(Into::into)
        })?;
        session.with_python(|access| {
            let py = access.raw_python();
            let linked_library = linked.bind(py).getattr(intern!(py, "library"))?;
            assert!(
                !linked_library.is_none(),
                "loaded mesh must retain its Library"
            );
            assert!(!linked.is_editable(py)?, "a directly linked mesh must not be editable");
            let state_before = mesh_counts(&linked, py)?;
            let mesh_count_before = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "meshes"))?
                .len()?;
            let receiver_pointer_before = common::rna_pointer(linked.bind(py).as_any())?;

            let error = linked
                .from_data(
                    access,
                    "linked-receiver",
                    vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
                    vec![],
                    vec![vec![0, 1, 2], vec![0, 1, 2]],
                )
                .expect_err("linked receiver mutation must not claim success");
            assert!(matches!(
                error,
                BlError::ValueError(message)
                    if message == "Mesh 'linked-receiver' is linked and not editable (ID.is_editable is false)"
            ), "linked receiver mutation must be rejected");
            assert!(mesh_is_present(&linked, py)?, "linked receiver must remain present");
            assert!(!linked.bind(py).getattr(intern!(py, "library"))?.is_none(), "linked receiver must retain its library");
            assert_eq!(
                common::rna_pointer(linked.bind(py).as_any())?,
                receiver_pointer_before,
                "linked rejection must not replace the receiver"
            );
            assert_eq!(mesh_counts(&linked, py)?, state_before);
            assert_eq!(
                py.import(intern!(py, "bpy"))?
                    .getattr(intern!(py, "data"))?
                    .getattr(intern!(py, "meshes"))?
                    .len()?,
                mesh_count_before
            );

            // Blender 5.3 no longer creates a Mesh override through ID.override_create. The
            // library loader's create_liboverrides path above created a real local override while
            // retaining the original linked Mesh for the receiver checks above.
            assert_eq!(
                common::rna_pointer(
                    &overridden
                        .bind(py)
                        .getattr(intern!(py, "override_library"))?
                        .getattr(intern!(py, "reference"))?
                )?,
                receiver_pointer_before,
                "created override must refer to the linked receiver"
            );
            assert!(
                overridden
                    .bind(py)
                    .getattr(intern!(py, "library"))?
                    .is_none(),
                "library override must be local"
            );
            assert!(
                !overridden
                    .bind(py)
                    .getattr(intern!(py, "override_library"))?
                    .is_none(),
                "library override must retain override metadata"
            );
            assert!(overridden.is_editable(py)?, "library override must be editable");
            let override_pointer_before = common::rna_pointer(overridden.bind(py).as_any())?;
            let override_state_before = mesh_counts(&overridden, py)?;
            let override_positions_before = mesh_positions(&overridden, py)?;
            let override_users_before: i32 = overridden
                .bind(py)
                .getattr(intern!(py, "users"))?
                .extract()?;
            let mesh_count_before_override = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "meshes"))?
                .len()?;
            let error = overridden
                .from_data(
                    access,
                    "override-receiver",
                    vec![[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 2.0, 0.0]],
                    vec![[0, 1], [1, 2], [2, 0]],
                    vec![vec![0, 1, 2]],
                )
                .expect_err("library override receiver must be rejected before mutation");
            assert!(matches!(
                error,
                BlError::ValueError(message) if message.contains("library override")
            ), "library override mutation must be rejected");
            assert_eq!(mesh_counts(&overridden, py)?, override_state_before);
            assert_eq!(
                mesh_positions(&overridden, py)?,
                override_positions_before,
                "library override rejection must not clear geometry"
            );
            assert_eq!(
                common::rna_pointer(overridden.bind(py).as_any())?,
                override_pointer_before,
                "library override rejection must retain its receiver"
            );
            assert!(mesh_is_present(&overridden, py)?, "override receiver must remain present");
            assert_eq!(
                overridden
                    .bind(py)
                    .getattr(intern!(py, "users"))?
                    .extract::<i32>()?,
                override_users_before
            );
            assert_eq!(
                py.import(intern!(py, "bpy"))?
                    .getattr(intern!(py, "data"))?
                    .getattr(intern!(py, "meshes"))?
                    .len()?,
                mesh_count_before_override
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone inside the bpy container"]
    fn from_data_rejects_shape_keys_without_state_delta() -> BlResult<()> {
        let (session, mesh) = setup()?;
        session.with_python(|access| {
            let py = access.raw_python();
            mesh.from_data(
                access,
                "shape-key-source",
                vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
                vec![],
                vec![vec![0, 1, 2]],
            )?;
            let parent: Object = link_mesh_object(py, &mesh, "MeshReceiverShapeKeys")?.extract()?;
            let _basis = parent.add_shape_key(access, "Basis", ShapeKeySource::BaseMesh)?;
            let key = parent.add_shape_key(access, "Key", ShapeKeySource::BaseMesh)?;
            let key_data = key.bind(py).getattr(intern!(py, "data"))?;
            key_data
                .get_item(0)?
                .setattr(intern!(py, "co"), (2.0, 0.0, 0.0))?;

            let state_before = mesh_counts(&mesh, py)?;
            let positions_before = mesh_positions(&mesh, py)?;
            let shape_keys = mesh.bind(py).getattr(intern!(py, "shape_keys"))?;
            assert!(
                !shape_keys.is_none(),
                "shape-key receiver must expose shape keys"
            );
            let shape_keys_pointer_before = common::rna_pointer(&shape_keys)?;
            let shape_key_names_before: Vec<String> = shape_keys
                .getattr(intern!(py, "key_blocks"))?
                .try_iter()?
                .map(|key| Ok(key?.getattr(intern!(py, "name"))?.extract()?))
                .collect::<BlResult<_>>()?;
            let users_before: i32 = mesh.bind(py).getattr(intern!(py, "users"))?.extract()?;
            let mesh_count_before = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "meshes"))?
                .len()?;

            let error = mesh
                .from_data(
                    access,
                    "shape-key-receiver",
                    vec![
                        [10.0, 0.0, 0.0],
                        [20.0, 0.0, 0.0],
                        [10.0, 10.0, 0.0],
                        [10.0, 0.0, 1.0],
                    ],
                    vec![[0, 1], [1, 2], [2, 0], [0, 3]],
                    vec![vec![0, 1, 2]],
                )
                .expect_err("shape-key receiver must be rejected before mutation");
            assert!(
                matches!(
                    error,
                    BlError::ValueError(message) if message.contains("shape-key")
                ),
                "shape-key receiver mutation must be rejected"
            );
            assert_eq!(mesh_counts(&mesh, py)?, state_before);
            assert_eq!(mesh_positions(&mesh, py)?, positions_before);
            let shape_keys_after = mesh.bind(py).getattr(intern!(py, "shape_keys"))?;
            assert_eq!(
                common::rna_pointer(&shape_keys_after)?,
                shape_keys_pointer_before
            );
            let shape_key_names_after: Vec<String> = shape_keys_after
                .getattr(intern!(py, "key_blocks"))?
                .try_iter()?
                .map(|key| Ok(key?.getattr(intern!(py, "name"))?.extract()?))
                .collect::<BlResult<_>>()?;
            assert_eq!(shape_key_names_after, shape_key_names_before);
            assert_eq!(
                mesh.bind(py)
                    .getattr(intern!(py, "users"))?
                    .extract::<i32>()?,
                users_before
            );
            assert!(
                mesh_is_present(&mesh, py)?,
                "shape-key rejection must preserve the receiver"
            );
            assert_eq!(
                py.import(intern!(py, "bpy"))?
                    .getattr(intern!(py, "data"))?
                    .getattr(intern!(py, "meshes"))?
                    .len()?,
                mesh_count_before
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone inside the bpy container"]
    fn from_data_rejects_mesh_animation_without_state_delta() -> BlResult<()> {
        let (session, mesh) = setup()?;
        session.with_python(|access| {
            let py = access.raw_python();
            mesh.from_data(
                access,
                "animation-source",
                vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
                vec![],
                vec![vec![0, 1, 2]],
            )?;
            let animation_data = mesh
                .bind(py)
                .call_method0(intern!(py, "animation_data_create"))?;
            let action = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "actions"))?
                .call_method1(intern!(py, "new"), ("MeshReceiverAction",))?;
            animation_data.setattr(intern!(py, "action"), &action)?;
            let animation_data_pointer_before = common::rna_pointer(&animation_data)?;
            let action_pointer_before = common::rna_pointer(&action)?;
            let state_before = mesh_counts(&mesh, py)?;
            let positions_before = mesh_positions(&mesh, py)?;
            let users_before: i32 = mesh.bind(py).getattr(intern!(py, "users"))?.extract()?;
            let mesh_count_before = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "meshes"))?
                .len()?;

            let error = mesh
                .from_data(
                    access,
                    "animation-receiver",
                    vec![[10.0, 0.0, 0.0], [20.0, 0.0, 0.0], [10.0, 10.0, 0.0]],
                    vec![[0, 1], [1, 2], [2, 0]],
                    vec![vec![0, 1, 2]],
                )
                .expect_err("mesh-animation receiver must be rejected before mutation");
            assert!(
                matches!(
                    error,
                    BlError::ValueError(message) if message.contains("animation")
                ),
                "animated receiver mutation must be rejected"
            );
            assert_eq!(mesh_counts(&mesh, py)?, state_before);
            assert_eq!(mesh_positions(&mesh, py)?, positions_before);
            let animation_data_after = mesh.bind(py).getattr(intern!(py, "animation_data"))?;
            assert_eq!(
                common::rna_pointer(&animation_data_after)?,
                animation_data_pointer_before
            );
            let action_after = animation_data_after.getattr(intern!(py, "action"))?;
            assert_eq!(common::rna_pointer(&action_after)?, action_pointer_before);
            assert_eq!(
                mesh.bind(py)
                    .getattr(intern!(py, "users"))?
                    .extract::<i32>()?,
                users_before
            );
            assert!(
                mesh_is_present(&mesh, py)?,
                "animation rejection must preserve the receiver"
            );
            assert_eq!(
                py.import(intern!(py, "bpy"))?
                    .getattr(intern!(py, "data"))?
                    .getattr(intern!(py, "meshes"))?
                    .len()?,
                mesh_count_before
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone inside the bpy container"]
    fn from_data_shared_receiver_is_retained_without_cleanup() -> BlResult<()> {
        let (session, mesh) = setup()?;
        session.with_python(|access| {
            let py = access.raw_python();
            let mesh_count_before = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "meshes"))?
                .len()?;
            // Two scene objects link the same receiver datablock. A borrowed receiver must remain
            // usable after repair, and this mutator must not perform any cleanup of it.
            let first = link_mesh_object(py, &mesh, "MeshReceiverA")?;
            let second = link_mesh_object(py, &mesh, "MeshReceiverB")?;
            let users_before: i32 = mesh.bind(py).getattr(intern!(py, "users"))?.extract()?;
            let receiver_pointer_before = common::rna_pointer(mesh.bind(py).as_any())?;
            assert!(users_before >= 2, "shared receiver must have two users");
            // This mutator intentionally performs no cleanup or datablock deletion. The shared
            // receiver remains caller-owned even when Blender repairs malformed geometry.

            let error = mesh
                .from_data(
                    access,
                    "shared-repair-no-cleanup",
                    vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
                    vec![],
                    vec![vec![0, 1, 2], vec![0, 1, 2]],
                )
                .expect_err("repaired shared geometry must be partial");
            assert!(
                matches!(
                    error,
                    BlError::PartialMutation {
                        operation: "populate mesh from data",
                        completed_steps: 3,
                        source,
                    } if matches!(*source, BlError::ValueError(_))
                ),
                "shared receiver repair must report partial mutation"
            );
            assert!(
                mesh_is_present(&mesh, py)?,
                "shared receiver must remain present"
            );
            assert_eq!(
                common::rna_pointer(mesh.bind(py).as_any())?,
                receiver_pointer_before,
                "repair must not replace the shared receiver"
            );
            assert_eq!(
                py.import(intern!(py, "bpy"))?
                    .getattr(intern!(py, "data"))?
                    .getattr(intern!(py, "meshes"))?
                    .len()?,
                mesh_count_before
            );
            assert_eq!(
                mesh.bind(py)
                    .getattr(intern!(py, "users"))?
                    .extract::<i32>()?,
                users_before
            );
            assert_eq!(
                common::rna_pointer(&first.getattr(intern!(py, "data"))?)?,
                receiver_pointer_before
            );
            assert_eq!(
                common::rna_pointer(&second.getattr(intern!(py, "data"))?)?,
                receiver_pointer_before
            );
            assert_eq!(mesh_counts(&mesh, py)?, (3, 3, 1));
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone inside the bpy container"]
    fn from_data_borrowed_receiver_remains_usable_after_success() -> BlResult<()> {
        let (session, mesh) = setup()?;
        session.with_python(|access| {
            let py = access.raw_python();
            let receiver_pointer = common::rna_pointer(mesh.bind(py).as_any())?;
            let returned = mesh.from_data(
                access,
                "valid",
                vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
                vec![],
                vec![vec![0, 1, 2]],
            )?;
            assert_eq!(
                common::rna_pointer(returned.bind(py).as_any())?,
                receiver_pointer,
                "successful mutation must return the same receiver"
            );
            assert_eq!(mesh_counts(&mesh, py)?, (3, 3, 1));
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone inside the bpy container"]
    fn set_geometry_preflight_preserves_evaluation_and_success_invalidates_it() -> BlResult<()> {
        let (session, mesh) = setup()?;
        session.with_python(|access| {
            let py = access.raw_python();
            mesh.from_data(
                access,
                "replace-geometry-initial",
                vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
                vec![],
                vec![vec![0, 1, 2]],
            )?;
            let owner: Object = link_mesh_object(py, &mesh, "ReplaceGeometryOwner")?.extract()?;
            let depsgraph = bpy::evaluated_depsgraph_get(py)?;
            let mut evaluated = owner.evaluated_mesh(access, &depsgraph)?;
            assert_eq!(
                evaluated.positions(access)?.len(),
                3,
                "seeded triangle has three vertices"
            );

            let vertices = [[3.0, 0.0, 0.0]];
            let invalid_edges = [[0, 1]];
            let preflight_error = mesh
                .set_geometry(access, &vertices, &invalid_edges, &[])
                .expect_err("invalid borrowed geometry must fail before receiver mutation");
            assert!(
                matches!(
                    preflight_error,
                    BlError::ValueError(message) if message.contains("edge 0")
                ),
                "invalid borrowed edges must fail before replacement"
            );
            assert_eq!(
                evaluated.positions(access)?.len(),
                3,
                "rejecting invalid borrowed geometry must preserve the held evaluation"
            );

            let replacement_vertices = [[2.0, 0.0, 0.0], [3.0, 0.0, 0.0], [2.0, 1.0, 0.0]];
            let replacement_faces = [vec![0, 1, 2]];
            mesh.set_geometry(access, &replacement_vertices, &[], &replacement_faces)?;
            assert_eq!(
                mesh_counts(&mesh, py)?,
                (3, 3, 1),
                "replacement topology should contain three vertices, three edges, and one face"
            );
            assert_eq!(
                mesh_positions(&mesh, py)?,
                replacement_vertices,
                "replacement mesh positions should match the supplied vertices"
            );
            assert!(
                matches!(
                    evaluated.positions(access),
                    Err(BlError::ValueError(message)) if message.contains("owner was invalidated")
                ),
                "successful replacement must invalidate held evaluation"
            );
            assert!(
                matches!(
                    evaluated.close(access),
                    Err(BlError::ValueError(message)) if message.contains("owner was invalidated")
                ),
                "closing invalidated evaluation must report its owner"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone inside the bpy container"]
    fn set_geometry_borrows_inputs_and_uses_receiver_name_in_diagnostics() -> BlResult<()> {
        let (session, mesh) = setup()?;
        session.with_python(|access| {
            let py = access.raw_python();
            mesh.bind(py)
                .setattr(intern!(py, "name"), "BorrowedGeometryActualName")?;
            let receiver_pointer = common::rna_pointer(mesh.bind(py).as_any())?;
            let vertices = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
            let edges = vec![[0, 1], [1, 2], [2, 0]];
            let faces = vec![vec![0, 1, 2]];

            mesh.set_geometry(access, &vertices, &edges, &faces)?;
            assert_eq!(vertices, [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
            assert_eq!(edges, [[0, 1], [1, 2], [2, 0]]);
            assert_eq!(faces, [vec![0, 1, 2]]);
            assert_eq!(mesh_positions(&mesh, py)?, vertices);
            assert_eq!(
                common::rna_pointer(mesh.bind(py).as_any())?,
                receiver_pointer,
                "borrowed replacement must preserve receiver identity"
            );

            let malformed_faces = [vec![0, 1, 2], vec![0, 1, 2]];
            let error = mesh
                .set_geometry(access, &vertices, &[], &malformed_faces)
                .expect_err("Blender repair must report partial mutation");
            assert!(matches!(
                error,
                BlError::PartialMutation {
                    operation: "populate mesh from data",
                    completed_steps: 3,
                    source,
                } if matches!(&*source, BlError::ValueError(message) if message.contains("Mesh 'BorrowedGeometryActualName'"))
            ), "repair failure must identify the borrowed receiver");
            assert_eq!(
                common::rna_pointer(mesh.bind(py).as_any())?,
                receiver_pointer,
                "a repair must retain the borrowed receiver"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone inside the bpy container"]
    fn set_edit_mode_restores_context_and_does_not_activate_an_unlinked_parent() -> BlResult<()> {
        use blr::raw::blr_sys::bpy::types::ViewLayerMethods;

        let (session, mesh) = setup()?;
        session.with_python(|access| {
            let py = access.raw_python();
            let parent: Object = link_mesh_object(py, &mesh, "MeshEditParent")?.extract()?;
            let other = Object::try_new_mesh(access, [3.0, 0.0, 0.0], [0.0; 3])?;
            for selected in bpy::context_manifest::selected_objects(py)? {
                select_object(py, &selected, false)?;
            }
            select_object(py, &parent, true)?;
            select_object(py, &other, true)?;
            let view_layer = bpy::context::view_layer(py)?.ok_or_else(|| {
                BlError::ValueError("test requires an active view layer".to_owned())
            })?;
            view_layer
                .objects(py)?
                .bind(py)
                .setattr(intern!(py, "active"), other.bind(py))?;
            let before = context_snapshot(py)?;

            mesh.set_edit_mode(access)?;
            let isolated = context_snapshot(py)?;
            assert_eq!(
                isolated.selected,
                HashSet::from([common::rna_pointer(parent.bind(py).as_any())?]),
                "edit-mode entry must select only the visible parent"
            );
            assert_eq!(
                isolated.active,
                Some(common::rna_pointer(parent.bind(py).as_any())?),
                "edit-mode entry must activate the visible parent"
            );
            parent.set_mode(access, Object_mode::Object)?;
            assert_eq!(
                context_snapshot(py)?,
                before,
                "leaving edit mode must restore the prior context"
            );

            let orphan_mesh = new_mesh(py, "UnlinkedMeshEditParent")?;
            let _orphan = unlinked_mesh_object(py, &orphan_mesh, "UnlinkedMeshEditObject")?;
            let before_failure = context_snapshot(py)?;
            let failure = orphan_mesh
                .set_edit_mode(access)
                .expect_err("an unlinked parent cannot enter edit mode");
            assert!(
                matches!(&failure, BlError::ValueError(message) if message.contains("no current-view-layer-visible parent")),
                "unlinked mesh should report missing visible parent: {failure:?}"
            );
            assert_eq!(
                context_snapshot(py)?,
                before_failure,
                "failed edit-mode entry must leave the prior context unchanged"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn shared_mesh_edit_mode_prefers_the_current_view_layer_parent() -> BlResult<()> {
        let (session, mesh) = setup()?;
        session.with_python(|access| {
            let py = access.raw_python();
            // Create the unlinked user first so bpy.data.objects order would select it under the
            // old implementation. The linked user is the only suitable current-view-layer
            // receiver.
            let unlinked = unlinked_mesh_object(py, &mesh, "SharedMeshUnlinkedParent")?;
            let linked = link_mesh_object_via_collection(access, &mesh, "SharedMeshLinkedParent")?;

            mesh.set_edit_mode(access)?;
            let linked_mode: String = linked.bind(py).getattr(intern!(py, "mode"))?.extract()?;
            let unlinked_mode: String =
                unlinked.bind(py).getattr(intern!(py, "mode"))?.extract()?;
            assert_eq!(
                linked_mode, "EDIT",
                "shared mesh must enter mode through its visible parent"
            );
            assert_eq!(
                unlinked_mode, "OBJECT",
                "an unlinked shared-mesh parent must not be activated"
            );
            linked.set_mode(access, Object_mode::Object)?;
            Ok(())
        })
    }
}
