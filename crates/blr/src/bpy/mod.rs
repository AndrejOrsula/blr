//! Low-level access to Blender's Python module ([`bpy`](https://docs.blender.org/api/latest/)).
//!
//! Generated [`blr_sys`] bindings provide `bpy.data` and `bpy.types`. Runtime dispatch calls
//! `bpy.ops` dynamically; `app`, `context`, and `utils` are hand-written. `context` also includes
//! a manifest ([`context_manifest`]) for Blender members absent from the RNA type.
//!
//! Use [`crate::raw`] for generated types and traits; see [`crate::types`] and [`crate::prelude`]
//! for the hand-layer API.

pub mod app;
pub mod context;
pub mod context_manifest;
pub mod utils;

// Generated `bpy.data` entry point from `blr_sys`.
/// Re-export of `blr_sys::bpy::data` — `bpy.data` access (data-blocks, collections, etc.).
pub use blr_sys::bpy::data;
// Convenience re-export for the public `blr::bpy::evaluated_depsgraph_get` path.
pub use context::evaluated_depsgraph_get;

#[cfg(blr_perf_probe)]
#[doc(hidden)]
pub mod perf_probe;

// Dynamic `bpy.ops` dispatch is owned by the runtime; these paths keep the crate's call sites.
pub(crate) use crate::runtime::{arguments_to_kwargs, filepath_arg, ops_call, ops_call_neutral};
