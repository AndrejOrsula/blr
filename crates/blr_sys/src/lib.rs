//! Raw generated Rust bindings for Blender's Python API (`bpy`).
//!
//! Enable `python` for the Blender 5.3.0 RNA bindings. The package ships the committed bindings;
//! regenerating them needs a repository checkout and the pinned generator described in the
//! [regeneration guide](https://github.com/AndrejOrsula/blr/blob/main/crates/blr_sys/generated/README.md).
//! [`blr`](https://crates.io/crates/blr) provides the checked API.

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
