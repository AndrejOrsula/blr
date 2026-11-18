//! Result type aliases for `blr` operations.
use crate::foundation::error::BlError;
use std::result;

/// Result wrapper for [`crate::BlError`].
pub type BlResult<T> = result::Result<T, BlError>;

/// Crate-local alias for `BlResult`.
pub(crate) type Result<T> = BlResult<T>;
