//! RAII wrapper around `bpy.context.temp_override(**overrides)`.
use crate::{
    bpy, error::BlError, result::Result, runtime::SessionAccess, utils::pyx::finish_with_cleanup,
};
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
        if let Err(primary) = inner.call_method0(intern!(py, "__enter__")) {
            // Python's `with` protocol does not call `__exit__` when `__enter__` raises. Blender
            // context managers can nevertheless have changed state before reporting that error,
            // so make one best-effort cleanup attempt and preserve both diagnostics when it also
            // fails. `inner` stays borrowed until this branch returns, preventing Drop from
            // issuing a second exit attempt.
            let cleanup = inner
                .call_method1(intern!(py, "__exit__"), (py.None(), py.None(), py.None()))
                .map(|_| ())
                .map_err(BlError::from);
            return finish_with_cleanup(Err(BlError::from(primary)), cleanup);
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{runtime::BlenderSession, BlError};
    use std::{ffi::CString, process::Command};

    fn run_child(test_name: &str, variable: &str) {
        let status = Command::new(std::env::current_exe().expect("test binary path"))
            .arg(test_name)
            .arg("--nocapture")
            .env(variable, "1")
            .status()
            .expect("child test process should start");
        assert!(status.success(), "child test process failed: {status}");
    }

    fn install_fake_bpy(py: Python<'_>) -> Result<()> {
        let code = CString::new(
            r#"import sys, types
fake_bpy = types.SimpleNamespace()
fake_bpy.app = types.SimpleNamespace()
fake_bpy.app.version = (5, 2, 0)
fake_bpy.app.handlers = types.SimpleNamespace()
fake_bpy.app.handlers.load_pre = []
fake_bpy.app.handlers.load_post = []
fake_bpy.app.handlers.load_post_fail = []
def persistent(callback):
    callback._bpy_persistent = None
    return callback
fake_bpy.app.handlers.persistent = persistent
class FakeOverride:
    def __init__(self, context):
        self.context = context
    def __enter__(self):
        self.context.enter_calls += 1
        if self.context.fail_enter:
            raise RuntimeError('injected enter failure')
    def __exit__(self, exc_type, exc_value, traceback):
        self.context.exit_calls += 1
        if self.context.fail_exit:
            raise RuntimeError('injected exit failure')
class FakeContext:
    def __init__(self):
        self.enter_calls = 0
        self.exit_calls = 0
        self.fail_enter = True
        self.fail_exit = True
    def temp_override(self, **kwargs):
        return FakeOverride(self)
fake_bpy.context = FakeContext()
sys.modules['bpy'] = fake_bpy
"#,
        )
        .expect("fake bpy source has no interior NUL");
        py.run(code.as_c_str(), None, None).map_err(BlError::from)
    }

    #[test]
    fn enter_failure_attempts_exit_and_preserves_both_errors() {
        const CHILD: &str = "BLR_TEMP_OVERRIDE_ENTER_FAILURE_CHILD";
        if std::env::var_os(CHILD).is_none() {
            run_child(
                "enter_failure_attempts_exit_and_preserves_both_errors",
                CHILD,
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let overrides = PyDict::new(py);
            let error = match TempOverride::new(access, &overrides) {
                Err(error) => error,
                Ok(_) => panic!("injected __enter__ must fail"),
            };
            match error {
                BlError::PrimaryAndCleanup { primary, cleanup } => {
                    assert!(primary.to_string().contains("injected enter failure"));
                    assert!(cleanup.to_string().contains("injected exit failure"));
                }
                error => panic!("expected primary and cleanup errors, got {error:?}"),
            }
            let context = py.import("bpy")?.getattr("context")?;
            assert_eq!(context.getattr("enter_calls")?.extract::<usize>()?, 1);
            assert_eq!(context.getattr("exit_calls")?.extract::<usize>()?, 1);

            context.setattr("fail_enter", false)?;
            let mut guard = TempOverride::new(access, &overrides).map_err(|error| {
                BlError::ValueError(format!("unexpected enter failure: {error}"))
            })?;
            let exit_error = match guard.close(access) {
                Err(error) => error,
                Ok(()) => panic!("injected __exit__ must fail after successful __enter__"),
            };
            assert!(exit_error.to_string().contains("injected exit failure"));
            assert_eq!(context.getattr("enter_calls")?.extract::<usize>()?, 2);
            assert_eq!(context.getattr("exit_calls")?.extract::<usize>()?, 2);
            Ok(())
        })
        .expect("TempOverride enter-failure child must complete");
    }
}
