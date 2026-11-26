//! Build procedural meshes with Blender's `bmesh` module.
//!
//! `bmesh` is a separate C Python module without an RNA schema, so `pyo3_bindgen` does not generate
//! bindings for it. This module calls its dynamic Python API directly.
//!
//! [`BMesh`] owns the C memory allocated by `bmesh.new()`. Call [`BMesh::close`] to release it, or
//! use [`BMesh::with`] to close it after a callback. Both report errors from `free()`. [`Drop`] is a
//! best-effort fallback that logs and skips cleanup off the owner thread or after runtime
//! invalidation. It cannot report cleanup errors. Build geometry with [`BMesh::add_vert`], [`BMesh::add_edge`] and
//! [`BMesh::add_face`], then write it to an existing [`blr_sys::bpy::types::Mesh`] data-block with
//! [`BMesh::to_mesh`]. Each added vertex is returned as an opaque [`BmVert`] token.

mod owned;
pub use owned::{BMesh, BmGeom, BmVert, ElementCounts};

mod ops;
pub use ops::{
    Affect, BoundaryTear, DeleteContext, FaceSplit, LeftoverVerts, NgonMethod, QuadMethod, SpinCopy,
};

mod bmesh_scope;
pub use bmesh_scope::BMeshScope;
