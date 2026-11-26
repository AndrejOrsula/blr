//! Shared tracing helpers.
//!
//! These helpers redact paths in tracing fields. The application sets up its subscriber,
//! filters and exporters.

mod redacted_path;
pub(crate) use redacted_path::redacted_path;
