//! Generated raw bindings for Blender's `bpy`.
//!
//! `build.rs` stages the packaged artifact from `generated/blr.rs` into `OUT_DIR`;
//! this module includes it. Regenerate via the `generate` example after updating the
//! pinned schema or `pyo3_bindgen`, then run the opt-in drift test with
//! `BLR_CHECK_GENERATED=1`.
include!(concat!(env!("OUT_DIR"), "/blr.rs"));
