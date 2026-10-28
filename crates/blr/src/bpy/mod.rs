//! Low-level bindings for the Python module of Blender ([`bpy`](https://docs.blender.org/api/latest/)).
//!
//! `bpy.data` and the retained `bpy.types` closure are provided by the generated [`blr_sys`]
//! crate. Operators are intentionally not generated; the runtime-owned dispatch behind
//! [`crate::runtime::BlenderOperatorExecutor`] calls `bpy.ops` dynamically with keyword
//! dictionaries. `app`, `context`, and `utils` remain hand-written, and `context`
//! additionally carries a Blender-specific dynamic-member manifest ([`context_manifest`]) for
//! members absent from the RNA `Context` type.
//!
//! This module does not re-export the generated `bpy.types` newtypes and property traits. Name
//! them through the explicit escape hatch, for example
//! `blr::raw::blr_sys::bpy::types::IDMethods`, or through the hand-layer re-exports in
//! [`crate::types`] and [`crate::prelude`].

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
/// Measurement seam for `BLR-PERF-05`, separating dynamic lookup from operator execution.
///
/// Compiled only under `--cfg blr_perf_probe`; its timing helps determine whether resolution
/// caching could materially affect operator calls.
pub mod perf_probe;

// Dynamic `bpy.ops` dispatch is owned by the runtime; these paths keep the crate's call sites.
pub(crate) use crate::runtime::{arguments_to_kwargs, filepath_arg, ops_call, ops_call_neutral};
