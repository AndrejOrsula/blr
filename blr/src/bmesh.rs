//! Procedural mesh construction via Blender's `bmesh` module.
//!
//! Unlike every other `blr` ergonomics slice, `bmesh` is not a generated `blr_sys` newtype:
//! `bmesh` is a separate C Python module (`import bmesh`) with no RNA schema, so `pyo3_bindgen`
//! emits no bindings for it. This module is therefore hand-written over the dynamic Python API.
//!
//! [`BMesh`] is an RAII handle: `bmesh.new()` allocates C memory that must be released with
//! `free()`, which happens in [`Drop`]. Build geometry incrementally with [`BMesh::add_vert`],
//! [`BMesh::add_edge`] and [`BMesh::add_face`] (each vertex handed back as an opaque [`BmVert`]
//! token), then write it into an existing [`Mesh`] data-block with [`BMesh::to_mesh`].
use crate::{error::BlError, result::Result};
use blr_sys::bpy::types::Mesh;
use pyo3::{intern, prelude::*};

/// An opaque, `Copy` handle to a vertex created in a [`BMesh`].
///
/// Returned by [`BMesh::add_vert`] and passed back to [`BMesh::add_edge`] / [`BMesh::add_face`].
/// It is an index into the owning `BMesh`. A token that is out of range for the `BMesh` it is used
/// with — e.g. one from a different, smaller `BMesh` — returns [`BlError::ValueError`]; a token is
/// never a panic or undefined-behaviour risk. Detection is by bounds only: a foreign token whose
/// index happens to be in range resolves to a valid-but-unintended vertex.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BmVert(usize);

/// An RAII wrapper over a `bmesh.new()` object for procedural mesh construction.
///
/// Freed automatically on drop. See the [module docs](self) for the lifecycle.
pub struct BMesh {
    /// The object returned by `bmesh.new()`. `Py` (not a borrowed `Bound`) so `Drop` can
    /// re-acquire the GIL and call `free()`.
    obj: Py<PyAny>,
    /// The `BMVert` Python handles created so far; a [`BmVert`] is an index into this vector.
    verts: Vec<Py<PyAny>>,
}

impl BMesh {
    /// Creates a new, empty bmesh (`bmesh.new()`).
    pub fn new(py: Python) -> Result<BMesh> {
        let obj = py
            .import(intern!(py, "bmesh"))?
            .call_method0(intern!(py, "new"))?
            .unbind();
        Ok(BMesh {
            obj,
            verts: Vec::new(),
        })
    }

    /// Adds a vertex at `co` and returns its handle (`bm.verts.new(co)`).
    pub fn add_vert(&mut self, py: Python, co: [f64; 3]) -> Result<BmVert> {
        let vert = self
            .obj
            .bind(py)
            .getattr(intern!(py, "verts"))?
            .call_method1(intern!(py, "new"), (co,))?
            .unbind();
        let index = self.verts.len();
        self.verts.push(vert);
        Ok(BmVert(index))
    }

    /// Resolves a [`BmVert`] token to its stored `BMVert` handle, bounds-checked.
    ///
    /// An out-of-range index (a stale or foreign `BmVert`) yields [`BlError::ValueError`]
    /// rather than a panic.
    fn resolve<'py>(&self, py: Python<'py>, v: BmVert) -> Result<Bound<'py, PyAny>> {
        self.verts
            .get(v.0)
            .map(|handle| handle.bind(py).clone())
            .ok_or_else(|| {
                BlError::ValueError(format!(
                    "BmVert index {} is out of range for this BMesh ({} verts)",
                    v.0,
                    self.verts.len()
                ))
            })
    }

    /// Adds an edge between two vertices (`bm.edges.new((a, b))`).
    pub fn add_edge(&mut self, py: Python, a: BmVert, b: BmVert) -> Result<()> {
        let a = self.resolve(py, a)?;
        let b = self.resolve(py, b)?;
        self.obj
            .bind(py)
            .getattr(intern!(py, "edges"))?
            .call_method1(intern!(py, "new"), ((a, b),))?;
        Ok(())
    }

    /// Adds a face from three or more vertices (`bm.faces.new((v, ...))`).
    pub fn add_face(&mut self, py: Python, verts: &[BmVert]) -> Result<()> {
        let handles = verts
            .iter()
            .map(|&v| self.resolve(py, v))
            .collect::<Result<Vec<_>>>()?;
        self.obj
            .bind(py)
            .getattr(intern!(py, "faces"))?
            .call_method1(intern!(py, "new"), (handles,))?;
        Ok(())
    }

    /// Writes the bmesh geometry into an existing mesh data-block (`bm.to_mesh(mesh)`).
    ///
    /// Takes `&self` so the free-on-drop still runs afterward. The mesh is a valid data-block
    /// after this call; Blender computes normals from the geometry, so no explicit recalculation
    /// is needed for basic construction.
    pub fn to_mesh(&self, py: Python, mesh: &Mesh) -> Result<()> {
        self.obj
            .bind(py)
            .call_method1(intern!(py, "to_mesh"), (mesh.bind(py),))?;
        Ok(())
    }
}

impl Drop for BMesh {
    fn drop(&mut self) {
        // `Python::attach` is re-entrant in pyo3, so acquiring the GIL here is safe even when it
        // is already held (the normal case). A `free()` error cannot be surfaced from `drop`, so
        // it is swallowed.
        Python::attach(|py| {
            let _ = self.obj.bind(py).call_method0(intern!(py, "free"));
        });
    }
}
