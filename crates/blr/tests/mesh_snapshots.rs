//! Live coverage for owned local mesh snapshots; run each ignored case in a fresh Blender process.

#[cfg(test)]
mod tests {
    use blr::Mesh;
    use blr::prelude::{
        Attribute_domain, BlendProject, BlenderSession, DataLayers, MeshAttributeExt,
        MeshGeometryExt, Modifier_type, ModifierExt, Object, ObjectExt, PyObjectBase,
        SubsurfModifierMethods, bpy,
    };
    use blr::types::objects::MeshSnapshotSource;
    use blr::types::objects::mesh_attributes::{MeshAttributeData, MeshAttributeSnapshot};
    use blr::types::objects::mesh_geometry::{
        MeshCoordinateSpace, MeshPolygonRange, MeshSnapshotNormals, MeshSnapshotOptions,
    };
    use pyo3::intern;
    use pyo3::prelude::Python;
    use pyo3::types::PyAnyMethods;

    #[test]
    #[ignore = "requires a live bpy interpreter; run through scripts/run_live_tests.sh"]
    #[expect(
        clippy::too_many_lines,
        reason = "linear live-Blender snapshot scenario reads clearest as one sequence"
    )]
    #[allow(
        clippy::float_cmp,
        reason = "corner normals of differently oriented faces must not be bitwise equal"
    )]
    fn snapshots_copy_topology_normals_attributes_and_evaluated_geometry() {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");

            let empty_object =
                Object::try_new_mesh(access, [0.0; 3], [0.0; 3]).expect("empty object");
            let empty_mesh: Mesh = empty_object
                .bind(py)
                .getattr(intern!(py, "data"))
                .expect("empty data")
                .extract()
                .expect("empty mesh");
            let empty = empty_mesh
                .snapshot(access, &MeshSnapshotOptions::default())
                .expect("empty snapshot");
            assert_eq!(empty.positions.as_slice(), &[] as &[[f32; 3]]);
            assert_eq!(empty.edges.as_slice(), &[] as &[[u32; 2]]);
            assert_eq!(empty.triangles.as_slice(), &[] as &[[u32; 3]]);
            assert_eq!(
                empty.polygon_loop_ranges.as_slice(),
                &[] as &[MeshPolygonRange]
            );
            assert!(
                empty.vertex_normals.is_none(),
                "empty snapshot omits vertex normals"
            );
            assert!(
                empty.corner_normals.is_none(),
                "empty snapshot omits corner normals"
            );

            let object = Object::try_new_mesh(access, [0.0; 3], [0.0; 3]).expect("mesh object");
            let mesh: Mesh = object
                .bind(py)
                .getattr(intern!(py, "data"))
                .expect("object data")
                .extract()
                .expect("mesh data");
            let vertices = [
                [0.0_f32, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [0.0, 1.0, 1.0],
            ];
            mesh.bind(py)
                .call_method1(
                    intern!(py, "from_pydata"),
                    (
                        vertices.to_vec(),
                        Vec::<[u32; 2]>::new(),
                        vec![vec![0_u32, 1, 2], vec![0, 3, 4, 1]],
                    ),
                )
                .expect("build triangle and quad");
            mesh.bind(py)
                .call_method0(intern!(py, "update"))
                .expect("update mesh");
            mesh.set_float_attribute(
                access,
                "snapshot_marker",
                Attribute_domain::Point,
                &[0.0, 0.25, 0.5, 0.75, 1.0],
            )
            .expect("set marker attribute");

            let local = mesh
                .snapshot(access, &MeshSnapshotOptions::default())
                .expect("default snapshot");
            assert_eq!(local.space, MeshCoordinateSpace::Local);
            assert!(!local.mirrored, "local snapshot is not mirrored");
            assert_eq!(local.positions, vertices);
            assert_eq!(local.edges.len(), 6);
            assert_eq!(local.loop_vertices.len(), 7);
            assert_eq!(local.loop_edges.len(), 7);
            assert_eq!(local.triangles.len(), 3);
            assert_eq!(local.triangle_loops.len(), 3);
            assert_eq!(local.triangle_polygons.len(), 3);
            assert_eq!(local.polygon_loop_ranges.len(), 2);
            assert_eq!(local.polygon_loop_ranges[0].start, 0);
            assert_eq!(local.polygon_loop_ranges[0].len, 3);
            assert_eq!(local.polygon_loop_ranges[1].start, 3);
            assert_eq!(local.polygon_loop_ranges[1].len, 4);
            assert_eq!(local.attributes.as_slice(), &[] as &[MeshAttributeSnapshot]);

            // Compare all triangle indices to Blender's native loop-triangle records.
            let bound = mesh.bind(py);
            bound
                .call_method0(intern!(py, "calc_loop_triangles"))
                .expect("calculate native triangles");
            let native = bound
                .getattr(intern!(py, "loop_triangles"))
                .expect("loop triangles");
            let mut expected_vertices = Vec::new();
            let mut expected_loops = Vec::new();
            let mut expected_polygons = Vec::new();
            for triangle in native.try_iter().expect("iterate triangles") {
                let triangle = triangle.expect("native triangle");
                expected_vertices.push(
                    triangle
                        .getattr(intern!(py, "vertices"))
                        .expect("triangle vertices")
                        .extract::<[u32; 3]>()
                        .expect("vertex triple"),
                );
                expected_loops.push(
                    triangle
                        .getattr(intern!(py, "loops"))
                        .expect("triangle loops")
                        .extract::<[u32; 3]>()
                        .expect("loop triple"),
                );
                expected_polygons.push(
                    triangle
                        .getattr(intern!(py, "polygon_index"))
                        .expect("triangle polygon")
                        .extract::<u32>()
                        .expect("polygon index"),
                );
            }
            assert_eq!(local.triangles, expected_vertices);
            assert_eq!(local.triangle_loops, expected_loops);
            assert_eq!(local.triangle_polygons, expected_polygons);

            let options = MeshSnapshotOptions::default()
                .with_normals(MeshSnapshotNormals::Both)
                .with_attributes(["snapshot_marker"]);
            let detailed = mesh.snapshot(access, &options).expect("detailed snapshot");
            assert_eq!(
                detailed
                    .vertex_normals
                    .as_ref()
                    .expect("detailed vertex normals")
                    .len(),
                5
            );
            let corner_normals = detailed
                .corner_normals
                .as_ref()
                .expect("detailed corner normals");
            assert_eq!(corner_normals.len(), 7);
            assert_ne!(corner_normals[0], corner_normals[3]);
            assert_eq!(detailed.attributes.len(), 1);
            assert_eq!(detailed.attributes[0].info.name, "snapshot_marker");
            assert!(
                matches!(
                    &detailed.attributes[0].data,
                    MeshAttributeData::Float(values) if values == &[0.0, 0.25, 0.5, 0.75, 1.0]
                ),
                "snapshot marker values are preserved"
            );

            let attribute_collection = bound
                .getattr(intern!(py, "attributes"))
                .expect("attribute collection");
            let unsupported_attribute = attribute_collection
                .call_method1(
                    intern!(py, "new"),
                    ("unsupported_snapshot", "STRING", "POINT"),
                )
                .expect("create unsupported metadata type");
            let default_with_unsupported = mesh
                .snapshot(access, &MeshSnapshotOptions::default())
                .expect("default snapshot ignores unrequested unsupported attributes");
            assert_eq!(
                default_with_unsupported.attributes.as_slice(),
                &[] as &[MeshAttributeSnapshot]
            );
            let unsupported =
                MeshSnapshotOptions::default().with_attributes(["unsupported_snapshot"]);
            assert!(
                mesh.snapshot(access, &unsupported).is_err(),
                "requested unsupported STRING attributes must be rejected"
            );
            attribute_collection
                .call_method1(intern!(py, "remove"), (&unsupported_attribute,))
                .expect("remove unsupported probe attribute");

            let duplicate = MeshSnapshotOptions::default()
                .with_attributes(["snapshot_marker", "snapshot_marker"]);
            assert!(
                mesh.snapshot(access, &duplicate).is_err(),
                "duplicate requested attribute names must be rejected"
            );
            let missing = MeshSnapshotOptions::default().with_attributes(["missing_snapshot_attr"]);
            assert!(
                mesh.snapshot(access, &missing).is_err(),
                "requested attribute names absent from the mesh must be rejected"
            );

            // Evaluated output remains valid Rust data after the Blender temporary is cleared.
            let modifier = object
                .add_modifier(access, Modifier_type::Subsurf)
                .expect("add subdivision");
            modifier
                .as_subsurf(access)
                .expect("subdivision modifier")
                .set_levels(py, 1)
                .expect("set subdivision level");
            let depsgraph = bpy::evaluated_depsgraph_get(py).expect("depsgraph");
            let evaluated_snapshot = object
                .with_evaluated_mesh(
                    access,
                    &depsgraph,
                    DataLayers::Minimal, /* preserve_all_data_layers */
                    |access, evaluated| evaluated.snapshot(access, &MeshSnapshotOptions::default()),
                )
                .expect("owned evaluated snapshot");
            assert!(
                evaluated_snapshot.positions.len() > local.positions.len(),
                "subdivision adds evaluated positions"
            );
            assert_eq!(evaluated_snapshot.space, MeshCoordinateSpace::Local);
            assert_ne!(evaluated_snapshot.triangles.as_slice(), &[] as &[[u32; 3]]);
            assert_eq!(
                evaluated_snapshot.triangle_loops.len(),
                evaluated_snapshot.triangles.len()
            );
            assert_eq!(
                evaluated_snapshot.loop_vertices.len(),
                evaluated_snapshot.loop_edges.len()
            );
        });
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run through scripts/run_live_tests.sh"]
    #[expect(
        clippy::too_many_lines,
        reason = "linear live-Blender degenerate-face scenario reads clearest as one sequence"
    )]
    #[expect(
        clippy::float_cmp,
        reason = "zero area and zero normals are exact sentinels, so exact equality is the contract"
    )]
    fn degenerate_face_snapshot_matches_native_triangles_and_keeps_zero_normals() {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let object = Object::try_new_mesh(access, [0.0; 3], [0.0; 3]).expect("mesh object");
            let mesh: Mesh = object
                .bind(py)
                .getattr(intern!(py, "data"))
                .expect("object data")
                .extract()
                .expect("mesh data");
            mesh.bind(py)
                .call_method1(
                    intern!(py, "from_pydata"),
                    (
                        vec![[0.0_f32, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]],
                        Vec::<[u32; 2]>::new(),
                        vec![vec![0_u32, 1, 2]],
                    ),
                )
                .expect("build collinear polygon");
            let polygons = mesh
                .bind(py)
                .getattr(intern!(py, "polygons"))
                .expect("polygon collection");
            for polygon in polygons.try_iter().expect("iterate polygons") {
                polygon
                    .expect("polygon")
                    .setattr(intern!(py, "use_smooth"), true)
                    .expect("enable smooth normals");
            }
            mesh.bind(py)
                .call_method0(intern!(py, "update"))
                .expect("update degenerate mesh");
            object
                .bind(py)
                .setattr(intern!(py, "scale"), [-2.0_f32, 3.0, 4.0])
                .expect("set reflected world scale");

            let options = MeshSnapshotOptions::default().with_normals(MeshSnapshotNormals::Both);
            let local = mesh.snapshot(access, &options).expect("local snapshot");
            assert_eq!(local.positions.len(), 3);
            assert_eq!(local.edges.len(), 3);
            assert_eq!(local.loop_vertices.len(), 3);
            assert_eq!(local.polygon_loop_ranges.len(), 1);
            assert_eq!(local.polygon_loop_ranges[0].start, 0);
            assert_eq!(local.polygon_loop_ranges[0].len, 3);

            let bound = mesh.bind(py);
            bound
                .call_method0(intern!(py, "calc_loop_triangles"))
                .expect("calculate Blender loop triangles");
            let native = bound
                .getattr(intern!(py, "loop_triangles"))
                .expect("native loop triangles");
            let mut native_vertices = Vec::new();
            let mut native_loops = Vec::new();
            let mut native_polygons = Vec::new();
            // Blender may omit triangles for degenerate polygons; the snapshot must match the
            // native records exactly, with no fixed triangle-count assumption.
            for triangle in native.try_iter().expect("iterate native triangles") {
                let triangle = triangle.expect("native triangle");
                let area: f32 = triangle
                    .getattr(intern!(py, "area"))
                    .expect("native triangle area")
                    .extract()
                    .expect("area value");
                assert!(area.is_finite(), "native triangle area is finite");
                assert_eq!(area, 0.0, "the native triangle must remain degenerate");
                native_vertices.push(
                    triangle
                        .getattr(intern!(py, "vertices"))
                        .expect("triangle vertices")
                        .extract::<[u32; 3]>()
                        .expect("vertex triple"),
                );
                native_loops.push(
                    triangle
                        .getattr(intern!(py, "loops"))
                        .expect("triangle loops")
                        .extract::<[u32; 3]>()
                        .expect("loop triple"),
                );
                native_polygons.push(
                    triangle
                        .getattr(intern!(py, "polygon_index"))
                        .expect("triangle polygon")
                        .extract::<u32>()
                        .expect("polygon index"),
                );
            }
            assert_eq!(local.triangles, native_vertices);
            assert_eq!(local.triangle_loops, native_loops);
            assert_eq!(local.triangle_polygons, native_polygons);
            assert!(
                local
                    .vertex_normals
                    .as_ref()
                    .expect("local vertex normals")
                    .iter()
                    .flatten()
                    .all(|component| component.is_finite()),
                "local vertex normals are finite"
            );
            assert!(
                local
                    .corner_normals
                    .as_ref()
                    .expect("local corner normals")
                    .iter()
                    .flatten()
                    .all(|component| component.is_finite()),
                "local corner normals are finite"
            );
            assert!(
                local
                    .vertex_normals
                    .as_ref()
                    .expect("local vertex normals")
                    .contains(&[0.0; 3]),
                "degenerate face keeps zero vertex normals"
            );
            assert!(
                local
                    .corner_normals
                    .as_ref()
                    .expect("local corner normals")
                    .contains(&[0.0; 3]),
                "degenerate face keeps zero corner normals"
            );

            let world = object
                .mesh_snapshot(
                    access,
                    MeshSnapshotSource::Original,
                    MeshCoordinateSpace::World,
                    &options,
                )
                .expect("world snapshot");
            assert!(world.mirrored, "reflected world transform is mirrored");
            assert_eq!(world.triangles, local.triangles);
            assert_eq!(world.triangle_loops, local.triangle_loops);
            assert_eq!(world.triangle_polygons, local.triangle_polygons);
            assert!(
                world
                    .vertex_normals
                    .as_ref()
                    .expect("world vertex normals")
                    .iter()
                    .flatten()
                    .all(|component| component.is_finite()),
                "world vertex normals are finite"
            );
            assert!(
                world
                    .corner_normals
                    .as_ref()
                    .expect("world corner normals")
                    .iter()
                    .flatten()
                    .all(|component| component.is_finite()),
                "world corner normals are finite"
            );
            for (local, world) in local
                .vertex_normals
                .as_ref()
                .expect("local vertex normals")
                .iter()
                .zip(world.vertex_normals.as_ref().expect("world vertex normals"))
            {
                if *local == [0.0; 3] {
                    assert_eq!(*world, [0.0; 3], "zero vertex normals remain zero");
                }
            }
            for (local, world) in local
                .corner_normals
                .as_ref()
                .expect("local corner normals")
                .iter()
                .zip(world.corner_normals.as_ref().expect("world corner normals"))
            {
                if *local == [0.0; 3] {
                    assert_eq!(*world, [0.0; 3], "zero corner normals remain zero");
                }
            }
        });
    }
}
