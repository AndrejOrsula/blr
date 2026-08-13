//! Runtime integration for the bmesh procedural-construction slice: build a single quad through
//! the public `BMesh` API, write it into a `Mesh` data-block, and assert the resulting geometry.
//!
//! Like the other runtime-proof tests these are `#[ignore]`d because they need a live embedded
//! `bpy`, which stays bound to one thread while libtest gives every `#[test]` a fresh one — so
//! run ONE test per process inside the bpy container:
//! `cargo test -p blr --features python --test bmesh -- --ignored <test_name>`.

#[cfg(test)]
mod tests {
    use blr::prelude::*;
    use blr::Mesh;
    use pyo3::{intern, prelude::PyAnyMethods};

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
            let mut bm = BMesh::new(access)?;
            let v0 = bm.add_vert(access, [0.0, 0.0, 0.0])?;
            let v1 = bm.add_vert(access, [1.0, 0.0, 0.0])?;
            let v2 = bm.add_vert(access, [1.0, 1.0, 0.0])?;
            let v3 = bm.add_vert(access, [0.0, 1.0, 0.0])?;
            bm.add_face(access, &[v0, v1, v2, v3])?;
            bm.to_mesh(access, &mesh)?;

            // Assert the written geometry via dynamic `len()` on the mesh collections.
            let bound = mesh.bind(py);
            let n_verts = bound.getattr(intern!(py, "vertices"))?.len()?;
            let n_polys = bound.getattr(intern!(py, "polygons"))?.len()?;
            assert_eq!(n_verts, 4, "quad should have 4 vertices");
            assert_eq!(n_polys, 1, "quad should have 1 polygon");

            // Never-panic guarantee: a foreign BmVert must return BlError::ValueError, not panic.
            // `v0` belongs to `bm`; used against the distinct `bm2` it fails the owner-id check in
            // `resolve` (never a bounds- or use-after-free hazard). The stale-after-op case is
            // covered by `bmesh_stale_vert_rejected`.
            let mut bm2 = BMesh::new(access)?;
            let foreign = bm2.add_edge(access, v0, v0);
            assert!(
                matches!(foreign, Err(BlError::ValueError(_))),
                "foreign/out-of-range BmVert must yield BlError::ValueError, got {foreign:?}"
            );

            bm2.close(access)?;
            bm.close(access)?;
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn bmesh_close_is_idempotent_and_rejects_use_after_close() -> BlResult<()> {
        let session = BlenderSession::initialize()?;
        session.with_python(|access| -> BlResult<()> {
            let mut bm = BMesh::new(access)?;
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
    fn bmesh_stale_vert_rejected() -> BlResult<()> {
        let session = BlenderSession::initialize()?;
        session.with_python(|access| -> BlResult<()> {
            let mut bm = BMesh::new(access)?;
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
            let mut bm = BMesh::new(access)?;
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
            let mut bm = BMesh::new(access)?;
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
            let mut bm = BMesh::new(access)?;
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
                std::f64::consts::PI,
                6,
                false,
            )?;
            assert!(!last.is_empty(), "spin should return final-step geometry");

            bm.to_mesh(access, &mesh)?;
            let n_verts = mesh.bind(py).getattr(intern!(py, "vertices"))?.len()?;
            assert!(n_verts > 4, "spin should add vertices, got {n_verts}");
            bm.close(access)?;
            Ok(())
        })
    }
}
