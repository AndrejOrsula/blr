//! Crate-private foundation shared by the runtime, the dynamic `bpy` helpers and the hand layer.
//!
//! These modules depend on nothing above [`crate::domain`], so [`crate::runtime`] and
//! [`crate::bpy`] can use them without depending on the session-level helpers in
//! [`crate::utils`]. Their public items keep their `blr::utils::*` and crate-root paths through
//! re-exports.

pub mod error;
pub(crate) mod python_helpers;
pub mod result;
pub mod thread_safety;
