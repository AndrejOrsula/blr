//! Raw generated Rust bindings for Blender's Python API (`bpy`).
//!
//! These generated bindings stay close to Blender 5.3.0's RNA API. Edit their inputs, never
//! `generated/blr.rs`; regenerate with the `generate` example. The `python` feature enables
//! the bindings. [`blr`](https://crates.io/crates/blr) provides the checked higher-level API.
//! See `generated/README.md` for the pinned generator and drift procedure.

mod version;
pub use version::BLENDER_VERSION;

#[cfg(feature = "python")]
// Generated API naming and documentation follow the schema; several handwritten lint rules do not apply.
#[allow(
    clippy::iter_not_returning_iterator,
    clippy::missing_errors_doc,
    clippy::must_use_candidate,
    clippy::return_self_not_must_use
)]
mod generated;

#[cfg(feature = "python")]
pub use generated::*;
