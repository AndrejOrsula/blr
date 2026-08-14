//! Explicit capability for the process-lifetime Blender Python runtime.
//!
//! A [`BlenderSession`] is the hand-layer capability for one embedded Blender runtime. It records
//! the owner thread and validates the runtime once at construction. The capability is deliberately
//! local to the process: it never finalizes or resets Python, and a fresh runtime must be started in
//! a fresh process. This is why live tests run one runtime per subprocess.

use crate::{error::BlError, result::BlResult, utils::thread_safety};
use pyo3::{types::PyModule, Python};
use semver::Version;
use std::{any::Any, cell::Cell, panic::AssertUnwindSafe, rc::Rc, thread::ThreadId};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SessionState {
    Initializing,
    Active,
    Invalidated,
}

/// Complete process-runtime policy behind the public session facade.
///
/// This module deliberately has no reset or finalization transition. Python and Blender are
/// process-lifetime state; an invalidated runtime can only be replaced in a fresh process.
#[derive(Debug)]
struct SessionRuntime {
    owner_thread: ThreadId,
    state: Cell<SessionState>,
}

impl SessionRuntime {
    fn claimed() -> BlResult<Self> {
        let owner_thread = thread_safety::claim_owner()?;
        tracing::debug!(owner_thread = ?owner_thread, "blender session owner claimed");
        Ok(Self {
            owner_thread,
            state: Cell::new(SessionState::Initializing),
        })
    }

    fn initialize() -> BlResult<Self> {
        let runtime = Self::claimed()?;

        if let Err(payload) = std::panic::catch_unwind(AssertUnwindSafe(Python::initialize)) {
            runtime.invalidate();
            return Err(BlError::DependencyError(format!(
                "Unable to initialize the Python interpreter: {}",
                panic_payload_message(payload.as_ref()),
            )));
        }

        let validation = Python::try_attach(|py| runtime.activate(py));
        match validation {
            Some(Ok(())) => Ok(runtime),
            Some(Err(error)) => Err(error),
            None => {
                tracing::debug!("blender session python attachment failed");
                runtime.invalidate();
                Err(interpreter_unavailable())
            }
        }
    }

    fn from_attached(py: Python<'_>) -> BlResult<Self> {
        let runtime = Self::claimed()?;
        runtime.activate(py)?;
        Ok(runtime)
    }

    fn activate(&self, py: Python<'_>) -> BlResult<()> {
        if self.state.get() != SessionState::Initializing {
            return Err(invalidated_runtime());
        }

        match verify_runtime_compatibility(py) {
            Ok(()) => {
                self.state.set(SessionState::Active);
                tracing::info!("blender session activated");
                Ok(())
            }
            Err(error) => {
                // The rejection reason is returned to the caller; this event only preserves the
                // lifecycle context, so the level stays below the invalidation warning.
                tracing::debug!(error = %error, "blender session compatibility rejected");
                self.invalidate();
                Err(error)
            }
        }
    }

    fn ensure_entry(&self) -> BlResult<()> {
        thread_safety::ensure_current_thread(self.owner_thread)?;
        if self.state.get() != SessionState::Active {
            return Err(invalidated_runtime());
        }
        Ok(())
    }

    fn access<'session, 'py>(
        &'session self,
        session: &'session BlenderSession,
        py: Python<'py>,
    ) -> BlResult<SessionAccess<'session, 'py>> {
        self.ensure_entry()?;
        Ok(SessionAccess {
            session,
            py,
            _not_send_sync: std::marker::PhantomData,
        })
    }

    fn with_python<'session, R>(
        &'session self,
        session: &'session BlenderSession,
        f: impl for<'py> FnOnce(SessionAccess<'session, 'py>) -> BlResult<R>,
    ) -> BlResult<R> {
        // The owner/state gate must run before attachment so an invalid capability cannot touch
        // Python even when an interpreter happens to remain attachable.
        self.ensure_entry()?;
        match Python::try_attach(|py| f(self.access(session, py)?)) {
            Some(result) => result,
            None => {
                tracing::debug!("blender session python attachment failed");
                self.invalidate();
                Err(interpreter_unavailable())
            }
        }
    }

    fn verify_compatibility(&self, session: &BlenderSession) -> BlResult<()> {
        self.with_python(session, |access| {
            verify_runtime_compatibility(access.raw_python())
        })
    }

    fn invalidate(&self) {
        // Invalidation is permanent and shared by every session clone, so it owns the single
        // warning even though the triggering error is also returned to the caller.
        if self.state.get() != SessionState::Invalidated {
            tracing::warn!("blender session invalidated");
        }
        self.state.set(SessionState::Invalidated);
    }

    #[must_use]
    fn owner_thread(&self) -> ThreadId {
        self.owner_thread
    }

    #[cfg(test)]
    fn active_for_test(owner_thread: ThreadId) -> Self {
        Self {
            owner_thread,
            state: Cell::new(SessionState::Active),
        }
    }
}

impl Drop for SessionRuntime {
    fn drop(&mut self) {
        // Dropping the last capability clone releases only Rust state (Python is never
        // finalized). Even a panicking tracing subscriber must not turn this teardown into a
        // destructor panic, matching the crate's other Drop diagnostics.
        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let session_state = match self.state.get() {
                SessionState::Initializing => "initializing",
                SessionState::Active => "active",
                SessionState::Invalidated => "invalidated",
            };
            tracing::debug!(session_state, "blender session released");
        }));
    }
}

/// An explicit, validated capability for the process-lifetime Blender runtime.
///
/// `BlenderSession` is backed by reference-counted local state so several sessions and projects
/// can coexist on the original owner thread. The type is intentionally neither [`Send`] nor
/// [`Sync`]. Dropping it only drops Rust capability state; it never finalizes or resets Python.
/// To reset Blender state, run the next runtime in a separate process.
///
/// # Examples
///
/// ```no_run
/// use blr::{BlenderSession, BlendProject, BlResult};
///
/// fn run() -> BlResult<()> {
///     let session = BlenderSession::initialize()?;
///     let _project = BlendProject::empty(&session)?;
///     session.with_python(|access| {
///         let py = access.raw_python();
///         py.import("bpy")?;
///         Ok(())
///     })?;
///     Ok(())
/// }
/// ```
///
/// ```compile_fail
/// use blr::BlenderSession;
///
/// fn requires_send<T: Send>() {}
/// requires_send::<BlenderSession>();
/// ```
///
/// ```compile_fail
/// use blr::BlenderSession;
///
/// fn requires_sync<T: Sync>() {}
/// requires_sync::<BlenderSession>();
/// ```
#[derive(Clone, Debug)]
pub struct BlenderSession {
    runtime: Rc<SessionRuntime>,
}

impl BlenderSession {
    /// Initializes Python, attaches without a panic-producing fallback, and validates Blender.
    ///
    /// `Python::initialize` is the one PyO3 lifecycle operation which may panic. Its panic is
    /// caught and translated to [`BlError`]. After initialization, [`Python::try_attach`] is used
    /// so an unavailable or finalizing interpreter becomes an error rather than a panic.
    ///
    /// Ownership is claimed before Python initialization and is never rolled back if
    /// initialization or validation fails. The runtime is process-lifetime state; use a child
    /// process for a fresh runtime.
    pub fn initialize() -> BlResult<Self> {
        Ok(Self {
            runtime: Rc::new(SessionRuntime::initialize()?),
        })
    }

    /// Creates a session from an already attached Python token.
    ///
    /// The owner-thread check runs before importing `bpy` or reading any Blender state. This is
    /// useful for callers which own the PyO3 initialization/attachment boundary themselves.
    pub fn from_attached(py: Python<'_>) -> BlResult<Self> {
        Ok(Self {
            runtime: Rc::new(SessionRuntime::from_attached(py)?),
        })
    }

    /// Borrows this session through an already attached Python token.
    ///
    /// The current-thread check happens before the token is used. The returned access is tied to
    /// both the session borrow and the Python attachment.
    pub fn access<'session, 'py>(
        &'session self,
        py: Python<'py>,
    ) -> BlResult<SessionAccess<'session, 'py>> {
        self.runtime.access(self, py)
    }

    /// Attaches to Python on the owner thread and passes an owner-checked [`SessionAccess`] to
    /// `f`.
    ///
    /// This method does not initialize Python implicitly. Call [`Self::initialize`] first, or use
    /// [`Self::from_attached`] when the embedding application owns initialization.
    pub fn with_python<'session, R>(
        &'session self,
        f: impl for<'py> FnOnce(SessionAccess<'session, 'py>) -> BlResult<R>,
    ) -> BlResult<R> {
        self.runtime.with_python(self, f)
    }

    /// Returns the thread which owns this session and its Blender runtime.
    #[must_use]
    pub fn owner_thread(&self) -> ThreadId {
        self.runtime.owner_thread()
    }

    /// Revalidates the runtime through the same lifecycle interface used by normal context entry.
    pub(crate) fn verify_compatibility(&self) -> BlResult<()> {
        self.runtime.verify_compatibility(self)
    }
}

/// A borrowed, owner-checked view of Python for one [`BlenderSession`].
///
/// This is intentionally a capability wrapper, not a safe replacement for PyO3. Calling
/// [`raw_python`](Self::raw_python) explicitly opts into the raw `Python`/`blr_sys` layer for the
/// duration of the borrow. The access is neither [`Send`] nor [`Sync`].
///
/// ```compile_fail
/// use blr::runtime::SessionAccess;
///
/// fn requires_send<T: Send>() {}
/// requires_send::<SessionAccess<'static, 'static>>();
/// ```
///
/// ```compile_fail
/// use blr::runtime::SessionAccess;
///
/// fn requires_sync<T: Sync>() {}
/// requires_sync::<SessionAccess<'static, 'static>>();
/// ```
#[derive(Clone, Copy)]
pub struct SessionAccess<'session, 'py> {
    session: &'session BlenderSession,
    py: Python<'py>,
    _not_send_sync: std::marker::PhantomData<Rc<()>>,
}

impl<'session, 'py> SessionAccess<'session, 'py> {
    /// Returns the raw PyO3 token for explicitly raw `bpy`, `blr_sys`, or PyO3 operations.
    #[must_use]
    pub const fn raw_python(&self) -> Python<'py> {
        self.py
    }

    /// Returns the session owner for diagnostics without touching Python.
    #[must_use]
    pub fn owner_thread(&self) -> ThreadId {
        self.session.owner_thread()
    }
}

fn verify_runtime_compatibility(py: Python<'_>) -> BlResult<()> {
    let min_python = Version::new(3, 10, 0);
    let required_bpy = Version::new(5, 2, 0);

    let python_info = py.version_info();
    let python_version = Version::new(
        u64::from(python_info.major),
        u64::from(python_info.minor),
        u64::from(python_info.patch),
    );
    if python_version < min_python {
        return Err(BlError::DependencyError(format!(
            "The Python module of Blender (`bpy`) requires CPython >=3.10 but the current version is \"{python_version}\""
        )));
    }

    PyModule::import(py, "bpy").map_err(|error| {
        BlError::DependencyError(format!(
            "Unable to import the Python module of Blender (`bpy`): {error}"
        ))
    })?;

    let actual_bpy = crate::utils::version::bpy_version_raw(py)?;
    if actual_bpy != required_bpy {
        return Err(BlError::DependencyError(format!(
            "The required version of the Python module of Blender (`bpy`) is exactly \"5.2.0\" but the current version is \"{actual_bpy}\""
        )));
    }

    Ok(())
}

fn invalidated_runtime() -> BlError {
    BlError::DependencyError(
        "Blender runtime session is invalidated; start a fresh process to create another session."
            .to_owned(),
    )
}

fn interpreter_unavailable() -> BlError {
    BlError::DependencyError(
        "Unable to attach to the initialized Python interpreter; the Blender runtime session is invalidated."
            .to_owned(),
    )
}

fn panic_payload_message(payload: &(dyn Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<String>() {
        return message.clone();
    }
    if let Some(message) = payload.downcast_ref::<&str>() {
        return (*message).to_string();
    }

    "unknown panic payload".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, process::Command, thread};

    fn active_test_session() -> BlenderSession {
        BlenderSession {
            runtime: Rc::new(SessionRuntime::active_for_test(thread::current().id())),
        }
    }

    fn run_child(test_name: &str, variable: &str) {
        let status = Command::new(std::env::current_exe().expect("test binary path"))
            .arg(test_name)
            .arg("--nocapture")
            .env(variable, "1")
            .status()
            .expect("child test process should start");
        assert!(status.success(), "child test process failed: {status}");
    }

    #[test]
    fn wrong_thread_is_rejected_before_python_access() {
        const CHILD: &str = "BLR_SESSION_WRONG_THREAD_CHILD";
        if std::env::var_os(CHILD).is_some() {
            thread_safety::claim_owner().expect("test thread should claim the owner");
            let result = std::thread::spawn(|| {
                matches!(BlenderSession::initialize(), Err(BlError::ValueError(_)))
            })
            .join()
            .expect("wrong-thread probe should not panic");
            assert!(result);
            return;
        }

        run_child("wrong_thread_is_rejected_before_python_access", CHILD);
    }

    #[test]
    fn runtime_reset_is_process_scoped() {
        const CHILD: &str = "BLR_SESSION_RESET_POLICY_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let owner = thread_safety::claim_owner().expect("child process starts unclaimed");
            assert_eq!(thread_safety::bpy_thread_id(), Some(owner));
            return;
        }

        // A child process starts with a fresh owner registry. There is intentionally no in-process
        // reset API because Python/Blender finalization is not safe for this embedded runtime.
        run_child("runtime_reset_is_process_scoped", CHILD);
    }

    #[test]
    fn invalidation_is_shared_and_blocks_attachment_entry() {
        const CHILD: &str = "BLR_SESSION_INVALIDATION_CHILD";
        if std::env::var_os(CHILD).is_none() {
            run_child("invalidation_is_shared_and_blocks_attachment_entry", CHILD);
            return;
        }

        let session = active_test_session();
        let clone = session.clone();
        let closure_called = Cell::new(false);

        session.runtime.invalidate();
        let result = clone.with_python(|_| {
            closure_called.set(true);
            Ok(())
        });

        assert!(
            matches!(result, Err(BlError::DependencyError(message)) if message.contains("invalidated"))
        );
        assert!(!closure_called.get());
        assert_eq!(clone.runtime.state.get(), SessionState::Invalidated);
    }

    #[test]
    fn lifecycle_is_monotonic_after_invalidation() {
        let session = active_test_session();
        assert_eq!(session.runtime.state.get(), SessionState::Active);
        assert_eq!(session.owner_thread(), thread::current().id());

        session.runtime.invalidate();
        session.runtime.invalidate();

        assert_eq!(session.runtime.state.get(), SessionState::Invalidated);
        assert!(matches!(
            session.runtime.ensure_entry(),
            Err(BlError::DependencyError(message)) if message.contains("fresh process")
        ));
    }

    #[test]
    fn invalidation_and_release_events_are_captured() {
        use crate::utils::test_tracing::with_capture;
        use tracing::Level;

        let ((), log) = with_capture(|| {
            let session = active_test_session();
            session.runtime.invalidate();
            // Idempotent re-invalidation must not emit a second warning.
            session.runtime.invalidate();
            drop(session);
        });

        assert_eq!(
            log.event_messages(),
            ["blender session invalidated", "blender session released"]
        );
        let invalidated = &log.events[0];
        assert_eq!(invalidated.level, Level::WARN);
        assert!(invalidated.fields.is_empty());
        let released = &log.events[1];
        assert_eq!(released.level, Level::DEBUG);
        assert_eq!(released.field_keys(), ["session_state"]);
        assert_eq!(released.field("session_state"), Some("invalidated"));
    }

    /// Installs a fake `bpy` in `sys.modules` reporting `version`, with a
    /// `bpy.ops.test.finished` operator. Only for child-process tests: the fake is
    /// process-global and is deliberately not removed.
    fn install_fake_bpy(py: Python<'_>, version: (u8, u8, u8)) {
        use std::ffi::CString;

        let code = format!(
            "import sys, types\n\
             fake_bpy = types.SimpleNamespace()\n\
             fake_bpy.app = types.SimpleNamespace()\n\
             fake_bpy.app.version = ({}, {}, {})\n\
             fake_bpy.ops = types.SimpleNamespace()\n\
             fake_bpy.ops.test = types.SimpleNamespace()\n\
             fake_bpy.ops.test.finished = lambda **kwargs: {{'FINISHED'}}\n\
             sys.modules['bpy'] = fake_bpy\n",
            version.0, version.1, version.2,
        );
        let code = CString::new(code).expect("fake bpy source has no interior NUL");
        py.run(code.as_c_str(), None, None)
            .expect("fake bpy module must install");
    }

    #[test]
    fn session_lifecycle_events_cover_claim_activation_operator_and_release() {
        use crate::domain::{OperatorArguments, OperatorId, OperatorRequest};
        use crate::runtime::{BlenderOperatorExecutor, OperatorExecutor};
        use crate::utils::test_tracing::with_capture;
        use tracing::Level;

        const CHILD: &str = "BLR_SESSION_TRACE_LIFECYCLE_CHILD";
        if std::env::var_os(CHILD).is_none() {
            run_child(
                "session_lifecycle_events_cover_claim_activation_operator_and_release",
                CHILD,
            );
            return;
        }

        Python::initialize();
        let ((), log) = with_capture(|| {
            Python::attach(|py| {
                install_fake_bpy(py, (5, 2, 0));
                let session =
                    BlenderSession::from_attached(py).expect("fake bpy 5.2.0 must activate");
                session
                    .with_python(|access| {
                        let mut executor = BlenderOperatorExecutor::new(access);
                        let request = OperatorRequest::new(
                            OperatorId::new("test", "finished"),
                            OperatorArguments::new(),
                        );
                        executor
                            .execute(&request)
                            .map(|outcome| assert!(outcome.is_finished()))
                            .map_err(|error| BlError::ValueError(error.to_string()))
                    })
                    .expect("scripted operator must finish");
                drop(session);
            });
        });

        assert_eq!(
            log.event_messages(),
            [
                "blender session owner claimed",
                "blender session activated",
                "dispatching bpy operator",
                "bpy operator returned parsed status",
                "bpy operator completed",
                "blender session released",
            ]
        );
        assert!(log.warn_events().is_empty(), "happy path must not warn");

        let claimed = log.events_named("blender session owner claimed")[0];
        assert_eq!(claimed.level, Level::DEBUG);
        assert_eq!(claimed.field_keys(), ["owner_thread"]);
        let activated = log.events_named("blender session activated")[0];
        assert_eq!(activated.level, Level::INFO);
        assert!(activated.fields.is_empty());
        let released = log.events_named("blender session released")[0];
        assert_eq!(released.field("session_state"), Some("active"));

        // The production executor seam and the dynamic operator seam nest their spans.
        let execute = log.spans_named("blr.operator.execute");
        assert_eq!(execute.len(), 1);
        assert_eq!(execute[0].level, Level::INFO);
        assert_eq!(
            execute[0].field_keys(),
            ["backend", "bpy_module", "bpy_operator", "argument_count"]
        );
        assert_eq!(execute[0].field("backend"), Some("blender"));
        assert_eq!(execute[0].field("bpy_module"), Some("test"));
        assert_eq!(execute[0].field("bpy_operator"), Some("finished"));
        assert_eq!(execute[0].field("argument_count"), Some("0"));
        let ops = log.spans_named("blr.bpy.operator");
        assert_eq!(ops.len(), 1);
        assert_eq!(
            ops[0].field_keys(),
            ["bpy_module", "bpy_operator", "keyword_count"]
        );
        for message in [
            "dispatching bpy operator",
            "bpy operator returned parsed status",
            "bpy operator completed",
        ] {
            assert_eq!(
                log.events_named(message)[0].span.as_deref(),
                Some("blr.bpy.operator"),
                "operator events must be emitted inside the operator span"
            );
        }
    }

    #[test]
    fn session_compatibility_rejection_events_are_captured() {
        use crate::utils::test_tracing::with_capture;
        use tracing::Level;

        const CHILD: &str = "BLR_SESSION_TRACE_REJECTION_CHILD";
        if std::env::var_os(CHILD).is_none() {
            run_child("session_compatibility_rejection_events_are_captured", CHILD);
            return;
        }

        Python::initialize();
        let ((), log) = with_capture(|| {
            Python::attach(|py| {
                install_fake_bpy(py, (4, 5, 0));
                let error =
                    BlenderSession::from_attached(py).expect_err("fake bpy 4.5.0 must be rejected");
                assert!(matches!(error, BlError::DependencyError(_)));
            });
        });

        assert_eq!(
            log.event_messages(),
            [
                "blender session owner claimed",
                "blender session compatibility rejected",
                "blender session invalidated",
                "blender session released",
            ]
        );
        let rejected = log.events_named("blender session compatibility rejected")[0];
        assert_eq!(rejected.level, Level::DEBUG);
        assert_eq!(rejected.field_keys(), ["error"]);
        assert!(rejected.field("error").unwrap().contains("4.5.0"));
        let invalidated = log.events_named("blender session invalidated")[0];
        assert_eq!(invalidated.level, Level::WARN);
        let released = log.events_named("blender session released")[0];
        assert_eq!(released.field("session_state"), Some("invalidated"));
    }
}
