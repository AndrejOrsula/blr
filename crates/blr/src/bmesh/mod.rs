//! Procedural mesh construction via Blender's `bmesh` module.
//!
//! Unlike every other `blr` ergonomics slice, `bmesh` is not a generated `blr_sys` newtype:
//! `bmesh` is a separate C Python module (`import bmesh`) with no RNA schema, so `pyo3_bindgen`
//! emits no bindings for it. This module is therefore hand-written over the dynamic Python API.
//!
//! [`BMesh`] is an RAII handle: `bmesh.new()` allocates C memory that must be released with
//! `free()`, which happens in [`Drop`]. Build geometry incrementally with [`BMesh::add_vert`],
//! [`BMesh::add_edge`] and [`BMesh::add_face`] (each vertex handed back as an opaque [`BmVert`]
//! token), then write it into an existing [`blr_sys::bpy::types::Mesh`] data-block with [`BMesh::to_mesh`].

mod owned;
pub use owned::{BMesh, BmGeom, BmVert};

mod ops;
pub use ops::{Affect, DeleteContext, NgonMethod, QuadMethod};

mod bmesh_scope;
pub use bmesh_scope::BMeshScope;
