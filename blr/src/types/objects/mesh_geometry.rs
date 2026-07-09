//! Geometry-readback ergonomics for the generated [`Mesh`] newtype.
//!
//! [`MeshGeometryExt`] reads a mesh's vertex positions, normals, triangulated faces, and polygon
//! indices back into Rust. It works on any [`Mesh`] — including the modifier/geometry-nodes result
//! from [`crate::ObjectExt::evaluated_mesh`] / [`crate::ObjectExt::with_evaluated_mesh`], which is
//! the point: build geometry procedurally, then inspect the evaluated output.
//!
//! Bulk reads use bpy's `foreach_get` fast path. `foreach_get` fills a *pre-sized Python buffer in
//! place* — a Rust `Vec` handed to it is not filled — so an `array.array` is allocated, filled, and
//! extracted. Positions/normals are in mesh-local space; multiply by the object's `matrix_world`
//! for world space.
//!
//! # Example
//!
//! ```no_run
//! use blr::prelude::*;
//! use blr::Object;
//!
//! pyo3::Python::initialize();
//! pyo3::Python::attach(|py| -> BlResult<()> {
//!     let _blend = BlendProject::empty(py)?;
//!     let cube = Object::new_mesh_primitive_cube(py, 1.0, true, [0.0; 3], [0.0; 3], [1.0; 3])?;
//!     let depsgraph = blr::bpy::evaluated_depsgraph_get(py)?;
//!     let evaluated = cube.evaluated_mesh(py, &depsgraph)?;
//!     let positions = evaluated.positions(py)?;
//!     let _normals = evaluated.normals(py)?;
//!     let _tris = evaluated.triangles(py)?;
//!     let _faces = evaluated.polygon_indices(py)?;
//!     println!("{} vertices", positions.len());
//!     Ok(())
//! })
//! .unwrap();
//! ```
use blr_sys::bpy::types::Mesh;
use pyo3::prelude::*;
use pyo3::{intern, Bound};

use crate::result::Result;

/// Reads `len` floats from `collection.foreach_get(attr, buf)` via an `array.array('f')` out-buffer
/// (a Rust `Vec` passed to `foreach_get` is not filled in place).
pub(crate) fn foreach_get_f32<'py>(
    collection: &Bound<'py, PyAny>,
    py: Python<'py>,
    attr: &str,
    len: usize,
) -> Result<Vec<f32>> {
    let buf = py
        .import("array")?
        .call_method1(intern!(py, "array"), ("f", vec![0.0f32; len]))?;
    collection.call_method1(intern!(py, "foreach_get"), (attr, &buf))?;
    Ok(buf.extract::<Vec<f32>>()?)
}

/// Reads `len` ints from `collection.foreach_get(attr, buf)` via an `array.array('i')` out-buffer.
fn foreach_get_i32<'py>(
    collection: &Bound<'py, PyAny>,
    py: Python<'py>,
    attr: &str,
    len: usize,
) -> Result<Vec<i32>> {
    let buf = py
        .import("array")?
        .call_method1(intern!(py, "array"), ("i", vec![0i32; len]))?;
    collection.call_method1(intern!(py, "foreach_get"), (attr, &buf))?;
    Ok(buf.extract::<Vec<i32>>()?)
}

/// Geometry-readback ergonomics for the generated [`Mesh`] newtype.
pub trait MeshGeometryExt: Sized {
    /// Vertex positions in mesh-local space (`mesh.vertices.foreach_get("co")`).
    fn positions(&self, py: Python) -> Result<Vec<[f32; 3]>>;
    /// Per-vertex normals in mesh-local space (`mesh.vertices.foreach_get("normal")`).
    ///
    /// Named `normals` (not `vertex_normals`) to avoid shadowing the generated
    /// `MeshMethods::vertex_normals` accessor when both traits are in scope via the prelude.
    fn normals(&self, py: Python) -> Result<Vec<[f32; 3]>>;
    /// Triangulated faces as vertex-index triples. Calls `mesh.calc_loop_triangles()` first, then
    /// reads `mesh.loop_triangles.foreach_get("vertices")`.
    fn triangles(&self, py: Python) -> Result<Vec<[u32; 3]>>;
    /// Per-polygon vertex indices (ngons, variable length) from `mesh.polygons`.
    fn polygon_indices(&self, py: Python) -> Result<Vec<Vec<u32>>>;
}

impl MeshGeometryExt for Mesh {
    fn positions(&self, py: Python) -> Result<Vec<[f32; 3]>> {
        let vertices = self.bind(py).getattr(intern!(py, "vertices"))?;
        let n = vertices.len()?;
        let flat = foreach_get_f32(&vertices, py, "co", n * 3)?;
        Ok(flat.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect())
    }

    fn normals(&self, py: Python) -> Result<Vec<[f32; 3]>> {
        let vertices = self.bind(py).getattr(intern!(py, "vertices"))?;
        let n = vertices.len()?;
        let flat = foreach_get_f32(&vertices, py, "normal", n * 3)?;
        Ok(flat.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect())
    }

    fn triangles(&self, py: Python) -> Result<Vec<[u32; 3]>> {
        let bound = self.bind(py);
        // Populate `loop_triangles` (a no-op if already current).
        bound.call_method0(intern!(py, "calc_loop_triangles"))?;
        let tris = bound.getattr(intern!(py, "loop_triangles"))?;
        let n = tris.len()?;
        let flat = foreach_get_i32(&tris, py, "vertices", n * 3)?;
        Ok(flat
            .chunks_exact(3)
            .map(|c| [c[0] as u32, c[1] as u32, c[2] as u32])
            .collect())
    }

    fn polygon_indices(&self, py: Python) -> Result<Vec<Vec<u32>>> {
        let polygons = self.bind(py).getattr(intern!(py, "polygons"))?;
        let mut faces = Vec::new();
        for polygon in polygons.try_iter()? {
            let indices: Vec<u32> = polygon?.getattr(intern!(py, "vertices"))?.extract()?;
            faces.push(indices);
        }
        Ok(faces)
    }
}
