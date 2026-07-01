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
use pyo3::{
    intern,
    prelude::*,
    types::{PyDict, PyList},
};
use std::collections::HashSet;

mod ops;
pub use ops::{Affect, DeleteContext, NgonMethod, QuadMethod};

/// Partitions an iterable of bmesh elements into a [`BmGeom`] by element kind, deduping by wrapper
/// identity (`as_ptr`). Shared by every operator that returns geometry: it collapses each op's
/// dict-of-lists result (whatever keys it uses) into one uniform set. Elements of no known kind are
/// ignored.
fn partition<'py>(
    py: Python<'py>,
    elems: impl IntoIterator<Item = Bound<'py, PyAny>>,
) -> Result<BmGeom> {
    let types = py
        .import(intern!(py, "bmesh"))?
        .getattr(intern!(py, "types"))?;
    let vert_ty = types.getattr(intern!(py, "BMVert"))?;
    let edge_ty = types.getattr(intern!(py, "BMEdge"))?;
    let face_ty = types.getattr(intern!(py, "BMFace"))?;
    let mut geom = BmGeom::default();
    let mut seen: HashSet<usize> = HashSet::new();
    for elem in elems {
        // Dedup by wrapper pointer. bmesh caches one Python wrapper per element and returns that
        // same object across every key of a result dict, so a multi-key op (e.g. subdivide_edges'
        // overlapping geom_inner/geom_split/geom) yields the SAME `as_ptr()` for a repeated element
        // and this collapses the duplicates. (Verified in Blender 5.2: two wrappers of one element
        // share both `id()` and `hash()`; the raw subdivide result of 438 handles dedups to 210.)
        if !seen.insert(elem.as_ptr() as usize) {
            continue;
        }
        if elem.is_instance(&vert_ty)? {
            geom.verts.push(elem.unbind());
        } else if elem.is_instance(&edge_ty)? {
            geom.edges.push(elem.unbind());
        } else if elem.is_instance(&face_ty)? {
            geom.faces.push(elem.unbind());
        }
    }
    Ok(geom)
}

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

    /// Creates a bmesh populated from an existing mesh data-block, ready for editing
    /// (`bmesh.new(); bm.from_mesh(mesh)`).
    ///
    /// Geometry loaded this way is reached through the [`BmGeom`] selectors
    /// ([`BMesh::all_faces`] etc.), not through [`BmVert`] (which is only for `add_vert`).
    pub fn from_mesh(py: Python, mesh: &Mesh) -> Result<BMesh> {
        let obj = py
            .import(intern!(py, "bmesh"))?
            .call_method0(intern!(py, "new"))?;
        obj.call_method1(intern!(py, "from_mesh"), (mesh.bind(py),))?;
        Ok(BMesh {
            obj: obj.unbind(),
            verts: Vec::new(),
        })
    }
}

/// An owned, heterogeneous set of bmesh elements (verts, edges, faces).
///
/// Produced by the whole-collection selectors ([`BMesh::all_verts`] etc.) and returned by the
/// editing operators; passed back into operators to chain edits. Holds `Py<PyAny>` handles
/// (GIL-independent). It is a **snapshot** of live element handles at the moment it was built — it
/// does not track later topology changes, so an operator that deletes elements can leave a
/// previously captured `BmGeom` holding stale handles (using them is a `bmesh` error surfaced as
/// [`BlError`], never a panic).
#[derive(Default)]
pub struct BmGeom {
    verts: Vec<Py<PyAny>>,
    edges: Vec<Py<PyAny>>,
    faces: Vec<Py<PyAny>>,
}

impl BmGeom {
    /// A subset containing only this set's vertices (chainable into an operator).
    pub fn verts(&self, py: Python) -> BmGeom {
        BmGeom {
            verts: self.verts.iter().map(|h| h.clone_ref(py)).collect(),
            edges: Vec::new(),
            faces: Vec::new(),
        }
    }

    /// A subset containing only this set's edges.
    pub fn edges(&self, py: Python) -> BmGeom {
        BmGeom {
            verts: Vec::new(),
            edges: self.edges.iter().map(|h| h.clone_ref(py)).collect(),
            faces: Vec::new(),
        }
    }

    /// A subset containing only this set's faces.
    pub fn faces(&self, py: Python) -> BmGeom {
        BmGeom {
            verts: Vec::new(),
            edges: Vec::new(),
            faces: self.faces.iter().map(|h| h.clone_ref(py)).collect(),
        }
    }

    /// Element counts as `(n_verts, n_edges, n_faces)`.
    pub fn counts(&self) -> (usize, usize, usize) {
        (self.verts.len(), self.edges.len(), self.faces.len())
    }

    /// True when the set holds no elements of any kind.
    pub fn is_empty(&self) -> bool {
        self.verts.is_empty() && self.edges.is_empty() && self.faces.is_empty()
    }

    /// This set's vertices as bound handles, for building a `bmesh.ops` argument list.
    fn verts_bound<'py>(&self, py: Python<'py>) -> Vec<Bound<'py, PyAny>> {
        self.verts.iter().map(|h| h.bind(py).clone()).collect()
    }

    /// This set's edges as bound handles.
    fn edges_bound<'py>(&self, py: Python<'py>) -> Vec<Bound<'py, PyAny>> {
        self.edges.iter().map(|h| h.bind(py).clone()).collect()
    }

    /// This set's faces as bound handles.
    fn faces_bound<'py>(&self, py: Python<'py>) -> Vec<Bound<'py, PyAny>> {
        self.faces.iter().map(|h| h.bind(py).clone()).collect()
    }

    /// Every element across all kinds as bound handles (verts, then edges, then faces).
    fn all<'py>(&self, py: Python<'py>) -> Vec<Bound<'py, PyAny>> {
        self.verts
            .iter()
            .chain(&self.edges)
            .chain(&self.faces)
            .map(|h| h.bind(py).clone())
            .collect()
    }
}

impl BMesh {
    /// Snapshots a live bmesh collection (`bm.<coll>`, e.g. `"verts"`) into owned handles.
    fn snapshot(&self, py: Python, coll: &str) -> Result<Vec<Py<PyAny>>> {
        let collection = self.obj.bind(py).getattr(coll)?;
        let mut out = Vec::new();
        for elem in collection.try_iter()? {
            out.push(elem?.unbind());
        }
        Ok(out)
    }

    /// All vertices currently in the bmesh, as a [`BmGeom`] (`list(bm.verts)`).
    pub fn all_verts(&self, py: Python) -> Result<BmGeom> {
        Ok(BmGeom {
            verts: self.snapshot(py, "verts")?,
            edges: Vec::new(),
            faces: Vec::new(),
        })
    }

    /// All edges currently in the bmesh, as a [`BmGeom`] (`list(bm.edges)`).
    pub fn all_edges(&self, py: Python) -> Result<BmGeom> {
        Ok(BmGeom {
            verts: Vec::new(),
            edges: self.snapshot(py, "edges")?,
            faces: Vec::new(),
        })
    }

    /// All faces currently in the bmesh, as a [`BmGeom`] (`list(bm.faces)`).
    pub fn all_faces(&self, py: Python) -> Result<BmGeom> {
        Ok(BmGeom {
            verts: Vec::new(),
            edges: Vec::new(),
            faces: self.snapshot(py, "faces")?,
        })
    }

    /// Calls a geometry-returning `bmesh.ops` operator and normalizes its result dict into one
    /// [`BmGeom`]. The bmesh is passed as the first positional arg; `kwargs` carries the rest.
    fn run_op_returning(&self, py: Python, name: &str, kwargs: &Bound<PyDict>) -> Result<BmGeom> {
        let ops = py
            .import(intern!(py, "bmesh"))?
            .getattr(intern!(py, "ops"))?;
        let result = ops.call_method(name, (self.obj.bind(py),), Some(kwargs))?;
        let dict = result.cast_into::<PyDict>().map_err(|e| {
            BlError::TypeError(format!("bmesh.ops.{name} did not return a dict: {e}"))
        })?;
        let mut all: Vec<Bound<PyAny>> = Vec::new();
        for (_key, value) in dict.iter() {
            // Harvest only list-valued entries. Some ops (e.g. triangulate) also return dict-valued
            // metadata (face_map / face_map_double) whose iteration would yield spurious "result"
            // elements; those are not geometry, so skip any non-list value.
            if value.is_instance_of::<PyList>() {
                for elem in value.try_iter()? {
                    all.push(elem?);
                }
            }
        }
        partition(py, all)
    }

    /// Calls an in-place `bmesh.ops` operator (one that returns no geometry, e.g. translate/delete).
    fn run_op_inplace(&self, py: Python, name: &str, kwargs: &Bound<PyDict>) -> Result<()> {
        let ops = py
            .import(intern!(py, "bmesh"))?
            .getattr(intern!(py, "ops"))?;
        ops.call_method(name, (self.obj.bind(py),), Some(kwargs))?;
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
