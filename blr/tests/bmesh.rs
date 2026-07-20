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
    use pyo3::{intern, prelude::*};

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn bmesh_build_quad() -> BlResult<()> {
        // pyo3 is built without `auto-initialize` (Blender ships a static-only libpython), so the
        // embedded interpreter must be started explicitly before the first `Python::attach`.
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            // An empty mesh data-block to receive the bmesh geometry. `bpy.data.meshes.new` is a
            // dynamic (non-RNA-generated collection constructor) call.
            let mesh: Mesh = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "meshes"))?
                .call_method1(intern!(py, "new"), ("BmQuad",))?
                .extract()?;

            // Build a unit quad: four corners, one face.
            let mut bm = BMesh::new(py)?;
            let v0 = bm.add_vert(py, [0.0, 0.0, 0.0])?;
            let v1 = bm.add_vert(py, [1.0, 0.0, 0.0])?;
            let v2 = bm.add_vert(py, [1.0, 1.0, 0.0])?;
            let v3 = bm.add_vert(py, [0.0, 1.0, 0.0])?;
            bm.add_face(py, &[v0, v1, v2, v3])?;
            bm.to_mesh(py, &mesh)?;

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
            let mut bm2 = BMesh::new(py)?;
            let foreign = bm2.add_edge(py, v0, v0);
            assert!(
                matches!(foreign, Err(BlError::ValueError(_))),
                "foreign/out-of-range BmVert must yield BlError::ValueError, got {foreign:?}"
            );

            drop(bm); // exercise Drop -> free() explicitly before returning
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn bmesh_stale_vert_rejected() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let mut bm = BMesh::new(py)?;
            // Two coincident verts plus a third; `remove_doubles` welds v1 into v0, freeing a C
            // vertex and bumping the topology generation.
            let v0 = bm.add_vert(py, [0.0, 0.0, 0.0])?;
            let v1 = bm.add_vert(py, [0.0, 0.0, 0.0])?; // coincident with v0
            let _v2 = bm.add_vert(py, [1.0, 0.0, 0.0])?;

            let verts = bm.all_verts(py)?;
            bm.remove_doubles(py, &verts, 0.001)?;

            // Reusing a BmVert captured before that destructive op must be REJECTED with a clean
            // BlError::ValueError — never a use-after-free of the freed C vertex fed into
            // `bm.edges.new`. This is the sibling-token path the original BmGeom guard left open.
            let stale = bm.add_edge(py, v0, v1);
            assert!(
                matches!(stale, Err(BlError::ValueError(_))),
                "a BmVert reused after a destructive op must yield BlError::ValueError, got {stale:?}"
            );

            // The bmesh stays usable via a fresh snapshot / fresh verts at the current generation.
            let v3 = bm.add_vert(py, [1.0, 1.0, 0.0])?;
            let v4 = bm.add_vert(py, [0.0, 1.0, 0.0])?;
            bm.add_edge(py, v3, v4)?;
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn bmesh_ops_edit_chain() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let mesh: Mesh = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "meshes"))?
                .call_method1(intern!(py, "new"), ("OpsQuad",))?
                .extract()?;

            // Base quad (built through the construction API).
            let mut bm = BMesh::new(py)?;
            let v0 = bm.add_vert(py, [0.0, 0.0, 0.0])?;
            let v1 = bm.add_vert(py, [1.0, 0.0, 0.0])?;
            let v2 = bm.add_vert(py, [1.0, 1.0, 0.0])?;
            let v3 = bm.add_vert(py, [0.0, 1.0, 0.0])?;
            bm.add_face(py, &[v0, v1, v2, v3])?;

            // Extrude the face, then translate only the new verts (the headline chain).
            let faces = bm.all_faces(py)?;
            let extruded = bm.extrude_faces(py, &faces)?;
            bm.translate(py, [0.0, 0.0, 1.0], &extruded.verts(py))?;

            // Bevel all edges.
            let edges = bm.all_edges(py)?;
            let beveled = bm.bevel(py, &edges, 0.1, 2, Affect::Edges)?;
            assert!(!beveled.is_empty(), "bevel should create geometry");

            // Write back and assert the mesh grew beyond the original 4 verts / 1 face.
            bm.to_mesh(py, &mesh)?;
            let bound = mesh.bind(py);
            let n_verts = bound.getattr(intern!(py, "vertices"))?.len()?;
            let n_polys = bound.getattr(intern!(py, "polygons"))?.len()?;
            assert!(n_verts > 4, "editing should add vertices, got {n_verts}");
            assert!(n_polys > 1, "editing should add polygons, got {n_polys}");
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn bmesh_cleanup_chain() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let mesh: Mesh = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "meshes"))?
                .call_method1(intern!(py, "new"), ("CleanupQuad",))?
                .extract()?;

            // Base quad (construction API).
            let mut bm = BMesh::new(py)?;
            let v0 = bm.add_vert(py, [0.0, 0.0, 0.0])?;
            let v1 = bm.add_vert(py, [1.0, 0.0, 0.0])?;
            let v2 = bm.add_vert(py, [1.0, 1.0, 0.0])?;
            let v3 = bm.add_vert(py, [0.0, 1.0, 0.0])?;
            bm.add_face(py, &[v0, v1, v2, v3])?;

            // Triangulate the quad, then recalc normals over the whole mesh.
            let faces = bm.all_faces(py)?;
            let tris = bm.triangulate(py, &faces, QuadMethod::Beauty, NgonMethod::Beauty)?;
            assert!(!tris.is_empty(), "triangulate should create geometry");
            let all = bm.all_faces(py)?;
            bm.recalc_face_normals(py, &all)?;

            // Write back; the quad must have become 2 triangles.
            bm.to_mesh(py, &mesh)?;
            let n_polys = mesh.bind(py).getattr(intern!(py, "polygons"))?.len()?;
            assert_eq!(n_polys, 2, "quad triangulates to 2 tris, got {n_polys}");
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn bmesh_topology_spin() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let mesh: Mesh = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "meshes"))?
                .call_method1(intern!(py, "new"), ("SpinQuad",))?
                .extract()?;

            // Base quad (construction API).
            let mut bm = BMesh::new(py)?;
            let v0 = bm.add_vert(py, [0.0, 0.0, 0.0])?;
            let v1 = bm.add_vert(py, [1.0, 0.0, 0.0])?;
            let v2 = bm.add_vert(py, [1.0, 1.0, 0.0])?;
            let v3 = bm.add_vert(py, [0.0, 1.0, 0.0])?;
            bm.add_face(py, &[v0, v1, v2, v3])?;

            // Spin the profile's vertices around an offset Z axis; it must add geometry.
            let profile = bm.all_verts(py)?;
            let last = bm.spin(
                py,
                &profile,
                [3.0, 0.0, 0.0],
                [0.0, 0.0, 1.0],
                std::f64::consts::PI,
                6,
                false,
            )?;
            assert!(!last.is_empty(), "spin should return final-step geometry");

            bm.to_mesh(py, &mesh)?;
            let n_verts = mesh.bind(py).getattr(intern!(py, "vertices"))?.len()?;
            assert!(n_verts > 4, "spin should add vertices, got {n_verts}");
            Ok(())
        })
    }
}
