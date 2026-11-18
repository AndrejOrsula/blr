//! Procedural mesh construction via Blender's `bmesh` module.
//!
//! Unlike every other `blr` ergonomics slice, `bmesh` is not a generated `blr_sys` newtype:
//! `bmesh` is a separate C Python module (`import bmesh`) with no RNA schema, so `pyo3_bindgen`
//! emits no bindings for it. This module is therefore hand-written over the dynamic Python API.
//!
//! [`BMesh`] owns C memory that `bmesh.new()` allocates and `free()` releases. Release it
//! explicitly with [`BMesh::close`], or scope it with [`BMesh::with`], which closes it after the
//! callback; both report a failed `free()`. [`Drop`] is only a best-effort fallback: it logs and
//! skips cleanup on a thread other than the owner or after runtime invalidation, and it never
//! reports an error. Build geometry incrementally with [`BMesh::add_vert`],
//! [`BMesh::add_edge`] and [`BMesh::add_face`] (each vertex handed back as an opaque [`BmVert`]
//! token), then write it into an existing [`blr_sys::bpy::types::Mesh`] data-block with [`BMesh::to_mesh`].

mod owned;
pub use owned::{BMesh, BmGeom, BmVert, ElementCounts};

mod ops;
pub use ops::{
    Affect, BoundaryTear, DeleteContext, FaceSplit, LeftoverVerts, NgonMethod, QuadMethod, SpinCopy,
};

mod bmesh_scope;
pub use bmesh_scope::BMeshScope;
