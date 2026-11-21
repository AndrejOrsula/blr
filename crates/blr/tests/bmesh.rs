//! Runtime integration for the bmesh procedural-construction slice: build a single quad through
//! the public `BMesh` API, write it into a `Mesh` data-block, and assert the resulting geometry.
//!
//! Like the other runtime-proof tests these are `#[ignore]`d because they need a live embedded
//! `bpy`, which stays bound to one thread while libtest gives every `#[test]` a fresh one — so
//! run ONE test per process inside the bpy container:
//! `bash scripts/run_live_tests.sh --only bmesh` in the bpy container.

#[cfg(test)]
mod tests {
    use blr::Mesh;
    use blr::blr_sys::PyObjectBase;
    use blr::prelude::{
        Affect, BMesh, BlError, BlResult, BlenderSession, BoundaryTear, DeleteContext,
        ElementCounts, FaceSplit, LeftoverVerts, NgonMethod, QuadMethod, SessionAccess, SpinCopy,
    };
    use pyo3::prelude::PyAnyMethods;
    use pyo3::{Python, intern};
    use std::f64::consts::PI;

    fn try_new_mesh(py: Python<'_>, name: &str) -> BlResult<Mesh> {
        Ok(py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "meshes"))?
            .call_method1(intern!(py, "new"), (name,))?
            .extract()?)
    }

    #[derive(Debug, PartialEq, Eq)]
    struct GeometryCounts {
        vertices: usize,
        edges: usize,
        faces: usize,
    }

    fn bmesh_counts(bm: &BMesh, access: SessionAccess<'_, '_>) -> BlResult<GeometryCounts> {
        Ok(GeometryCounts {
            vertices: bm.all_verts(access)?.counts().vertices,
            edges: bm.all_edges(access)?.counts().edges,
            faces: bm.all_faces(access)?.counts().faces,
        })
    }

    fn mesh_counts(mesh: &Mesh, py: Python<'_>) -> BlResult<GeometryCounts> {
        let bound = mesh.bind(py);
        Ok(GeometryCounts {
            vertices: bound.getattr(intern!(py, "vertices"))?.len()?,
            edges: bound.getattr(intern!(py, "edges"))?.len()?,
            faces: bound.getattr(intern!(py, "polygons"))?.len()?,
        })
    }

    fn mesh_face_sizes(mesh: &Mesh, py: Python<'_>) -> BlResult<Vec<usize>> {
        mesh.bind(py)
            .getattr(intern!(py, "polygons"))?
            .try_iter()?
            .map(|polygon| Ok(polygon?.getattr(intern!(py, "vertices"))?.len()?))
            .collect()
    }

    fn mesh_coords(mesh: &Mesh, py: Python<'_>) -> BlResult<Vec<[f32; 3]>> {
        mesh.bind(py)
            .getattr(intern!(py, "vertices"))?
            .try_iter()?
            .map(|vertex| Ok(vertex?.getattr(intern!(py, "co"))?.extract()?))
            .collect()
    }

    fn assert_numeric_preflight(result: &BlResult<impl Sized>, operation: &str) {
        assert!(
            matches!(result, Err(BlError::ValueError(_))),
            "{operation} must reject invalid numeric input before dispatch"
        );
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn bmesh_build_quad() -> BlResult<()> {
        let session = BlenderSession::initialize()?;
        session.with_python(|access| -> BlResult<()> {
            let py = access.raw_python();
            // An empty mesh data-block to receive the bmesh geometry. `bpy.data.meshes.new` is a
            // dynamic (non-RNA-generated collection constructor) call.
            let mesh: Mesh = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "meshes"))?
                .call_method1(intern!(py, "new"), ("BmQuad",))?
                .extract()?;

            // Build a unit quad: four corners, one face.
            let v0 = BMesh::try_new(access)?.with(access, |access, bm| -> BlResult<_> {
                let v0 = bm.add_vert(access, [0.0, 0.0, 0.0])?;
                let v1 = bm.add_vert(access, [1.0, 0.0, 0.0])?;
                let v2 = bm.add_vert(access, [1.0, 1.0, 0.0])?;
                let v3 = bm.add_vert(access, [0.0, 1.0, 0.0])?;
                bm.add_face(access, &[v0, v1, v2, v3])?;
                bm.to_mesh(access, &mesh)?;
                Ok(v0)
            })?;

            // Assert the written geometry via dynamic `len()` on the mesh collections.
            let bound = mesh.bind(py);
            let n_verts = bound.getattr(intern!(py, "vertices"))?.len()?;
            let n_polys = bound.getattr(intern!(py, "polygons"))?.len()?;
            assert_eq!(n_verts, 4, "quad should have 4 vertices");
            assert_eq!(n_polys, 1, "quad should have 1 polygon");

            let populated_counts = BMesh::from_mesh(access, &mesh)?
                .with(access, |access, bm| bmesh_counts(bm, access))?;
            assert_eq!(
                populated_counts,
                GeometryCounts {
                    vertices: 4,
                    edges: 4,
                    faces: 1
                },
                "writing the quad to the mesh must preserve its BMesh topology"
            );

            // Never-panic guarantee: a foreign BmVert must return BlError::ValueError, not panic.
            // `v0` belongs to `bm`; used against the distinct `bm2` it fails the owner-id check in
            // `resolve` (never a bounds- or use-after-free hazard). The stale-after-op case is
            // covered by `bmesh_stale_vert_rejected`. The token remains inert after scoped cleanup.
            let mut bm2 = BMesh::try_new(access)?;
            let foreign = bm2.add_edge(access, v0, v0);
            assert!(
                matches!(foreign, Err(BlError::ValueError(_))),
                "foreign/out-of-range BmVert must yield BlError::ValueError, got {foreign:?}"
            );

            bm2.close(access)?;
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn bmesh_close_is_idempotent_and_rejects_use_after_close() -> BlResult<()> {
        let session = BlenderSession::initialize()?;
        session.with_python(|access| -> BlResult<()> {
            let mut bm = BMesh::try_new(access)?;
            let _vertex = bm.add_vert(access, [0.0, 0.0, 0.0])?;
            let geom = bm.all_verts(access)?;

            bm.close(access)?;
            bm.close(access)?;

            let closed_add = bm.add_vert(access, [1.0, 0.0, 0.0]);
            assert!(
                matches!(closed_add, Err(BlError::ValueError(_))),
                "use after close must fail before Python object access, got {closed_add:?}"
            );
            let closed_snapshot = bm.all_verts(access);
            assert!(
                matches!(closed_snapshot, Err(BlError::ValueError(_))),
                "snapshot after close must fail before Python object access"
            );
            let closed_op = bm.translate(access, [1.0, 0.0, 0.0], &geom);
            assert!(
                matches!(closed_op, Err(BlError::ValueError(_))),
                "operator after close must fail before Python object access, got {closed_op:?}"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn bmesh_add_vert_rejects_invalid_coords_without_state_loss() -> BlResult<()> {
        let session = BlenderSession::initialize()?;
        session.with_python(|access| -> BlResult<()> {
            let mut bm = BMesh::try_new(access)?;
            let v0 = bm.add_vert(access, [0.0, 0.0, 0.0])?;
            let v1 = bm.add_vert(access, [1.0, 0.0, 0.0])?;
            let snapshot = bm.all_verts(access)?;
            let initial_counts = bmesh_counts(&bm, access)?;

            for coordinate in [
                [f64::NAN, 0.0, 0.0],
                [f64::INFINITY, 0.0, 0.0],
                [f64::NEG_INFINITY, 0.0, 0.0],
                [f64::MAX, 0.0, 0.0],
                [-f64::MAX, 0.0, 0.0],
            ] {
                assert_numeric_preflight(&bm.add_vert(access, coordinate), "add_vert");
                assert_eq!(
                    bmesh_counts(&bm, access)?,
                    initial_counts,
                    "rejecting an invalid coordinate must leave the BMesh topology unchanged"
                );
            }

            // The original vertex tokens still resolve, and the captured geometry remains
            // accepted by operators after every rejected coordinate.
            bm.add_edge(access, v0, v1)?;
            bm.translate(access, [0.0, 0.0, 0.0], &snapshot)?;
            assert_eq!(
                bmesh_counts(&bm, access)?,
                GeometryCounts {
                    vertices: 2,
                    edges: 1,
                    faces: 0
                },
                "adding one edge after rejected coordinates must retain both vertices"
            );
            bm.close(access)?;
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn bmesh_stale_vert_rejected() -> BlResult<()> {
        let session = BlenderSession::initialize()?;
        session.with_python(|access| -> BlResult<()> {
            let mut bm = BMesh::try_new(access)?;
            // Two coincident verts plus a third; `remove_doubles` welds v1 into v0, freeing a C
            // vertex and bumping the topology generation.
            let v0 = bm.add_vert(access, [0.0, 0.0, 0.0])?;
            let v1 = bm.add_vert(access, [0.0, 0.0, 0.0])?; // coincident with v0
            let _v2 = bm.add_vert(access, [1.0, 0.0, 0.0])?;

            let verts = bm.all_verts(access)?;
            bm.remove_doubles(access, &verts, 0.001)?;

            // Reusing a BmVert captured before that destructive op must be REJECTED with a clean
            // BlError::ValueError — never a use-after-free of the freed C vertex fed into
            // `bm.edges.new`. This is the sibling-token path the original BmGeom guard left open.
            let stale = bm.add_edge(access, v0, v1);
            assert!(
                matches!(stale, Err(BlError::ValueError(_))),
                "a BmVert reused after a destructive op must yield BlError::ValueError, got {stale:?}"
            );

            // The bmesh stays usable via a fresh snapshot / fresh verts at the current generation.
            let v3 = bm.add_vert(access, [1.0, 1.0, 0.0])?;
            let v4 = bm.add_vert(access, [0.0, 1.0, 0.0])?;
            bm.add_edge(access, v3, v4)?;
            bm.close(access)?;
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn bmesh_ops_edit_chain() -> BlResult<()> {
        let session = BlenderSession::initialize()?;
        session.with_python(|access| -> BlResult<()> {
            let py = access.raw_python();
            let mesh: Mesh = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "meshes"))?
                .call_method1(intern!(py, "new"), ("OpsQuad",))?
                .extract()?;

            // Base quad (built through the construction API).
            let mut bm = BMesh::try_new(access)?;
            let v0 = bm.add_vert(access, [0.0, 0.0, 0.0])?;
            let v1 = bm.add_vert(access, [1.0, 0.0, 0.0])?;
            let v2 = bm.add_vert(access, [1.0, 1.0, 0.0])?;
            let v3 = bm.add_vert(access, [0.0, 1.0, 0.0])?;
            bm.add_face(access, &[v0, v1, v2, v3])?;

            // Extrude the face, then translate only the new verts (the headline chain).
            let faces = bm.all_faces(access)?;
            let extruded = bm.extrude_faces(access, &faces)?;
            bm.translate(access, [0.0, 0.0, 1.0], &extruded.verts(access))?;

            // Bevel all edges.
            let edges = bm.all_edges(access)?;
            let beveled = bm.bevel(access, &edges, 0.1, 2, Affect::Edges)?;
            assert!(!beveled.is_empty(), "bevel should create geometry");

            // Write back and assert the mesh grew beyond the original 4 verts / 1 face.
            bm.to_mesh(access, &mesh)?;
            let bound = mesh.bind(py);
            let n_verts = bound.getattr(intern!(py, "vertices"))?.len()?;
            let n_polys = bound.getattr(intern!(py, "polygons"))?.len()?;
            assert!(n_verts > 4, "editing should add vertices, got {n_verts}");
            assert!(n_polys > 1, "editing should add polygons, got {n_polys}");
            bm.close(access)?;
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    #[allow(
        clippy::float_cmp,
        reason = "a 0.25 translation of these quad coordinates is exact in f32 and f64"
    )]
    fn bmesh_numeric_preflight_preserves_geometry() -> BlResult<()> {
        let session = BlenderSession::initialize()?;
        session.with_python(|access| -> BlResult<()> {
            let py = access.raw_python();
            let mesh = try_new_mesh(py, "NumericPreflightQuad")?;
            let mut bm = BMesh::try_new(access)?;
            let v0 = bm.add_vert(access, [0.0, 0.0, 0.0])?;
            let v1 = bm.add_vert(access, [1.0, 0.0, 0.0])?;
            let v2 = bm.add_vert(access, [1.0, 1.0, 0.0])?;
            let v3 = bm.add_vert(access, [0.0, 1.0, 0.0])?;
            bm.add_face(access, &[v0, v1, v2, v3])?;

            let verts = bm.all_verts(access)?;
            let edges = bm.all_edges(access)?;
            let faces = bm.all_faces(access)?;
            bm.to_mesh(access, &mesh)?;
            let before = mesh_coords(&mesh, py)?;
            assert_eq!(before.len(), 4);

            // Invalid floating-point values must be rejected before the operator can touch native
            // BMesh elements or stale any geometry snapshots.
            assert_numeric_preflight(
                &bm.translate(access, [f64::NAN, 0.0, 0.0], &verts),
                "translate NaN",
            );
            assert_numeric_preflight(
                &bm.translate(access, [f64::from(f32::MAX) * 2.0, 0.0, 0.0], &verts),
                "translate f32 overflow",
            );
            assert_numeric_preflight(
                &bm.bevel(access, &edges, f64::INFINITY, 1, Affect::Edges),
                "bevel infinity",
            );
            assert_numeric_preflight(
                &bm.bevel(access, &edges, f64::from(f32::MAX) * 2.0, 1, Affect::Edges),
                "bevel f32 overflow",
            );
            assert_numeric_preflight(
                &bm.inset_faces(access, &faces, f64::INFINITY, 0.0),
                "inset thickness infinity",
            );
            assert_numeric_preflight(
                &bm.inset_faces(access, &faces, 0.0, f64::from(f32::MAX) * 2.0),
                "inset depth f32 overflow",
            );
            assert_numeric_preflight(
                &bm.remove_doubles(access, &verts, f64::NAN),
                "remove_doubles NaN",
            );
            assert_numeric_preflight(
                &bm.remove_doubles(access, &verts, f64::from(f32::MAX) * 2.0),
                "remove_doubles f32 overflow",
            );
            assert_numeric_preflight(
                &bm.spin(
                    access,
                    &verts,
                    [f64::NAN, 0.0, 0.0],
                    [0.0, 0.0, 1.0],
                    1.0,
                    1,
                    SpinCopy::Extrude,
                ),
                "spin center NaN",
            );
            assert_numeric_preflight(
                &bm.spin(
                    access,
                    &verts,
                    [0.0, 0.0, 0.0],
                    [0.0, f64::INFINITY, 1.0],
                    1.0,
                    1,
                    SpinCopy::Extrude,
                ),
                "spin axis infinity",
            );
            assert_numeric_preflight(
                &bm.spin(
                    access,
                    &verts,
                    [0.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0],
                    f64::from(f32::MAX) * 2.0,
                    1,
                    SpinCopy::Extrude,
                ),
                "spin angle f32 overflow",
            );

            bm.to_mesh(access, &mesh)?;
            assert_eq!(
                mesh_coords(&mesh, py)?,
                before,
                "every rejected operator must leave the written vertex coordinates unchanged"
            );

            // The snapshots captured before every rejected operator remain valid for a real call.
            bm.translate(access, [-0.25, 0.0, 0.0], &verts)?;
            bm.to_mesh(access, &mesh)?;
            let after_valid_translate = mesh_coords(&mesh, py)?;
            assert_eq!(after_valid_translate.len(), before.len());
            for (before, after) in before.iter().zip(after_valid_translate) {
                assert_eq!(after, [before[0] - 0.25, before[1], before[2]]);
            }
            bm.close(access)?;
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn bmesh_cleanup_chain() -> BlResult<()> {
        let session = BlenderSession::initialize()?;
        session.with_python(|access| -> BlResult<()> {
            let py = access.raw_python();
            let mesh: Mesh = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "meshes"))?
                .call_method1(intern!(py, "new"), ("CleanupQuad",))?
                .extract()?;

            // Base quad (construction API).
            let mut bm = BMesh::try_new(access)?;
            let v0 = bm.add_vert(access, [0.0, 0.0, 0.0])?;
            let v1 = bm.add_vert(access, [1.0, 0.0, 0.0])?;
            let v2 = bm.add_vert(access, [1.0, 1.0, 0.0])?;
            let v3 = bm.add_vert(access, [0.0, 1.0, 0.0])?;
            bm.add_face(access, &[v0, v1, v2, v3])?;

            // Triangulate the quad, then recalc normals over the whole mesh.
            let faces = bm.all_faces(access)?;
            let tris = bm.triangulate(access, &faces, QuadMethod::Beauty, NgonMethod::Beauty)?;
            assert!(!tris.is_empty(), "triangulate should create geometry");
            let all = bm.all_faces(access)?;
            bm.recalc_face_normals(access, &all)?;

            // Write back; the quad must have become 2 triangles.
            bm.to_mesh(access, &mesh)?;
            let n_polys = mesh.bind(py).getattr(intern!(py, "polygons"))?.len()?;
            assert_eq!(n_polys, 2, "quad triangulates to 2 tris, got {n_polys}");
            bm.close(access)?;
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn bmesh_topology_spin() -> BlResult<()> {
        let session = BlenderSession::initialize()?;
        session.with_python(|access| -> BlResult<()> {
            let py = access.raw_python();
            let mesh: Mesh = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "meshes"))?
                .call_method1(intern!(py, "new"), ("SpinQuad",))?
                .extract()?;

            // Base quad (construction API).
            let mut bm = BMesh::try_new(access)?;
            let v0 = bm.add_vert(access, [0.0, 0.0, 0.0])?;
            let v1 = bm.add_vert(access, [1.0, 0.0, 0.0])?;
            let v2 = bm.add_vert(access, [1.0, 1.0, 0.0])?;
            let v3 = bm.add_vert(access, [0.0, 1.0, 0.0])?;
            bm.add_face(access, &[v0, v1, v2, v3])?;

            // Spin the profile's vertices around an offset Z axis; it must add geometry.
            let profile = bm.all_verts(access)?;
            let last = bm.spin(
                access,
                &profile,
                [3.0, 0.0, 0.0],
                [0.0, 0.0, 1.0],
                PI,
                6,
                SpinCopy::Extrude,
            )?;
            assert!(!last.is_empty(), "spin should return final-step geometry");

            bm.to_mesh(access, &mesh)?;
            let n_verts = mesh.bind(py).getattr(intern!(py, "vertices"))?.len()?;
            assert!(n_verts > 4, "spin should add vertices, got {n_verts}");
            bm.close(access)?;
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn bmesh_subdivide_edges_builds_quad_grid() -> BlResult<()> {
        let session = BlenderSession::initialize()?;
        session.with_python(|access| -> BlResult<()> {
            let py = access.raw_python();
            let mesh = try_new_mesh(py, "SubdivideQuad")?;
            let mut bm = BMesh::try_new(access)?;
            let v0 = bm.add_vert(access, [0.0, 0.0, 0.0])?;
            let v1 = bm.add_vert(access, [1.0, 0.0, 0.0])?;
            let v2 = bm.add_vert(access, [1.0, 1.0, 0.0])?;
            let v3 = bm.add_vert(access, [0.0, 1.0, 0.0])?;
            bm.add_face(access, &[v0, v1, v2, v3])?;

            let edges = bm.all_edges(access)?;
            let divided = bm.subdivide_edges(access, &edges, 1)?;
            assert_eq!(
                divided.counts(),
                ElementCounts {
                    vertices: 5,
                    edges: 12,
                    faces: 4,
                },
                "one cut across a quad returns its four edge points, center, edges, and faces"
            );
            assert_eq!(
                bmesh_counts(&bm, access)?,
                GeometryCounts {
                    vertices: 9,
                    edges: 12,
                    faces: 4
                },
                "subdividing the quad must update the BMesh to a four-face grid"
            );

            bm.to_mesh(access, &mesh)?;
            assert_eq!(
                mesh_counts(&mesh, py)?,
                GeometryCounts {
                    vertices: 9,
                    edges: 12,
                    faces: 4
                },
                "writing the subdivided quad must preserve its grid topology"
            );
            assert_eq!(mesh_face_sizes(&mesh, py)?, vec![4; 4]);
            bm.close(access)?;
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn bmesh_inset_faces_creates_inner_region() -> BlResult<()> {
        let session = BlenderSession::initialize()?;
        session.with_python(|access| -> BlResult<()> {
            let py = access.raw_python();
            let mesh = try_new_mesh(py, "InsetQuad")?;
            let mut bm = BMesh::try_new(access)?;
            let v0 = bm.add_vert(access, [0.0, 0.0, 0.0])?;
            let v1 = bm.add_vert(access, [1.0, 0.0, 0.0])?;
            let v2 = bm.add_vert(access, [1.0, 1.0, 0.0])?;
            let v3 = bm.add_vert(access, [0.0, 1.0, 0.0])?;
            bm.add_face(access, &[v0, v1, v2, v3])?;

            // inset_region's default use_boundary=False needs a neighboring unselected face. An
            // extrusion supplies one top face whose side faces form that boundary while keeping
            // the inset input as exactly one face.
            let base = bm.all_faces(access)?;
            let extruded = bm.extrude_faces(access, &base)?;
            assert_eq!(
                extruded.counts(),
                ElementCounts {
                    vertices: 4,
                    edges: 4,
                    faces: 1,
                },
                "extruding one quad must return its top face and boundary geometry"
            );
            let top = extruded.faces(access);
            let inset = bm.inset_faces(access, &top, 0.2, 0.0)?;
            assert_eq!(
                inset.counts(),
                ElementCounts {
                    vertices: 0,
                    edges: 0,
                    faces: 4,
                },
                "insetting the extruded top must return its four inset faces"
            );
            assert_eq!(
                bmesh_counts(&bm, access)?,
                GeometryCounts {
                    vertices: 12,
                    edges: 20,
                    faces: 10
                },
                "insetting the top face must retain the extruded shell and add four faces"
            );

            bm.to_mesh(access, &mesh)?;
            assert_eq!(
                mesh_counts(&mesh, py)?,
                GeometryCounts {
                    vertices: 12,
                    edges: 20,
                    faces: 10
                },
                "writing the inset shell must preserve its BMesh topology"
            );
            assert_eq!(mesh_face_sizes(&mesh, py)?, vec![4; 10]);
            bm.close(access)?;
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn bmesh_delete_faces_only_preserves_boundary() -> BlResult<()> {
        let session = BlenderSession::initialize()?;
        session.with_python(|access| -> BlResult<()> {
            let py = access.raw_python();
            let mesh = try_new_mesh(py, "DeleteQuad")?;
            let mut bm = BMesh::try_new(access)?;
            let v0 = bm.add_vert(access, [0.0, 0.0, 0.0])?;
            let v1 = bm.add_vert(access, [1.0, 0.0, 0.0])?;
            let v2 = bm.add_vert(access, [1.0, 1.0, 0.0])?;
            let v3 = bm.add_vert(access, [0.0, 1.0, 0.0])?;
            bm.add_face(access, &[v0, v1, v2, v3])?;

            let faces = bm.all_faces(access)?;
            bm.delete(access, &faces, DeleteContext::FacesOnly)?;
            assert_eq!(
                bmesh_counts(&bm, access)?,
                GeometryCounts {
                    vertices: 4,
                    edges: 4,
                    faces: 0
                },
                "deleting the face must preserve its four boundary vertices and edges"
            );

            bm.to_mesh(access, &mesh)?;
            assert_eq!(
                mesh_counts(&mesh, py)?,
                GeometryCounts {
                    vertices: 4,
                    edges: 4,
                    faces: 0
                },
                "writing the face-only deletion must preserve the boundary mesh"
            );
            assert_eq!(mesh_face_sizes(&mesh, py)?, [] as [usize; 0]);
            bm.close(access)?;
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn bmesh_dissolve_faces_merges_adjacent_quads() -> BlResult<()> {
        let session = BlenderSession::initialize()?;
        session.with_python(|access| -> BlResult<()> {
            let py = access.raw_python();
            let mesh = try_new_mesh(py, "DissolveFaces")?;
            let mut bm = BMesh::try_new(access)?;
            let v0 = bm.add_vert(access, [0.0, 0.0, 0.0])?;
            let v1 = bm.add_vert(access, [1.0, 0.0, 0.0])?;
            let v2 = bm.add_vert(access, [2.0, 0.0, 0.0])?;
            let v3 = bm.add_vert(access, [0.0, 1.0, 0.0])?;
            let v4 = bm.add_vert(access, [1.0, 1.0, 0.0])?;
            let v5 = bm.add_vert(access, [2.0, 1.0, 0.0])?;
            bm.add_face(access, &[v0, v1, v4, v3])?;
            bm.add_face(access, &[v1, v2, v5, v4])?;

            let faces = bm.all_faces(access)?;
            let merged = bm.dissolve_faces(access, &faces, LeftoverVerts::Keep)?;
            assert_eq!(
                merged.counts(),
                ElementCounts {
                    vertices: 0,
                    edges: 0,
                    faces: 1,
                },
                "dissolving adjacent quads must return their merged face"
            );
            assert_eq!(
                bmesh_counts(&bm, access)?,
                GeometryCounts {
                    vertices: 6,
                    edges: 6,
                    faces: 1
                },
                "dissolving the shared edge must leave one six-sided BMesh face"
            );

            bm.to_mesh(access, &mesh)?;
            assert_eq!(
                mesh_counts(&mesh, py)?,
                GeometryCounts {
                    vertices: 6,
                    edges: 6,
                    faces: 1
                },
                "writing the dissolved quads must preserve the merged topology"
            );
            assert_eq!(mesh_face_sizes(&mesh, py)?, vec![6]);
            bm.close(access)?;
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn bmesh_dissolve_edges_removes_grid_interior() -> BlResult<()> {
        let session = BlenderSession::initialize()?;
        session.with_python(|access| -> BlResult<()> {
            let py = access.raw_python();
            let mesh = try_new_mesh(py, "DissolveEdges")?;
            let mut bm = BMesh::try_new(access)?;
            let v0 = bm.add_vert(access, [0.0, 0.0, 0.0])?;
            let v1 = bm.add_vert(access, [1.0, 0.0, 0.0])?;
            let v2 = bm.add_vert(access, [1.0, 1.0, 0.0])?;
            let v3 = bm.add_vert(access, [0.0, 1.0, 0.0])?;
            bm.add_face(access, &[v0, v1, v2, v3])?;

            let base_edges = bm.all_edges(access)?;
            bm.subdivide_edges(access, &base_edges, 1)?;
            assert_eq!(
                bmesh_counts(&bm, access)?,
                GeometryCounts {
                    vertices: 9,
                    edges: 12,
                    faces: 4
                },
                "subdividing the quad boundary must create a four-face grid"
            );

            let grid_edges = bm.all_edges(access)?;
            let dissolved =
                bm.dissolve_edges(access, &grid_edges, LeftoverVerts::Keep, FaceSplit::Merge)?;
            assert!(
                dissolved.is_empty(),
                "boundary-only result region should be empty"
            );
            assert_eq!(
                bmesh_counts(&bm, access)?,
                GeometryCounts {
                    vertices: 8,
                    edges: 8,
                    faces: 1
                },
                "dissolving the grid interior must leave one eight-sided face"
            );

            bm.to_mesh(access, &mesh)?;
            assert_eq!(
                mesh_counts(&mesh, py)?,
                GeometryCounts {
                    vertices: 8,
                    edges: 8,
                    faces: 1
                },
                "writing the dissolved grid must preserve its boundary and face"
            );
            assert_eq!(mesh_face_sizes(&mesh, py)?, vec![8]);
            bm.close(access)?;
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn bmesh_dissolve_verts_removes_extruded_shell() -> BlResult<()> {
        let session = BlenderSession::initialize()?;
        session.with_python(|access| -> BlResult<()> {
            let py = access.raw_python();
            let mesh = try_new_mesh(py, "DissolveVerts")?;
            let mut bm = BMesh::try_new(access)?;
            let v0 = bm.add_vert(access, [0.0, 0.0, 0.0])?;
            let v1 = bm.add_vert(access, [1.0, 0.0, 0.0])?;
            let v2 = bm.add_vert(access, [1.0, 1.0, 0.0])?;
            let v3 = bm.add_vert(access, [0.0, 1.0, 0.0])?;
            bm.add_face(access, &[v0, v1, v2, v3])?;

            let base = bm.all_faces(access)?;
            let extruded = bm.extrude_faces(access, &base)?;
            assert_eq!(
                bmesh_counts(&bm, access)?,
                GeometryCounts {
                    vertices: 8,
                    edges: 12,
                    faces: 6
                },
                "extruding the base quad must create a closed six-face shell"
            );
            let top_verts = extruded.verts(access);
            bm.dissolve_verts(access, &top_verts, FaceSplit::Merge, BoundaryTear::Merge)?;
            assert_eq!(
                bmesh_counts(&bm, access)?,
                GeometryCounts {
                    vertices: 4,
                    edges: 4,
                    faces: 1
                },
                "dissolving the extruded vertices must restore the base quad"
            );

            bm.to_mesh(access, &mesh)?;
            assert_eq!(
                mesh_counts(&mesh, py)?,
                GeometryCounts {
                    vertices: 4,
                    edges: 4,
                    faces: 1
                },
                "writing after dissolving the shell must preserve the base quad"
            );
            assert_eq!(mesh_face_sizes(&mesh, py)?, vec![4]);
            bm.close(access)?;
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn bmesh_connect_verts_splits_subdivided_faces() -> BlResult<()> {
        let session = BlenderSession::initialize()?;
        session.with_python(|access| -> BlResult<()> {
            let py = access.raw_python();
            let mesh = try_new_mesh(py, "ConnectVerts")?;
            let mut bm = BMesh::try_new(access)?;
            let v0 = bm.add_vert(access, [0.0, 0.0, 0.0])?;
            let v1 = bm.add_vert(access, [1.0, 0.0, 0.0])?;
            let v2 = bm.add_vert(access, [1.0, 1.0, 0.0])?;
            let v3 = bm.add_vert(access, [0.0, 1.0, 0.0])?;
            bm.add_face(access, &[v0, v1, v2, v3])?;

            // The extrusion result provides exactly the top loop. Subdividing that loop gives a
            // returned vertex set containing the center and edge points; connecting those fresh
            // vertices splits the surrounding faces and exercises the returned-geometry seam.
            let base = bm.all_faces(access)?;
            let extruded = bm.extrude_faces(access, &base)?;
            let top_edges = extruded.edges(access);
            let subdivided = bm.subdivide_edges(access, &top_edges, 1)?;
            assert_eq!(
                subdivided.counts(),
                ElementCounts {
                    vertices: 5,
                    edges: 12,
                    faces: 8,
                },
                "subdividing the extruded top loop must return its center and edge points"
            );
            assert_eq!(
                bmesh_counts(&bm, access)?,
                GeometryCounts {
                    vertices: 13,
                    edges: 20,
                    faces: 9
                },
                "subdividing the top loop must split its four side faces"
            );

            let selected = subdivided.verts(access);
            let connected = bm.connect_verts(access, &selected)?;
            let ElementCounts {
                vertices: returned_verts,
                edges: returned_edges,
                faces: returned_faces,
            } = connected.counts();
            assert_eq!(
                returned_verts, 0,
                "connecting selected vertices returns no new vertices"
            );
            assert!(
                returned_edges > 0,
                "connect_verts should return created/result edges"
            );
            assert_eq!(
                returned_faces, 0,
                "connect_verts returns created edges, not faces"
            );
            assert_eq!(
                bmesh_counts(&bm, access)?,
                GeometryCounts {
                    vertices: 13,
                    edges: 24,
                    faces: 13
                },
                "connecting the top-loop vertices must split the surrounding faces"
            );

            bm.to_mesh(access, &mesh)?;
            assert_eq!(
                mesh_counts(&mesh, py)?,
                GeometryCounts {
                    vertices: 13,
                    edges: 24,
                    faces: 13
                },
                "writing the connected mesh must preserve all split faces"
            );
            let face_sizes = mesh_face_sizes(&mesh, py)?;
            assert_eq!(
                face_sizes.len(),
                13,
                "connecting the top-loop vertices must produce thirteen mesh faces"
            );
            assert!(
                face_sizes.contains(&5),
                "connecting the returned center/edge vertices should split at least one face"
            );
            bm.close(access)?;
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn bmesh_bridge_loops_creates_quad_band() -> BlResult<()> {
        let session = BlenderSession::initialize()?;
        session.with_python(|access| -> BlResult<()> {
            let py = access.raw_python();
            let mesh = try_new_mesh(py, "BridgeLoops")?;
            let mut bm = BMesh::try_new(access)?;
            let lower = [
                bm.add_vert(access, [0.0, 0.0, 0.0])?,
                bm.add_vert(access, [1.0, 0.0, 0.0])?,
                bm.add_vert(access, [1.0, 1.0, 0.0])?,
                bm.add_vert(access, [0.0, 1.0, 0.0])?,
            ];
            let upper = [
                bm.add_vert(access, [0.0, 0.0, 1.0])?,
                bm.add_vert(access, [1.0, 0.0, 1.0])?,
                bm.add_vert(access, [1.0, 1.0, 1.0])?,
                bm.add_vert(access, [0.0, 1.0, 1.0])?,
            ];
            for loop_verts in [&lower, &upper] {
                for index in 0..4 {
                    bm.add_edge(access, loop_verts[index], loop_verts[(index + 1) % 4])?;
                }
            }

            let loops = bm.all_edges(access)?;
            let bridged = bm.bridge_loops(access, &loops)?;
            assert_eq!(
                bridged.counts(),
                ElementCounts {
                    vertices: 0,
                    edges: 4,
                    faces: 4,
                },
                "bridging two four-edge loops must return four connecting faces"
            );
            assert_eq!(
                bmesh_counts(&bm, access)?,
                GeometryCounts {
                    vertices: 8,
                    edges: 12,
                    faces: 4
                },
                "bridging the loops must create a four-face quad band"
            );

            bm.to_mesh(access, &mesh)?;
            assert_eq!(
                mesh_counts(&mesh, py)?,
                GeometryCounts {
                    vertices: 8,
                    edges: 12,
                    faces: 4
                },
                "writing the bridged loops must preserve the quad band"
            );
            assert_eq!(mesh_face_sizes(&mesh, py)?, vec![4; 4]);
            bm.close(access)?;
            Ok(())
        })
    }
}
