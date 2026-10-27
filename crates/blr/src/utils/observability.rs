//! Shared helpers for the crate's tracing contract.
//!
//! The span/event surface emitted by this crate is a tested contract
//! (`tests/tracing_contract.rs`). This module owns the pieces of that contract that need real
//! code: currently the sanctioned path-redaction helper. Subscriber, filtering, and export
//! policy stay with the consuming application; nothing here installs a subscriber.

mod redacted_path;
pub(crate) use redacted_path::redacted_path;
