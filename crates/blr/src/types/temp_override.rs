//! RAII wrapper around `bpy.context.temp_override(**overrides)`.
use crate::{bpy, error::BlError, result::Result, runtime::SessionAccess};
use pyo3::{intern, prelude::*, types::PyDict};
use std::{
    marker::PhantomData,
    panic::{catch_unwind, AssertUnwindSafe},
    rc::Rc,
    thread::{self, ThreadId},
};

/// A thread-affine context override which must be closed explicitly.
///
/// `TempOverride` stores its Python context manager until [`Self::close`] is called. The close is
/// idempotent and marks the resource closed before invoking Python, so a failing `__exit__` is not
/// retried by a later close or by `Drop`. `Drop` is only a best-effort fallback because Rust cannot
/// return a cleanup error from a destructor.
///
/// The type is deliberately neither [`Send`] nor [`Sync`]. It must be created and closed through
/// the [`SessionAccess`] for the owning Blender thread.
///
/// ```compile_fail
/// use blr::TempOverride;
///
/// fn requires_send<T: Send>() {}
/// requires_send::<TempOverride>();
/// ```
///
/// ```compile_fail
/// use blr::TempOverride;
///
/// fn requires_sync<T: Sync>() {}
/// requires_sync::<TempOverride>();
/// ```
#[must_use = "TempOverride must be explicitly closed or kept alive for best-effort Drop cleanup"]
pub struct TempOverride {
    inner: Option<Py<PyAny>>,
    owner_thread: ThreadId,
    _not_send_sync: PhantomData<Rc<()>>,
}

impl TempOverride {
    /// Enters a temporary context override built from `overrides`.
    pub fn new<'py>(
        access: SessionAccess<'_, 'py>,
        overrides: &Bound<'py, PyDict>,
    ) -> Result<Self> {
        let py = access.raw_python();
        let span = tracing::debug_span!(
            "blr.context.override",
            resource = "temp_override",
            operation = "enter",
            override_count = overrides.len(),
        );
        let _entered = span.enter();
        tracing::debug!("entering temporary context override");
        let inner = bpy::context::fn_temp_override(py)?.call((), Some(overrides))?;
        inner.call_method0(intern!(py, "__enter__"))?;
        tracing::debug!("temporary context override entered");
        Ok(Self {
            inner: Some(inner.unbind()),
            owner_thread: access.owner_thread(),
            _not_send_sync: PhantomData,
        })
    }

    /// Exits the override on its owning thread.
    ///
    /// The state is marked closed before `__exit__` runs. A second call therefore succeeds without
    /// touching Python, while an open resource passed an access from the wrong owner fails before
    /// any Python operation.
    pub fn close(&mut self, access: SessionAccess<'_, '_>) -> Result<()> {
        self.ensure_owner(access)?;
        let Some(inner) = self.inner.take() else {
            return Ok(());
        };

        let py = access.raw_python();
        inner
            .bind(py)
            .call_method1(intern!(py, "__exit__"), (py.None(), py.None(), py.None()))?;
        tracing::debug!(
            resource = "temp_override",
            operation = "exit",
            "temporary context override exited"
        );
        Ok(())
    }

    fn ensure_owner(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let current = thread::current().id();
        if current != self.owner_thread || access.owner_thread() != self.owner_thread {
            return Err(BlError::WrongOwner {
                resource: "TempOverride",
                owner: self.owner_thread,
                current,
            });
        }
        Ok(())
    }
}

impl Drop for TempOverride {
    fn drop(&mut self) {
        // Include owner checks, cleanup, and diagnostics in one unwind boundary: even a panicking
        // tracing subscriber must not turn resource teardown into a destructor panic.
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let Some(inner) = self.inner.take() else {
                return;
            };

            let current = thread::current().id();
            if current != self.owner_thread {
                tracing::warn!(
                    resource = "temp_override",
                    operation = "drop",
                    owner_thread = ?self.owner_thread,
                    current_thread = ?current,
                    "temporary context override dropped from the wrong thread; Python cleanup skipped",
                );
                return;
            }

            match Python::try_attach(|py| {
                inner
                    .bind(py)
                    .call_method1(intern!(py, "__exit__"), (py.None(), py.None(), py.None()))
                    .map(|_| ())
            }) {
                Some(Ok(())) => tracing::debug!(
                    resource = "temp_override",
                    operation = "drop",
                    "temporary context override exited during Drop"
                ),
                Some(Err(error)) => tracing::warn!(
                    resource = "temp_override",
                    operation = "drop",
                    error = %error,
                    "temporary context override cleanup failed during Drop"
                ),
                None => tracing::warn!(
                    resource = "temp_override",
                    operation = "drop",
                    "Python was unavailable; temporary context override cleanup was skipped"
                ),
            }
        }));
    }
}
