//! Untimed runtime ordering oracle for node item key validity.
//!
//! The Python/session ordering oracle is separate from the Python-free map measurement seam.

use crate::result;
use pyo3::Python;

/// Runs only in a fresh child; never executes timing loops or imports real Blender.
pub fn raw_stale_before_python_runtime_oracle(py: Python<'_>) -> result::Result<()> {
    super::identity::stale_key_runtime_oracle_impl(py)
}
