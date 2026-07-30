//! RAII wrapper around `bpy.context.temp_override(**overrides)`.
use crate::{bpy, result::Result};
use pyo3::{intern, prelude::*, types::PyDict};

/// RAII guard that enters `bpy.context.temp_override(**overrides)` on construction and exits it on
/// drop. `temp_override` is a Python *method* on `bpy.context` (not an RNA property), so it is
/// reached via `getattr` and driven through `__enter__` / `__exit__`.
///
/// # Drop behaviour
/// Errors raised by `__exit__` cannot be propagated from `Drop`; they are printed to `stderr` as a
/// diagnostic instead. Use [`TempOverride::new`] and check *its* `Result` to detect construction
/// failures; exit errors are reported but otherwise silently swallowed.
#[must_use = "TempOverride must be bound to a variable; dropping it immediately exits the override at once"]
#[repr(transparent)]
pub struct TempOverride {
    inner: Py<PyAny>,
}

impl TempOverride {
    /// Enters a temporary context override built from `overrides`.
    pub fn new<'py>(py: Python<'py>, overrides: &Bound<'py, PyDict>) -> Result<Self> {
        let inner = bpy::context::fn_temp_override(py)?.call((), Some(overrides))?;
        inner.call_method0(intern!(py, "__enter__"))?;
        Ok(Self {
            inner: inner.unbind(),
        })
    }
}

impl Drop for TempOverride {
    fn drop(&mut self) {
        if let Err(err) = Python::attach(|py| -> PyResult<()> {
            self.inner
                .bind(py)
                .call_method1(intern!(py, "__exit__"), (py.None(), py.None(), py.None()))?;
            Ok(())
        }) {
            eprintln!("[blr] TempOverride::drop: __exit__ raised an exception (ignored): {err}");
        }
    }
}
