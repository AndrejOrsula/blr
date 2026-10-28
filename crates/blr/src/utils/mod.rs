//! Various safety and boilerplate-related utilities.
//!
//! `error`, `result` and `thread_safety` are defined in the crate-private foundation layer below
//! the runtime and are re-exported here at their public paths.

pub mod app;
pub(crate) mod macros;
pub(crate) mod numeric;
pub(crate) mod observability;
pub mod python;
pub mod requirements;
#[cfg(test)]
pub(crate) mod test_child;
#[cfg(test)]
pub(crate) mod test_tracing;
pub(crate) mod transaction;
pub mod version;

pub use crate::foundation::error;
pub(crate) use crate::foundation::python_helpers;
pub use crate::foundation::result;
pub use crate::foundation::thread_safety;
