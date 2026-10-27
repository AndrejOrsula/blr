//! Untimed runtime ordering oracle for node item key validity.

/// Runs only in a fresh child; never executes timing loops or imports real Blender.
pub fn raw_stale_before_python_runtime_oracle(py: pyo3::Python<'_>) -> crate::result::Result<()> {
    super::identity::stale_key_runtime_oracle_impl(py)
}
