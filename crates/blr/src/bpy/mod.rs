//! Low-level bindings for the Python module of Blender ([`bpy`](https://docs.blender.org/api/latest/)).
//!
//! `bpy.data` and the retained `bpy.types` closure are provided by the generated [`blr_sys`]
//! crate. Operators are intentionally not generated; this module calls `bpy.ops` dynamically
//! with keyword dictionaries. `app`, `context`, and `utils` remain hand-written, and `context`
//! additionally carries a Blender-specific dynamic-member manifest ([`context_manifest`]) for
//! members absent from the RNA `Context` type.

pub mod app;
pub mod context;
pub mod context_manifest;
pub mod utils;

// Generated entry point + newtypes from `blr_sys`.
/// Re-export of `blr_sys::bpy::data` — `bpy.data` access (data-blocks, collections, etc.).
pub use blr_sys::bpy::data;
pub use blr_sys::bpy::types::*;
// Convenience re-export for the public `blr::bpy::evaluated_depsgraph_get` path.
pub use context::evaluated_depsgraph_get;

mod operator;
#[cfg(blr_perf_probe)]
#[doc(hidden)]
/// Measurement seam for `BLR-PERF-05`, separating dynamic lookup from operator execution.
///
/// Compiled only under `--cfg blr_perf_probe`; its timing helps determine whether resolution
/// caching could materially affect operator calls.
pub mod perf_probe;

pub(crate) use operator::{filepath_arg, ops_call, ops_call_neutral};
