//! Live regressions for the owned `ObjectExt::mesh_snapshot` wrapper.
//!
//! Run one test per process in the Blender container. Host `--no-run` verifies compilation only.

#[cfg(test)]
mod tests {
    use blr::prelude::{
        BlendProject, BlenderSession, Modifier_type, Object, ObjectExt, PrimitiveUvs, PyObjectBase,
        SessionAccess, bpy,
    };
    use blr::{
        BlError, BlResult, MeshCoordinateSpace, MeshSnapshotNormals, MeshSnapshotOptions,
        MeshSnapshotSource,
    };
    use pyo3::prelude::PyAnyMethods;
    use pyo3::types::PyDict;
    use pyo3::{Python, intern};

    fn cube(access: SessionAccess<'_, '_>) -> Object {
        use blr::prelude::ObjectPrimitivesExt;

        Object::try_new_mesh_primitive_cube(
            access,
            2.0,
            PrimitiveUvs::Generate,
            [0.0; 3],
            [0.0; 3],
            [1.0; 3],
        )
        .expect("cube")
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    #[expect(
        clippy::too_many_lines,
        reason = "linear live-Blender scenario reads clearest as one sequence"
    )]
    fn snapshots_select_original_or_evaluated_and_transform_world_geometry() {
        Python::initialize();
        Python::attach(|py| {
            use blr::prelude::{ModifierExt, SubsurfModifierMethods};

            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let object = cube(access);
            let modifier = object
                .add_modifier(access, Modifier_type::Subsurf)
                .expect("subdivision modifier");
            modifier
                .as_subsurf(access)
                .expect("subdivision modifier type")
                .set_levels(py, 1)
                .expect("subdivision level");
            object
                .bind(py)
                .setattr(intern!(py, "location"), [10.0_f32, -3.0, 5.0])
                .expect("location");
            object
                .bind(py)
                .setattr(intern!(py, "scale"), [-2.0_f32, 3.0, 4.0])
                .expect("reflected nonuniform scale");
            let depsgraph = bpy::evaluated_depsgraph_get(py).expect("depsgraph");

            let original = object
                .mesh_snapshot(
                    access,
                    MeshSnapshotSource::Original,
                    MeshCoordinateSpace::Local,
                    &MeshSnapshotOptions::default(),
                )
                .expect("original local snapshot");
            assert_eq!(original.positions.len(), 8);
            assert!(
                !original.mirrored,
                "original local snapshot is not mirrored"
            );

            let evaluated = object
                .mesh_snapshot(
                    access,
                    MeshSnapshotSource::Evaluated(&depsgraph),
                    MeshCoordinateSpace::Local,
                    &MeshSnapshotOptions::default(),
                )
                .expect("evaluated local snapshot");
            assert!(
                evaluated.positions.len() > original.positions.len(),
                "evaluated subdivision snapshot has more positions than the original"
            );
            assert!(
                !evaluated.mirrored,
                "evaluated local snapshot is not mirrored"
            );
            assert!(
                evaluated
                    .positions
                    .iter()
                    .flatten()
                    .all(|value| value.abs() < 1.0),
                "evaluated local positions stay within the original cube bounds"
            );

            let world = object
                .mesh_snapshot(
                    access,
                    MeshSnapshotSource::Evaluated(&depsgraph),
                    MeshCoordinateSpace::World,
                    &MeshSnapshotOptions::default(),
                )
                .expect("evaluated world snapshot");
            assert_eq!(world.space, MeshCoordinateSpace::World);
            assert!(
                world.mirrored,
                "negative determinant must report reflection"
            );
            #[expect(
                clippy::cast_possible_truncation,
                reason = "expected cube coordinates are small and finite; f32 is the snapshot type"
            )]
            for (local, world) in evaluated.positions.iter().zip(&world.positions) {
                assert!(
                    (world[0] - (-2.0 * f64::from(local[0]) + 10.0) as f32).abs() < 1e-4,
                    "world x coordinate applies reflected scale and translation"
                );
                assert!(
                    (world[1] - (3.0 * f64::from(local[1]) - 3.0) as f32).abs() < 1e-4,
                    "world y coordinate applies scale and translation"
                );
                assert!(
                    (world[2] - (4.0 * f64::from(local[2]) + 5.0) as f32).abs() < 1e-4,
                    "world z coordinate applies scale and translation"
                );
            }

            object
                .bind(py)
                .setattr(intern!(py, "scale"), [0.0_f32, 1.0, 1.0])
                .expect("singular scale");
            let error = object
                .mesh_snapshot(
                    access,
                    MeshSnapshotSource::Original,
                    MeshCoordinateSpace::World,
                    &MeshSnapshotOptions::default(),
                )
                .expect_err("singular world transform must be rejected");
            assert!(
                matches!(&error, BlError::ValueError(message) if message.contains("singular")),
                "singular world transform should report ValueError: {error:?}"
            );
        });
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn original_world_snapshot_refreshes_constraints_and_rejects_edit_mode() -> BlResult<()> {
        Python::initialize();
        Python::try_attach(|py| -> BlResult<()> {
            use pyo3::prelude::PyDictMethods;

            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let object = cube(access);
            let target = Object::try_new_empty(access, [2.0, 4.0, 6.0], [0.0; 3])?;
            let constraint = object
                .bind(py)
                .getattr(intern!(py, "constraints"))?
                .call_method1(intern!(py, "new"), ("COPY_LOCATION",))?;
            constraint.setattr(intern!(py, "target"), target.bind(py))?;

            let view_layer = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "context"))?
                .getattr(intern!(py, "view_layer"))?;
            view_layer.call_method0(intern!(py, "update"))?;
            // Leave the dependency graph stale deliberately. Original World must synchronize
            // before obtaining the evaluated transform used with the original mesh.
            target
                .bind(py)
                .setattr(intern!(py, "location"), [8.0_f32, 10.0, 12.0])?;

            let snapshot = object.mesh_snapshot(
                access,
                MeshSnapshotSource::Original,
                MeshCoordinateSpace::World,
                &MeshSnapshotOptions::default(),
            )?;
            assert_eq!(snapshot.positions.len(), 8, "original world cube has eight positions");
            assert!(
                snapshot.positions.iter().any(|position| {
                    (position[0] - 7.0).abs() < 1e-5
                        && (position[1] - 9.0).abs() < 1e-5
                        && (position[2] - 11.0).abs() < 1e-5
                }),
                "original world snapshot should use the refreshed constraint target at [7, 9, 11]",
            );

            let bpy = py.import(intern!(py, "bpy"))?;
            view_layer
                .getattr(intern!(py, "objects"))?
                .setattr(intern!(py, "active"), object.bind(py))?;
            object
                .bind(py)
                .call_method1(intern!(py, "select_set"), (true,))?;
            let mode_kwargs = PyDict::new(py);
            mode_kwargs.set_item(intern!(py, "mode"), "EDIT")?;
            bpy.getattr(intern!(py, "ops"))?
                .getattr(intern!(py, "object"))?
                .call_method(intern!(py, "mode_set"), (), Some(&mode_kwargs))?;
            let edit_mode = object.mesh_snapshot(
                access,
                MeshSnapshotSource::Original,
                MeshCoordinateSpace::World,
                &MeshSnapshotOptions::default(),
            );
            assert!(
                matches!(edit_mode, Err(BlError::ValueError(message)) if message.contains("Edit Mode")),
                "original world snapshot rejects edit mode"
            );
            assert_eq!(
                bpy.getattr(intern!(py, "context"))?
                    .getattr(intern!(py, "mode"))?
                    .extract::<String>()?,
                "EDIT_MESH"
            );
            Ok(())
        })
        .expect("live Blender interpreter should attach")
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn owned_snapshot_survives_temporary_cleanup_and_document_replacement() -> BlResult<()> {
        Python::initialize();
        Python::try_attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let object = cube(access);
            let depsgraph = bpy::evaluated_depsgraph_get(py)?;
            let snapshot = object.mesh_snapshot(
                access,
                MeshSnapshotSource::Evaluated(&depsgraph),
                MeshCoordinateSpace::Local,
                &MeshSnapshotOptions::default().with_normals(MeshSnapshotNormals::Both),
            )?;
            assert_eq!(
                snapshot.positions.len(),
                8,
                "owned snapshot retains eight positions"
            );
            assert_eq!(
                snapshot.vertex_normals.as_ref().map(Vec::len),
                Some(8),
                "owned snapshot retains eight vertex normals"
            );
            assert_eq!(
                snapshot.corner_normals.as_ref().map(Vec::len),
                Some(24),
                "owned snapshot retains twenty-four corner normals"
            );

            let positions = snapshot.positions.clone();
            let _replacement = BlendProject::empty(&session)?;
            assert_eq!(
                snapshot.positions, positions,
                "owned positions survive document replacement"
            );
            assert_eq!(
                snapshot.triangles.len(),
                12,
                "owned snapshot retains twelve triangles"
            );
            Ok(())
        })
        .expect("live Blender interpreter should attach")
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn evaluated_attribute_failure_cleans_temporary_for_next_snapshot() -> BlResult<()> {
        Python::initialize();
        Python::try_attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let object = cube(access);
            let depsgraph = bpy::evaluated_depsgraph_get(py)?;
            let missing = object.mesh_snapshot(
                access,
                MeshSnapshotSource::Evaluated(&depsgraph),
                MeshCoordinateSpace::Local,
                &MeshSnapshotOptions::default().with_attributes(["missing_attribute"]),
            );
            assert!(
                matches!(missing, Err(BlError::ValueError(message)) if message.contains("not found")),
                "missing attribute reports a value error"
            );

            let recovered = object.mesh_snapshot(
                access,
                MeshSnapshotSource::Evaluated(&depsgraph),
                MeshCoordinateSpace::Local,
                &MeshSnapshotOptions::default(),
            )?;
            assert_eq!(recovered.positions.len(), 8, "next snapshot succeeds after attribute failure");
            Ok(())
        })
        .expect("live Blender interpreter should attach")
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn invalid_options_do_not_synchronize_or_invalidate_an_existing_temporary() -> BlResult<()> {
        Python::initialize();
        Python::try_attach(|py| -> BlResult<()> {
            use blr::prelude::MeshGeometryExt;

            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let object = cube(access);
            let depsgraph = bpy::evaluated_depsgraph_get(py)?;
            let mut held = object.evaluated_mesh(access, &depsgraph)?;

            let invalid = object.mesh_snapshot(
                access,
                MeshSnapshotSource::Evaluated(&depsgraph),
                MeshCoordinateSpace::Local,
                &MeshSnapshotOptions::default()
                    .with_attributes(["same", "same"]),
            );
            assert!(
                matches!(invalid, Err(BlError::ValueError(message)) if message.contains("duplicate")),
                "duplicate attributes report a value error"
            );
            assert_eq!(held.positions(access)?.len(), 8, "held evaluated mesh remains reserved");
            held.close(access)?;
            Ok(())
        })
        .expect("live Blender interpreter should attach")
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn invalid_original_world_source_preserves_evaluated_mesh_reservation() -> BlResult<()> {
        Python::initialize();
        Python::try_attach(|py| -> BlResult<()> {
            use blr::prelude::MeshGeometryExt;

            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let mesh = cube(access);
            let non_mesh = Object::try_new_empty(access, [1.0, 2.0, 3.0], [0.0; 3])?;
            let depsgraph = bpy::evaluated_depsgraph_get(py)?;
            let mut held = mesh.evaluated_mesh(access, &depsgraph)?;
            let context = py.import(intern!(py, "bpy"))?.getattr(intern!(py, "context"))?;
            let view_layer = context.getattr(intern!(py, "view_layer"))?;
            let active_before = view_layer.getattr(intern!(py, "objects"))?
                .getattr(intern!(py, "active"))?;
            let mode_before = context.getattr(intern!(py, "mode"))?.extract::<String>()?;

            let invalid = non_mesh.mesh_snapshot(
                access,
                MeshSnapshotSource::Original,
                MeshCoordinateSpace::World,
                &MeshSnapshotOptions::default(),
            );
            assert!(
                matches!(invalid, Err(BlError::ValueError(message)) if message.contains("mesh object")),
                "original world snapshot rejects non-mesh objects"
            );
            assert_eq!(held.positions(access)?.len(), 8);
            assert!(
                active_before.is(view_layer.getattr(intern!(py, "objects"))?
                    .getattr(intern!(py, "active"))?),
                "invalid snapshot preserves the active object"
            );
            assert_eq!(
                context.getattr(intern!(py, "mode"))?.extract::<String>()?,
                mode_before,
                "invalid snapshot preserves the interaction mode"
            );
            held.close(access)?;

            let valid = mesh.mesh_snapshot(
                access,
                MeshSnapshotSource::Original,
                MeshCoordinateSpace::World,
                &MeshSnapshotOptions::default(),
            )?;
            assert_eq!(valid.positions.len(), 8, "valid snapshot succeeds after invalid source");
            Ok(())
        })
        .expect("live Blender interpreter should attach")
    }
}
