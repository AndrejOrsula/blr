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
//! Crate scaffolded; the generated artifact ([`generated`]) is a placeholder until the
//! `pyo3_bindgen` external schema-source seam (CR1) lands — see `generated/README.md`
//! and `blr/docs/PYO3_BINDGEN_CHANGE_REQUESTS.md`. Real output: 1865 newtypes + a
//! trait-supertrait hierarchy + typed accessors + enums for Blender 5.2.0 LTS.
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(feature = "python")]
mod generated;

#[cfg(feature = "python")]
pub use generated::*;
