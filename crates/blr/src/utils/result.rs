//! Result type aliases for `blr` operations.

/// Result wrapper for [`crate::BlError`].
pub type BlResult<T> = std::result::Result<T, crate::BlError>;

/// Crate-local alias for `BlResult`.
pub(crate) type Result<T> = BlResult<T>;
