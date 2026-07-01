//! Runtime integration for the bmesh procedural-construction slice: build a single quad through
//! the public `BMesh` API, write it into a `Mesh` data-block, and assert the resulting geometry.
//!
//! Like the other runtime-proof tests this is `#[ignore]`d because it needs a live embedded `bpy`;
//! run it with `cargo test -p blr --features python -- --ignored` inside the bpy container.

#[cfg(test)]
mod tests {
    use blr::prelude::*;
    use blr::Mesh;
    use pyo3::{intern, prelude::*};

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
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

            // Never-panic guarantee: an out-of-range / foreign BmVert must return
            // BlError::ValueError, not panic. `v0` belongs to `bm`; `bm2` is empty, so index 0 is
            // out of range for it. (This is the Rust-only `resolve` bounds-check branch; the
            // Python harness's duplicate-face case exercises a different path — bmesh's own
            // PyErr propagation.)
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
}
