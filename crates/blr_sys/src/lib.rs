//! Raw generated Rust bindings for Blender's Python API (`bpy`).
//!
//! Enable `python` for the Blender 5.3.0 RNA bindings. To change them, edit their inputs
//! and run the `generate` example. See `generated/README.md` for the generator version
//! and checks. [`blr`](https://crates.io/crates/blr) provides the checked API.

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
