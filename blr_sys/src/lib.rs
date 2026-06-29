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
//! Generated against **Blender 5.2 LTS** (`schema/rna_5_2.json`): 1865 newtypes with a
//! trait-supertrait inheritance hierarchy, checked up/downcasts, typed collections, enums
//! (including flag-sets), fixed-size vectors/matrices, and operators. The generated bindings
//! live behind the `python` feature (off by default so the workspace builds without a Python
//! toolchain). Regenerate via the `generate` example — see `generated/README.md`.
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(feature = "python")]
mod generated;

#[cfg(feature = "python")]
pub use generated::*;
