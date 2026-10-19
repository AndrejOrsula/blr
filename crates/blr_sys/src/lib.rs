//! Raw generated Rust bindings for Blender's Python API (`bpy`).
//!
//! These bindings are produced by `pyo3_bindgen` from the pinned Blender RNA schema
//! (`schema/rna_5_2.json`) and intentionally stay close to the Python API. They are
//! **generated, never hand-edited** — regenerate via the `generate` example. The
//! higher-level [`blr`](https://crates.io/crates/blr) crate wraps these with idiomatic,
//! sim/robotics-facing ergonomics (typed math, downcasts, workflow helpers).
//!
//! ## Status
//!
//! Generated against **Blender 5.2 LTS** (`schema/rna_5_2.json`). The schema contains 1,865
//! RNA types and 2,491 operators; the packaged artifact deliberately retains the 215-class
//! closure reached by the hand-written `blr` layer and committed `blr`/`blr_sys` tests, 427
//! enums, checked inheritance casts, typed collections, and fixed-size arrays. Operators are
//! omitted and called dynamically by `blr`. The generated bindings live behind the `python`
//! feature. Regenerate via the `generate` example — see `generated/README.md`.

/// Blender release whose RNA schema generated these bindings, as `(major, minor, patch)`.
///
/// `blr` accepts exactly this `bpy` version at runtime, and the provenance contract checks it
/// against `generated/provenance.json` and the pinned RNA schema.
pub const BLENDER_VERSION: (u64, u64, u64) = (5, 2, 2);

#[cfg(feature = "python")]
// Generated collection wrappers name their eager `Vec` collector `iter`, and generated accessors
// follow the schema rather than hand-written `#[must_use]` and `# Errors` documentation policy.
#[allow(
    clippy::iter_not_returning_iterator,
    clippy::missing_errors_doc,
    clippy::must_use_candidate,
    clippy::return_self_not_must_use
)]
mod generated;

#[cfg(feature = "python")]
pub use generated::*;
