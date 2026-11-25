//! Explicit capability for the process-lifetime Blender Python runtime.
//!
//! A [`BlenderSession`] is the hand-layer capability for one embedded Blender runtime. It records
//! the owner thread and validates the runtime once at construction. The capability is deliberately
//! local to the process: it never finalizes or resets Python, and a fresh runtime must be started in
//! a fresh process. This is why live tests run one runtime per subprocess.

use crate::foundation::error::BlError;
use crate::foundation::result::BlResult;
use crate::foundation::{python_helpers, thread_safety};
#[cfg(test)]
use pyo3::PyErr;
use pyo3::exceptions::PyAttributeError;
use pyo3::prelude::{Bound, PyAny, PyModule, Python};
use pyo3::types::{PyAnyMethods, PyCFunction, PyDict, PyDictMethods, PyTuple};
use pyo3::{PyResult, intern, pyfunction, wrap_pyfunction};
use semver::Version;
use std::any::Any;
use std::fmt::{Debug, Formatter};
use std::marker::PhantomData;
use std::panic::AssertUnwindSafe;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread::ThreadId;
use std::{fmt, panic, thread};

fn log_compatibility_rejection(error: &BlError) {
    tracing::debug!(
        status = "error",
        category = error.tracing_category(),
        "blender session compatibility rejected"
    );
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SessionState {
    Initializing,
    Active,
    Invalidated,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReadyOwnership {
    /// The epoch was allocated while activating the runtime, before a safe project existed.
    Session,
    /// The epoch is owned by a safe [`crate::BlendProject`] lifecycle operation or attachment.
    Project,
    /// Blender advanced the document through a raw/external load callback.
    External,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TransitionOrigin {
    /// The transition was started by a safe [`crate::BlendProject`] lifecycle operation.
    Project,
    /// The transition was observed from a raw/external Blender load callback.
    External,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ProjectCallbackPhase {
    AwaitingPre,
    Loading,
    Completed,
    Ambiguous,
}

/// State of the Blender document currently exposed by the process runtime.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DocumentState {
    /// A document is loaded; only a project-owned epoch may be used by a matching
    /// [`crate::BlendProject`].
    Ready {
        epoch: u64,
        ownership: ReadyOwnership,
    },
    /// A document transition has started; safe document access is rejected.
    Transitioning(TransitionOrigin),
    /// No safe project is attached to the current Blender document.
    Invalidated,
}

/// Runtime and document state which must be observed and transitioned as one unit.
///
/// The lock is never held across Python or user code. It only serializes lifecycle decisions and
/// the cache invalidation which accompanies a document transition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct LifecycleState {
    state: SessionState,
    document: DocumentState,
    next_epoch: u64,
    project_callback_phase: Option<ProjectCallbackPhase>,
}

/// Which Blender document state a session entry requires.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum SessionEntry {
    /// Reject any transition in progress.
    Stable,
    /// Require an already-started project transition awaiting Blender's load-pre callback.
    ProjectTransition,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PythonEntry {
    /// A Python body which must leave the runtime and document generation unchanged.
    Stable(DocumentState),
    /// The body dispatches one already-started project document transition.
    ProjectTransition,
}

/// Where the runtime checks Blender's document state around a Python callback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum PythonBoundary {
    /// Validate state before calling into Python.
    Entry,
    /// Validate state after the Python call returns.
    Exit,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct HandlerIdentity {
    callback: usize,
    native: usize,
    code: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct HandlerIdentities {
    pre: HandlerIdentity,
    post: HandlerIdentity,
    post_fail: HandlerIdentity,
}

#[derive(Debug)]
struct ProcessRuntime {
    owner_thread: ThreadId,
    terminal: AtomicBool,
    lifecycle: Mutex<LifecycleState>,
    handlers: Mutex<Option<HandlerIdentities>>,
}

static PROCESS_RUNTIME: OnceLock<Arc<ProcessRuntime>> = OnceLock::new();

/// Publishes process-terminal state without taking another lock or entering Python.
pub(crate) fn mark_runtime_poisoned() {
    if let Some(process) = PROCESS_RUNTIME.get() {
        process.terminal.store(true, Ordering::Release);
    }
}

impl ProcessRuntime {
    fn new(owner_thread: ThreadId) -> Self {
        Self {
            owner_thread,
            terminal: AtomicBool::new(false),
            lifecycle: Mutex::new(LifecycleState {
                state: SessionState::Initializing,
                document: DocumentState::Invalidated,
                next_epoch: 0,
                project_callback_phase: None,
            }),
            handlers: Mutex::new(None),
        }
    }

    #[cfg(test)]
    fn active_for_test(owner_thread: ThreadId) -> Self {
        Self {
            owner_thread,
            terminal: AtomicBool::new(false),
            lifecycle: Mutex::new(LifecycleState {
                state: SessionState::Active,
                document: DocumentState::Ready {
                    epoch: 1,
                    ownership: ReadyOwnership::Project,
                },
                next_epoch: 1,
                project_callback_phase: None,
            }),
            handlers: Mutex::new(None),
        }
    }

    fn mark_terminal(&self) {
        self.terminal.store(true, Ordering::Release);
    }

    fn lock<'a, T>(&self, mutex: &'a Mutex<T>) -> Option<MutexGuard<'a, T>> {
        match mutex.lock() {
            Ok(guard) => Some(guard),
            Err(poisoned) => {
                self.mark_terminal();
                drop(poisoned);
                None
            }
        }
    }

    fn lifecycle(&self) -> LifecycleState {
        self.lock(&self.lifecycle).map_or(
            LifecycleState {
                state: SessionState::Invalidated,
                document: DocumentState::Invalidated,
                next_epoch: 0,
                project_callback_phase: None,
            },
            |lifecycle| *lifecycle,
        )
    }

    fn state(&self) -> SessionState {
        if self.is_terminal() {
            SessionState::Invalidated
        } else {
            self.lifecycle().state
        }
    }

    fn is_terminal(&self) -> bool {
        self.terminal.load(Ordering::Acquire)
    }

    /// Checks the process owner and active lifecycle without touching Python.
    fn ensure_live(&self) -> BlResult<()> {
        thread_safety::ensure_current_thread(self.owner_thread)?;
        if self.is_terminal() {
            return Err(invalidated_runtime());
        }
        if self.state() != SessionState::Active {
            return Err(invalidated_runtime());
        }
        self.ensure_not_terminal()
    }

    fn handler_identities(&self) -> BlResult<Option<HandlerIdentities>> {
        if self.is_terminal() {
            return Err(invalidated_runtime());
        }
        self.lock(&self.handlers)
            .map(|handlers| *handlers)
            .ok_or_else(invalidated_runtime)
    }

    fn set_handler_identities(&self, handlers: HandlerIdentities) -> BlResult<()> {
        if self.is_terminal() {
            return Err(invalidated_runtime());
        }
        *self.lock(&self.handlers).ok_or_else(invalidated_runtime)? = Some(handlers);
        Ok(())
    }

    fn document(&self) -> DocumentState {
        if self.is_terminal() {
            DocumentState::Invalidated
        } else {
            self.lifecycle().document
        }
    }

    #[cfg(test)]
    fn set_next_epoch_for_test(&self, next_epoch: u64) {
        if let Some(mut lifecycle) = self.lock(&self.lifecycle) {
            lifecycle.next_epoch = next_epoch;
        }
    }

    fn allocate_epoch(lifecycle: &mut LifecycleState) -> BlResult<u64> {
        let epoch = lifecycle
            .next_epoch
            .checked_add(1)
            .ok_or_else(|| BlError::ValueError("Blender document epoch overflowed".to_owned()))?;
        lifecycle.next_epoch = epoch;
        Ok(epoch)
    }

    fn invalidate_document_locked(lifecycle: &mut LifecycleState) {
        lifecycle.document = DocumentState::Invalidated;
        lifecycle.project_callback_phase = None;
    }

    fn invalidate_document(&self) -> BlResult<()> {
        {
            let Some(mut lifecycle) = self.lock(&self.lifecycle) else {
                return Err(invalidated_runtime());
            };
            Self::invalidate_document_locked(&mut lifecycle);
        }
        self.clear_document_caches_safely().map(|_| ())
    }

    fn terminally_invalidate(&self) -> bool {
        self.mark_terminal();
        let Some(mut lifecycle) = self.lock(&self.lifecycle) else {
            return false;
        };
        let was_valid = lifecycle.state != SessionState::Invalidated;
        lifecycle.state = SessionState::Invalidated;
        lifecycle.document = DocumentState::Invalidated;
        lifecycle.project_callback_phase = None;
        was_valid
    }

    /// Permanently invalidates both the process and its current document as one transition.
    ///
    /// This method is also used by native callbacks, so diagnostics and cache cleanup are
    /// contained against panics. A callback must never unwind through the Python FFI boundary.
    fn invalidate(&self) {
        self.mark_terminal();
        let was_valid = self.terminally_invalidate();
        let _ = self.clear_document_caches_safely();

        if was_valid {
            let _ = panic::catch_unwind(AssertUnwindSafe(|| {
                tracing::warn!("blender session invalidated");
            }));
        }
    }

    fn callback_on_owner(&self) -> bool {
        if self.is_terminal() {
            false
        } else if thread::current().id() == self.owner_thread {
            true
        } else {
            // Foreign-thread callback invocation is a raw-boundary violation. Keep the failure
            // terminal and return without touching Blender or unwinding through PyO3.
            self.invalidate();
            false
        }
    }

    fn activate(&self) -> BlResult<()> {
        if self.is_terminal() {
            return Err(invalidated_runtime());
        }
        let Some(mut lifecycle) = self.lock(&self.lifecycle) else {
            return Err(invalidated_runtime());
        };
        if self.is_terminal() {
            return Err(invalidated_runtime());
        }
        if lifecycle.state != SessionState::Initializing {
            return Err(invalidated_runtime());
        }
        let epoch = Self::allocate_epoch(&mut lifecycle)?;
        lifecycle.document = DocumentState::Ready {
            epoch,
            ownership: ReadyOwnership::Session,
        };
        lifecycle.project_callback_phase = None;
        lifecycle.state = SessionState::Active;
        Ok(())
    }

    fn load_pre(&self) {
        if !self.callback_on_owner() {
            return;
        }

        let should_clear = {
            let Some(mut lifecycle) = self.lock(&self.lifecycle) else {
                return;
            };
            if lifecycle.state != SessionState::Active {
                false
            } else if lifecycle.project_callback_phase.is_some() {
                lifecycle.project_callback_phase = Some(match lifecycle.project_callback_phase {
                    Some(ProjectCallbackPhase::AwaitingPre) => ProjectCallbackPhase::Loading,
                    Some(_) | None => ProjectCallbackPhase::Ambiguous,
                });
                lifecycle.document = DocumentState::Transitioning(TransitionOrigin::Project);
                false
            } else if matches!(
                lifecycle.document,
                DocumentState::Ready { .. } | DocumentState::Invalidated
            ) {
                lifecycle.document = DocumentState::Transitioning(TransitionOrigin::External);
                true
            } else {
                false
            }
        };
        if should_clear {
            let _ = self.clear_document_caches_safely();
        }
    }

    fn load_post(&self) {
        if !self.callback_on_owner() {
            return;
        }

        let needs_cache_clear = {
            let Some(mut lifecycle) = self.lock(&self.lifecycle) else {
                return;
            };
            if lifecycle.state != SessionState::Active {
                return;
            }
            match lifecycle.document {
                DocumentState::Transitioning(TransitionOrigin::Project) => {
                    lifecycle.project_callback_phase =
                        Some(match lifecycle.project_callback_phase {
                            Some(ProjectCallbackPhase::Loading) => ProjectCallbackPhase::Completed,
                            Some(_) | None => ProjectCallbackPhase::Ambiguous,
                        });
                    false
                }
                DocumentState::Transitioning(TransitionOrigin::External) => {
                    if let Ok(epoch) = Self::allocate_epoch(&mut lifecycle) {
                        lifecycle.document = DocumentState::Ready {
                            epoch,
                            ownership: ReadyOwnership::External,
                        };
                        false
                    } else {
                        Self::invalidate_document_locked(&mut lifecycle);
                        true
                    }
                }
                DocumentState::Ready { .. } | DocumentState::Invalidated => return,
            }
        };
        if needs_cache_clear {
            let _ = self.clear_document_caches_safely();
        }
    }

    fn load_post_fail(&self) {
        if self.callback_on_owner() {
            let project_transition = {
                let Some(mut lifecycle) = self.lock(&self.lifecycle) else {
                    return;
                };
                if lifecycle.state == SessionState::Active
                    && lifecycle.project_callback_phase.is_some()
                {
                    lifecycle.document = DocumentState::Transitioning(TransitionOrigin::Project);
                    lifecycle.project_callback_phase = Some(ProjectCallbackPhase::Ambiguous);
                    true
                } else {
                    false
                }
            };
            if project_transition {
                let _ = self.clear_document_caches_safely();
            } else {
                let _ = self.invalidate_document();
            }
        }
    }

    fn begin_project_transition(&self) -> BlResult<()> {
        self.ensure_not_terminal()?;
        if super::invalidation::has_active_overrides() {
            return Err(BlError::ValueError(
                "document transitions require all temporary context overrides to be closed"
                    .to_owned(),
            ));
        }
        let mut lifecycle = self.lock(&self.lifecycle).ok_or_else(invalidated_runtime)?;
        if lifecycle.state != SessionState::Active {
            return Err(invalidated_runtime());
        }
        if matches!(lifecycle.document, DocumentState::Transitioning(_)) {
            return Err(stale_document(0, None));
        }
        lifecycle.document = DocumentState::Transitioning(TransitionOrigin::Project);
        lifecycle.project_callback_phase = Some(ProjectCallbackPhase::AwaitingPre);
        drop(lifecycle);
        self.clear_document_caches_safely()?;
        Ok(())
    }

    fn finish_project_transition(&self) -> BlResult<()> {
        self.finish_project_transition_with_cleanup(|| self.clear_document_caches_safely())
    }

    fn finish_project_transition_with_cleanup(
        &self,
        clear_caches: impl FnOnce() -> BlResult<bool>,
    ) -> BlResult<()> {
        self.ensure_not_terminal()?;
        let mut lifecycle = self.lock(&self.lifecycle).ok_or_else(invalidated_runtime)?;
        if lifecycle.state != SessionState::Active {
            return Err(invalidated_runtime());
        }
        let completed = matches!(
            lifecycle.document,
            DocumentState::Transitioning(TransitionOrigin::Project)
        ) && lifecycle.project_callback_phase
            == Some(ProjectCallbackPhase::Completed);
        let failure = if completed {
            match Self::allocate_epoch(&mut lifecycle) {
                Ok(epoch) => {
                    lifecycle.document = DocumentState::Ready {
                        epoch,
                        ownership: ReadyOwnership::Project,
                    };
                    lifecycle.project_callback_phase = None;
                    return Ok(());
                }
                Err(error) => error,
            }
        } else if lifecycle.project_callback_phase == Some(ProjectCallbackPhase::Ambiguous) {
            BlError::DependencyError(
                "Blender document load callbacks were ambiguous during the project transition"
                    .to_owned(),
            )
        } else {
            BlError::DependencyError(
                "Blender document load completed without invoking load_post".to_owned(),
            )
        };
        Self::invalidate_document_locked(&mut lifecycle);
        drop(lifecycle);
        Err(failed_transition(failure, clear_caches()))
    }

    fn claim_document(&self, expected: DocumentState) -> BlResult<u64> {
        self.ensure_not_terminal()?;
        let mut lifecycle = self.lock(&self.lifecycle).ok_or_else(invalidated_runtime)?;
        if lifecycle.state != SessionState::Active {
            return Err(invalidated_runtime());
        }
        if lifecycle.document != expected {
            return Err(stale_for_documents(expected, lifecycle.document));
        }
        match lifecycle.document {
            DocumentState::Invalidated => {
                let epoch = Self::allocate_epoch(&mut lifecycle)?;
                lifecycle.document = DocumentState::Ready {
                    epoch,
                    ownership: ReadyOwnership::Project,
                };
                Ok(epoch)
            }
            DocumentState::Ready {
                epoch,
                ownership: ReadyOwnership::External,
            } => {
                lifecycle.document = DocumentState::Ready {
                    epoch,
                    ownership: ReadyOwnership::Project,
                };
                Ok(epoch)
            }
            DocumentState::Ready { epoch, .. } => Err(stale_document(0, Some(epoch))),
            DocumentState::Transitioning(_) => Err(stale_document(0, None)),
        }
    }

    fn ensure_not_terminal(&self) -> BlResult<()> {
        if self.is_terminal() {
            Err(invalidated_runtime())
        } else {
            Ok(())
        }
    }

    fn clear_document_caches_safely(&self) -> BlResult<bool> {
        // Poison before releasing any Python context managers. Their destructors can execute
        // arbitrary Python and reenter safe APIs while the registry borrow is released.
        // Terminal invalidation also happens after clearing when an override was registered during
        // the clear, so no document boundary can make that state safe again.
        let mut had_overrides = super::invalidation::has_active_overrides();
        if had_overrides {
            self.terminally_invalidate();
        }
        match panic::catch_unwind(AssertUnwindSafe(clear_document_caches)) {
            Ok(Ok(cleared_overrides)) => had_overrides |= cleared_overrides,
            Ok(Err(error)) => {
                self.mark_terminal();
                return Err(error);
            }
            Err(_) => {
                self.mark_terminal();
                return Err(invalidated_runtime());
            }
        }
        if had_overrides {
            self.terminally_invalidate();
        }
        Ok(had_overrides)
    }
}

// Document-owned caches clear at the runtime boundary before Blender replaces its data. Keep the
// hook narrow: feature modules own their registries and register them with
// `runtime::invalidation`, while the process runtime owns transition ordering. Invalidate override
// state first; its manager destructors can reenter. The caller terminally invalidates the runtime
// before releasing those managers when any override is live. `DocumentCache::ORDER` then clears
// object caches (mode snapshots followed by evaluated slots), nodes and physics. The remaining
// caches contain Rust identities only. PROCESS_RUNTIME and unique ID counters are process-owned and
// must not be registered. Keep this fan-out explicit and test each lookup.
fn clear_document_caches() -> BlResult<bool> {
    let had_overrides = super::invalidation::invalidate_overrides();
    let mut failure = None;
    for result in super::invalidation::clear_document_caches() {
        if let Err(error) = result {
            mark_runtime_poisoned();
            retain_cache_clear_error(&mut failure, error);
        }
    }
    failure.map_or(Ok(had_overrides), Err)
}

fn retain_cache_clear_error(failure: &mut Option<BlError>, error: BlError) {
    *failure = Some(match failure.take() {
        Some(primary) => BlError::PrimaryAndCleanup {
            primary: Box::new(primary),
            cleanup: Box::new(error),
        },
        None => error,
    });
}

/// A failed transition's error, paired with a cache-cleanup failure when both happen.
fn failed_transition(failure: BlError, cleanup: BlResult<bool>) -> BlError {
    match cleanup {
        Err(cleanup) => BlError::PrimaryAndCleanup {
            primary: Box::new(failure),
            cleanup: Box::new(cleanup),
        },
        Ok(_) => failure,
    }
}

/// Reads the process-wide current document epoch without touching Python.
pub(crate) fn current_document_epoch() -> BlResult<u64> {
    let Some(process) = PROCESS_RUNTIME.get() else {
        return Err(BlError::StaleDocument {
            expected_epoch: 0,
            actual_epoch: None,
        });
    };
    match process.document() {
        DocumentState::Ready { epoch, .. } => Ok(epoch),
        DocumentState::Transitioning(_) | DocumentState::Invalidated => {
            Err(BlError::StaleDocument {
                expected_epoch: 0,
                actual_epoch: None,
            })
        }
    }
}

/// The document a mutation plan started against: its epoch while a document is ready.
///
/// Epochs are allocated monotonically and never reused, so any load, failed load or transition
/// between two observations makes them compare unequal. An ownership change of one loaded
/// document (a project attaching an externally loaded epoch) keeps the binding.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DocumentBinding(Option<u64>);

/// Observes the current document without touching Python, or `None` before any process runtime
/// exists, when rollback is Rust-only and has no document to bind.
pub(crate) fn document_binding_if_initialized() -> Option<DocumentBinding> {
    PROCESS_RUNTIME
        .get()
        .map(|process| match process.document() {
            DocumentState::Ready { epoch, .. } => DocumentBinding(Some(epoch)),
            DocumentState::Transitioning(_) | DocumentState::Invalidated => DocumentBinding(None),
        })
}

/// Complete process-runtime policy behind the public session facade.
///
/// This module deliberately has no reset or finalization transition. Python and Blender are
/// process-lifetime state; an invalidated runtime can only be replaced in a fresh process.
#[derive(Debug)]
struct SessionRuntime {
    process: Arc<ProcessRuntime>,
}

/// Keeps a document transition fail-closed if dispatch unwinds before normal result handling.
///
/// Dropping this guard only updates Rust-owned process state and clears crate-owned caches; it
/// never attaches to Python. The guard remains armed until the normal completion call returns.
pub(crate) struct DocumentTransitionGuard<'session> {
    session: &'session BlenderSession,
    started: bool,
}

impl<'session> DocumentTransitionGuard<'session> {
    fn new(session: &'session BlenderSession) -> Self {
        Self {
            session,
            started: false,
        }
    }

    pub(crate) fn begin(&mut self) -> BlResult<()> {
        let result = self.session.begin_document_transition();
        if result.is_ok() {
            self.started = true;
        }
        result
    }

    pub(crate) fn finish(&mut self) -> BlResult<()> {
        let result = self.session.finish_document_transition();
        self.started = false;
        result
    }

    pub(crate) fn fail(&mut self) -> BlResult<()> {
        if self.started {
            self.started = false;
            self.session.fail_document_transition()
        } else {
            Ok(())
        }
    }

    pub(crate) fn fail_with_primary(&mut self, primary: BlError) -> BlError {
        self.fail_with_primary_and_cleanup(primary, || self.session.fail_document_transition())
    }

    fn fail_with_primary_and_cleanup(
        &mut self,
        primary: BlError,
        clear_document: impl FnOnce() -> BlResult<()>,
    ) -> BlError {
        let cleanup = if self.started {
            self.started = false;
            clear_document()
        } else {
            Ok(())
        };
        match cleanup {
            Ok(()) => primary,
            Err(cleanup) => BlError::PrimaryAndCleanup {
                primary: Box::new(primary),
                cleanup: Box::new(cleanup),
            },
        }
    }
}

impl Drop for DocumentTransitionGuard<'_> {
    fn drop(&mut self) {
        let _ = self.fail();
    }
}

impl SessionRuntime {
    fn claimed() -> BlResult<Self> {
        let owner_thread = thread_safety::claim_owner()?;
        tracing::debug!(owner_thread = ?owner_thread, "blender session owner claimed");
        let process =
            Arc::clone(PROCESS_RUNTIME.get_or_init(|| Arc::new(ProcessRuntime::new(owner_thread))));
        Ok(Self { process })
    }

    fn initialize() -> BlResult<Self> {
        let runtime = Self::claimed()?;

        if runtime.process.state() == SessionState::Invalidated {
            return Err(invalidated_runtime());
        }
        if runtime.process.state() == SessionState::Active {
            let validation =
                Python::try_attach(|py| verify_handlers(py, runtime.process.handler_identities()?));
            return match validation {
                Some(Ok(())) if runtime.process.state() == SessionState::Active => Ok(runtime),
                Some(Ok(())) => Err(invalidated_runtime()),
                Some(Err(error)) => {
                    runtime.invalidate();
                    Err(error)
                }
                None => {
                    runtime.invalidate();
                    Err(interpreter_unavailable())
                }
            };
        }

        if let Err(payload) = panic::catch_unwind(AssertUnwindSafe(Python::initialize)) {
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
        if runtime.process.state() == SessionState::Initializing {
            runtime.activate(py)?;
        } else if runtime.process.state() == SessionState::Invalidated {
            return Err(invalidated_runtime());
        } else {
            match verify_handlers(py, runtime.process.handler_identities()?) {
                Err(error) => {
                    runtime.invalidate();
                    return Err(error);
                }
                _ => {
                    if runtime.process.state() != SessionState::Active {
                        return Err(invalidated_runtime());
                    }
                }
            }
        }
        Ok(runtime)
    }

    fn activate(&self, py: Python<'_>) -> BlResult<()> {
        if self.process.state() == SessionState::Active {
            return Ok(());
        }
        if self.process.state() != SessionState::Initializing {
            return Err(invalidated_runtime());
        }

        match verify_runtime_compatibility(py) {
            Ok(()) => {
                let handlers = match install_handlers(py) {
                    Ok(handlers) => handlers,
                    Err(error) => {
                        self.invalidate();
                        return Err(error);
                    }
                };
                self.process.set_handler_identities(handlers)?;
                if let Err(error) = self.process.activate() {
                    self.invalidate();
                    return Err(error);
                }
                tracing::info!("blender session activated");
                Ok(())
            }
            Err(error) => {
                // The rejection reason is returned to the caller; this event only preserves the
                // lifecycle context, so the level stays below the invalidation warning.
                log_compatibility_rejection(&error);
                self.invalidate();
                Err(error)
            }
        }
    }

    fn entry_state(&self, entry: SessionEntry) -> BlResult<LifecycleState> {
        thread_safety::ensure_current_thread(self.process.owner_thread)?;
        self.process.ensure_not_terminal()?;
        let lifecycle = self.process.lifecycle();
        if lifecycle.state != SessionState::Active {
            return Err(invalidated_runtime());
        }
        if entry == SessionEntry::ProjectTransition {
            if !matches!(
                lifecycle.document,
                DocumentState::Transitioning(TransitionOrigin::Project)
            ) || lifecycle.project_callback_phase != Some(ProjectCallbackPhase::AwaitingPre)
            {
                return Err(stale_for_documents(
                    DocumentState::Transitioning(TransitionOrigin::Project),
                    lifecycle.document,
                ));
            }
        } else if matches!(lifecycle.document, DocumentState::Transitioning(_)) {
            return Err(stale_document(0, None));
        }
        Ok(lifecycle)
    }

    #[cfg(test)]
    fn ensure_entry(&self) -> BlResult<()> {
        self.entry_state(SessionEntry::Stable).map(|_| ())
    }

    fn validate_python_state(&self, entry: PythonEntry, boundary: PythonBoundary) -> BlResult<()> {
        self.process.ensure_not_terminal()?;
        let lifecycle = self.process.lifecycle();
        if lifecycle.state != SessionState::Active {
            return Err(invalidated_runtime());
        }
        if python_entry_matches_lifecycle(lifecycle, entry, boundary) {
            Ok(())
        } else {
            Err(stale_for_documents(
                expected_document_state(entry),
                lifecycle.document,
            ))
        }
    }

    fn access<'session, 'py>(
        &'session self,
        session: &'session BlenderSession,
        py: Python<'py>,
    ) -> BlResult<SessionAccess<'session, 'py>> {
        let entry = PythonEntry::Stable(self.entry_state(SessionEntry::Stable)?.document);
        self.validate_python_state(entry, PythonBoundary::Entry)?;
        if let Err(error) = self
            .process
            .handler_identities()
            .and_then(|handlers| verify_handlers(py, handlers))
        {
            self.invalidate();
            return Err(error);
        }
        self.validate_python_state(entry, PythonBoundary::Exit)?;
        Ok(Self::access_unchecked(session, py))
    }

    fn access_unchecked<'session, 'py>(
        session: &'session BlenderSession,
        py: Python<'py>,
    ) -> SessionAccess<'session, 'py> {
        SessionAccess {
            session,
            py,
            _not_send_sync: PhantomData,
        }
    }

    fn with_python<'session, R>(
        &'session self,
        session: &'session BlenderSession,
        f: impl for<'py> FnOnce(SessionAccess<'session, 'py>) -> BlResult<R>,
    ) -> BlResult<R> {
        let entry = PythonEntry::Stable(self.entry_state(SessionEntry::Stable)?.document);
        self.with_python_entry(session, f, entry)
    }

    fn with_python_transition<'session, R>(
        &'session self,
        session: &'session BlenderSession,
        f: impl for<'py> FnOnce(SessionAccess<'session, 'py>) -> BlResult<R>,
    ) -> BlResult<R> {
        self.entry_state(SessionEntry::ProjectTransition)?;
        self.with_python_entry(session, f, PythonEntry::ProjectTransition)
    }

    fn with_python_entry<'session, R>(
        &'session self,
        session: &'session BlenderSession,
        f: impl for<'py> FnOnce(SessionAccess<'session, 'py>) -> BlResult<R>,
        entry: PythonEntry,
    ) -> BlResult<R> {
        // The owner/state gate must run before attachment so an invalid capability cannot touch
        // Python even when an interpreter happens to remain attachable. The same check is
        // repeated after attachment because a raw foreign callback may race this boundary.
        Python::try_attach(|py| {
            self.validate_python_state(entry, PythonBoundary::Entry)?;
            if let Err(error) = self
                .process
                .handler_identities()
                .and_then(|handlers| verify_handlers(py, handlers))
            {
                self.invalidate();
                return Err(error);
            }
            // Handler inspection itself can execute user-provided Python descriptors. Recheck the
            // lifecycle before entering the caller body so a callback racing that inspection
            // cannot turn a stale entry into a safe one.
            self.validate_python_state(entry, PythonBoundary::Entry)?;
            // An unwind out of `f` skips the post-body check and invalidates nothing here by
            // design. Mutation plans contain their own unwinds and invalidate when one leaves
            // Blender uncertain; override guards, evaluated-mesh reservations and document
            // transitions close or poison through their drop guards; the next entry repeats the
            // lifecycle and handler checks. Invalidating here would also make a caller panic
            // caught between complete safe operations terminal for the whole process.
            let body = f(Self::access_unchecked(session, py));
            // Check lifecycle state before another Python call. A callback which invalidated the
            // runtime/document must make this body fail closed, even when the body returned Ok.
            let integrity = self
                .process
                .ensure_live()
                .and_then(|()| self.validate_python_state(entry, PythonBoundary::Exit))
                .and_then(|()| {
                    match self
                        .process
                        .handler_identities()
                        .and_then(|handlers| verify_handlers(py, handlers))
                    {
                        Err(error) => {
                            // Handler mutation is a process-terminal raw escape. Document changes
                            // remain a recoverable stale-document outcome and must not poison the
                            // whole runtime.
                            self.invalidate();
                            Err(error)
                        }
                        Ok(()) => self.validate_python_state(entry, PythonBoundary::Exit),
                    }
                });
            python_helpers::finish_with_cleanup(body, integrity)
        })
        .unwrap_or_else(|| {
            tracing::debug!("blender session python attachment failed");
            self.invalidate();
            Err(interpreter_unavailable())
        })
    }

    fn verify_compatibility(&self, session: &BlenderSession) -> BlResult<()> {
        self.with_python(session, |access| {
            verify_runtime_compatibility(access.checked_python()?)
        })
    }

    fn invalidate(&self) {
        self.process.invalidate();
    }

    #[must_use]
    fn owner_thread(&self) -> ThreadId {
        self.process.owner_thread
    }

    #[cfg(test)]
    fn document(&self) -> DocumentState {
        self.process.document()
    }

    fn ensure_document(&self, expected_epoch: u64) -> BlResult<()> {
        let lifecycle = self.entry_state(SessionEntry::Stable)?;
        match lifecycle.document {
            DocumentState::Ready {
                epoch: actual_epoch,
                ownership: ReadyOwnership::Project,
            } if actual_epoch == expected_epoch => Ok(()),
            DocumentState::Ready {
                epoch: actual_epoch,
                ..
            } => Err(BlError::StaleDocument {
                expected_epoch,
                actual_epoch: Some(actual_epoch),
            }),
            DocumentState::Transitioning(_) | DocumentState::Invalidated => {
                Err(BlError::StaleDocument {
                    expected_epoch,
                    actual_epoch: None,
                })
            }
        }
    }

    fn begin_document_transition(&self) -> BlResult<()> {
        thread_safety::ensure_current_thread(self.process.owner_thread)?;
        self.process.begin_project_transition()
    }

    fn finish_document_transition(&self) -> BlResult<()> {
        thread_safety::ensure_current_thread(self.process.owner_thread)?;
        self.process.finish_project_transition()
    }

    fn fail_document_transition(&self) -> BlResult<()> {
        self.process.invalidate_document()
    }

    fn current_document_epoch(&self) -> BlResult<u64> {
        let lifecycle = self.entry_state(SessionEntry::Stable)?;
        match lifecycle.document {
            DocumentState::Ready { epoch, .. } => Ok(epoch),
            DocumentState::Transitioning(_) | DocumentState::Invalidated => {
                Err(BlError::StaleDocument {
                    expected_epoch: 0,
                    actual_epoch: None,
                })
            }
        }
    }

    fn attach_current_document(&self, session: &BlenderSession) -> BlResult<u64> {
        let entry = self.entry_state(SessionEntry::Stable)?;
        match entry.document {
            DocumentState::Invalidated
            | DocumentState::Ready {
                ownership: ReadyOwnership::External,
                ..
            } => {}
            DocumentState::Transitioning(_) => return Err(stale_document(0, None)),
            DocumentState::Ready { epoch, .. } => return Err(stale_document(0, Some(epoch))),
        }
        self.with_python_entry(
            session,
            |access| {
                access.checked_python()?.import("bpy")?.getattr("data")?;
                Ok(())
            },
            PythonEntry::Stable(entry.document),
        )?;
        self.process.claim_document(entry.document)
    }

    #[cfg(test)]
    fn active_for_test(owner_thread: ThreadId) -> Self {
        Self {
            process: Arc::new(ProcessRuntime::active_for_test(owner_thread)),
        }
    }
}

impl Drop for SessionRuntime {
    fn drop(&mut self) {
        // Dropping the last capability clone releases only Rust state (Python is never
        // finalized). Even a panicking tracing subscriber must not turn this teardown into a
        // destructor panic, matching the crate's other Drop diagnostics.
        let _ = panic::catch_unwind(AssertUnwindSafe(|| {
            let session_state = match self.process.state() {
                SessionState::Initializing => "initializing",
                SessionState::Active => "active",
                SessionState::Invalidated => "invalidated",
            };
            tracing::debug!(session_state, "blender session released");
        }));
    }
}

/// Native callback body for Blender's persistent `load_pre` handler. The callback has no captured
/// state: the process runtime is looked up through the immutable process-wide registry.
#[pyfunction(signature = (*_args, **_kwargs))]
fn load_pre_callback(_args: &Bound<'_, PyTuple>, _kwargs: Option<&Bound<'_, PyDict>>) {
    if let Some(process) = PROCESS_RUNTIME.get() {
        invoke_load_callback(process, || process.load_pre());
    }
}

/// Native callback body for Blender's persistent `load_post` handler.
#[pyfunction(signature = (*_args, **_kwargs))]
fn load_post_callback(_args: &Bound<'_, PyTuple>, _kwargs: Option<&Bound<'_, PyDict>>) {
    if let Some(process) = PROCESS_RUNTIME.get() {
        invoke_load_callback(process, || process.load_post());
    }
}

/// Native callback body for Blender's persistent `load_post_fail` handler.
#[pyfunction(signature = (*_args, **_kwargs))]
fn load_post_fail_callback(_args: &Bound<'_, PyTuple>, _kwargs: Option<&Bound<'_, PyDict>>) {
    if let Some(process) = PROCESS_RUNTIME.get() {
        invoke_load_callback(process, || process.load_post_fail());
    }
}

/// Runs a native handler without allowing a panic to cross the Python FFI boundary.
fn invoke_load_callback(process: &ProcessRuntime, callback: impl FnOnce()) {
    if thread::current().id() != process.owner_thread {
        process.invalidate();
        return;
    }
    if panic::catch_unwind(AssertUnwindSafe(callback)).is_err() {
        process.invalidate();
    }
}

fn handlers(py: Python<'_>) -> BlResult<Bound<'_, PyAny>> {
    Ok(py.import("bpy")?.getattr("app")?.getattr("handlers")?)
}

const HANDLER_REGISTRY_MODULE: &str = "_blr_runtime_handlers";

/// Whether to create or look up the module retaining Blender's load handlers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum HandlerRegistryMode {
    /// Register a fresh module and reject an occupied name.
    Create,
    /// Require the previously registered module.
    Existing,
}

/// Checks whether `lifecycle` satisfies the expected document state for `entry` and `boundary`.
fn python_entry_matches_lifecycle(
    lifecycle: LifecycleState,
    entry: PythonEntry,
    boundary: PythonBoundary,
) -> bool {
    match (entry, boundary) {
        (PythonEntry::Stable(expected), _) => lifecycle.document == expected,
        (PythonEntry::ProjectTransition, PythonBoundary::Entry) => {
            matches!(
                lifecycle.document,
                DocumentState::Transitioning(TransitionOrigin::Project)
            ) && lifecycle.project_callback_phase == Some(ProjectCallbackPhase::AwaitingPre)
        }
        (PythonEntry::ProjectTransition, PythonBoundary::Exit) => {
            matches!(
                lifecycle.document,
                DocumentState::Transitioning(TransitionOrigin::Project)
            ) && lifecycle.project_callback_phase == Some(ProjectCallbackPhase::Completed)
        }
    }
}

/// Returns the expected `DocumentState` reported when `validate_python_state` fails.
fn expected_document_state(entry: PythonEntry) -> DocumentState {
    match entry {
        PythonEntry::Stable(expected) => expected,
        PythonEntry::ProjectTransition => DocumentState::Transitioning(TransitionOrigin::Project),
    }
}

/// Returns `sys.modules` as a `PyDict`.
fn sys_modules_dict(py: Python<'_>) -> BlResult<Bound<'_, PyDict>> {
    let sys = PyModule::import(py, "sys")?;
    let modules_object = sys.getattr("modules")?;
    modules_object
        .cast::<PyDict>()
        .map_err(|_| BlError::TypeError("sys.modules was not a dict".to_owned()))
        .cloned()
}

/// Resolves or creates the `HANDLER_REGISTRY_MODULE` entry in `sys.modules`.
fn resolve_handler_registry_entry<'py>(
    py: Python<'py>,
    modules: &Bound<'py, PyDict>,
    existing: Option<Bound<'py, PyAny>>,
    mode: HandlerRegistryMode,
) -> BlResult<Bound<'py, PyModule>> {
    match (existing, mode) {
        (Some(_), HandlerRegistryMode::Create) => Err(BlError::DependencyError(format!(
            "sys.modules[{HANDLER_REGISTRY_MODULE:?}] is already occupied; refusing to trust foreign Blender handler callbacks"
        ))),
        (Some(module), HandlerRegistryMode::Existing) => module
            .cast::<PyModule>()
            .map_err(|_| {
                BlError::DependencyError(format!(
                    "sys.modules[{HANDLER_REGISTRY_MODULE:?}] is not the blr handler registry"
                ))
            })
            .cloned(),
        (None, HandlerRegistryMode::Create) => {
            let module = PyModule::new(py, HANDLER_REGISTRY_MODULE)?;
            modules.set_item(HANDLER_REGISTRY_MODULE, &module)?;
            Ok(module)
        }
        (None, HandlerRegistryMode::Existing) => {
            Err(handler_integrity_error("registry", "was removed"))
        }
    }
}

/// Returns the ordinary Python module that owns our persistent callback wrappers. Blender's
/// handler container is a restricted RNA object and does not accept arbitrary marker attributes,
/// so callback retention and integrity markers live in this dedicated `sys.modules` entry instead.
fn handler_registry(py: Python<'_>, mode: HandlerRegistryMode) -> BlResult<Bound<'_, PyModule>> {
    let modules = sys_modules_dict(py)?;
    let existing = modules.get_item(HANDLER_REGISTRY_MODULE)?;
    resolve_handler_registry_entry(py, &modules, existing, mode)
}

fn persistent_callback<'py>(
    py: Python<'py>,
    registry: &Bound<'py, PyModule>,
    persistent: &Bound<'py, PyAny>,
    marker: &str,
    native: &Bound<'py, PyAny>,
) -> BlResult<Bound<'py, PyAny>> {
    match registry.getattr(marker) {
        Ok(callback) => Ok(callback),
        Err(error) if error.is_instance_of::<PyAttributeError>(py) => {
            let globals = PyDict::new(py);
            globals.set_item("_blr_native", native)?;
            py.run(
                c"def _blr_callback(*args, **kwargs):\n    return _blr_native(*args, **kwargs)\n",
                Some(&globals),
                None,
            )?;
            let callback = globals.get_item("_blr_callback")?.ok_or_else(|| {
                PyAttributeError::new_err("generated Blender callback is unavailable")
            })?;
            let callback = persistent.call1((callback,))?;
            registry.setattr(marker, &callback)?;
            Ok(callback)
        }
        Err(error) => Err(BlError::PyError(error)),
    }
}

fn append_handler_if_missing(
    list: &Bound<'_, PyAny>,
    callback: &Bound<'_, PyAny>,
) -> BlResult<bool> {
    for item in list.try_iter()? {
        let item = item?;
        if item.as_ptr() == callback.as_ptr() {
            return Ok(false);
        }
    }
    list.call_method1("append", (callback,))?;
    Ok(true)
}

fn remove_handler_if_present(list: &Bound<'_, PyAny>, callback: &Bound<'_, PyAny>) -> BlResult<()> {
    for item in list.try_iter()? {
        let item = item?;
        if item.as_ptr() == callback.as_ptr() {
            list.call_method1("remove", (item,))?;
            break;
        }
    }
    Ok(())
}

/// Shared Python objects used when installing persistent Blender load handlers.
struct HandlerInstallContext<'py> {
    /// `bpy.app.handlers` container object.
    container: Bound<'py, PyAny>,
    /// Dedicated `sys.modules` registry retaining the wrapped callbacks.
    registry: Bound<'py, PyModule>,
    /// `bpy.app.handlers.persistent` decorator function.
    persistent: Bound<'py, PyAny>,
}

fn rollback_handlers(primary: BlError, added: &[(Bound<'_, PyAny>, Bound<'_, PyAny>)]) -> BlError {
    let mut cleanup = None;
    for (list, callback) in added.iter().rev() {
        if let Err(error) = remove_handler_if_present(list, callback) {
            cleanup = Some(match cleanup {
                Some(previous) => BlError::PrimaryAndCleanup {
                    primary: Box::new(previous),
                    cleanup: Box::new(error),
                },
                None => error,
            });
        }
    }
    match cleanup {
        Some(cleanup) => BlError::PrimaryAndCleanup {
            primary: Box::new(primary),
            cleanup: Box::new(cleanup),
        },
        None => primary,
    }
}

/// Wraps `load_pre_callback` as a Python callable.
fn wrap_load_pre_callback(py: Python<'_>) -> PyResult<Bound<'_, PyCFunction>> {
    wrap_pyfunction!(load_pre_callback, py)
}

/// Wraps `load_post_callback` as a Python callable.
fn wrap_load_post_callback(py: Python<'_>) -> PyResult<Bound<'_, PyCFunction>> {
    wrap_pyfunction!(load_post_callback, py)
}

/// Wraps `load_post_fail_callback` as a Python callable.
fn wrap_load_post_fail_callback(py: Python<'_>) -> PyResult<Bound<'_, PyCFunction>> {
    wrap_pyfunction!(load_post_fail_callback, py)
}

/// Installs one persistent callback into `ctx.container.<list_attr>` and records it for rollback.
fn install_one_handler<'py>(
    py: Python<'py>,
    ctx: &HandlerInstallContext<'py>,
    list_attr: &str,
    marker: &str,
    build_native: fn(Python<'py>) -> PyResult<Bound<'py, PyCFunction>>,
    added: &mut Vec<(Bound<'py, PyAny>, Bound<'py, PyAny>)>,
) -> BlResult<Bound<'py, PyAny>> {
    let list = ctx
        .container
        .getattr(list_attr)
        .map_err(|error| rollback_handlers(error.into(), added))?;
    let native = build_native(py).map_err(|error| rollback_handlers(error.into(), added))?;
    let callback = persistent_callback(py, &ctx.registry, &ctx.persistent, marker, native.as_any())
        .map_err(|error| rollback_handlers(error, added))?;
    match append_handler_if_missing(&list, &callback) {
        Ok(true) => {
            added.push((list, callback.clone()));
            Ok(callback)
        }
        Ok(false) => Ok(callback),
        Err(error) => Err(rollback_handlers(error, added)),
    }
}

/// Extracts identities for all installed handler callbacks, rolling back added entries on failure.
fn collect_handler_identities(
    pre_callback: &Bound<'_, PyAny>,
    post_callback: &Bound<'_, PyAny>,
    post_fail_callback: &Bound<'_, PyAny>,
    added: &[(Bound<'_, PyAny>, Bound<'_, PyAny>)],
) -> BlResult<HandlerIdentities> {
    let pre = callback_identity(pre_callback).map_err(|error| rollback_handlers(error, added))?;
    let post = callback_identity(post_callback).map_err(|error| rollback_handlers(error, added))?;
    let post_fail =
        callback_identity(post_fail_callback).map_err(|error| rollback_handlers(error, added))?;
    Ok(HandlerIdentities {
        pre,
        post,
        post_fail,
    })
}

fn install_handlers(py: Python<'_>) -> BlResult<HandlerIdentities> {
    let container = handlers(py)?;
    let registry = handler_registry(py, HandlerRegistryMode::Create)?;
    let persistent = container.getattr("persistent")?;
    let ctx = HandlerInstallContext {
        container,
        registry,
        persistent,
    };
    let mut added = Vec::new();

    let pre_callback = install_one_handler(
        py,
        &ctx,
        "load_pre",
        "_blr_load_pre_callback",
        wrap_load_pre_callback,
        &mut added,
    )?;
    let post_callback = install_one_handler(
        py,
        &ctx,
        "load_post",
        "_blr_load_post_callback",
        wrap_load_post_callback,
        &mut added,
    )?;
    let post_fail_callback = install_one_handler(
        py,
        &ctx,
        "load_post_fail",
        "_blr_load_post_fail_callback",
        wrap_load_post_fail_callback,
        &mut added,
    )?;

    collect_handler_identities(&pre_callback, &post_callback, &post_fail_callback, &added)
}

fn callback_identity(callback: &Bound<'_, PyAny>) -> BlResult<HandlerIdentity> {
    let persistent_marker = match callback.getattr("_bpy_persistent") {
        Ok(marker) => marker,
        Err(error) if error.is_instance_of::<PyAttributeError>(callback.py()) => {
            return Err(handler_integrity_error(
                "callback",
                "persistent marker was removed",
            ));
        }
        Err(error) => return Err(BlError::PyError(error)),
    };
    // Blender 5.2 uses marker presence with Python `None` as the value; truthiness is not part of
    // the persistent-handler contract.
    if !persistent_marker.is_none() {
        return Err(handler_integrity_error(
            "callback",
            "persistent marker was changed",
        ));
    }
    let globals_object = callback
        .getattr("__globals__")
        .map_err(|_| handler_integrity_error("callback", "has no globals"))?;
    let globals = globals_object
        .cast::<PyDict>()
        .map_err(|_| handler_integrity_error("callback", "globals are not a dict"))?;
    let native = globals
        .get_item("_blr_native")
        .map_err(|_| handler_integrity_error("callback", "native binding is unavailable"))?
        .ok_or_else(|| handler_integrity_error("callback", "native binding was removed"))?;
    let code = callback
        .getattr("__code__")
        .map_err(|_| handler_integrity_error("callback", "code object is unavailable"))?;
    Ok(HandlerIdentity {
        callback: callback.as_ptr() as usize,
        native: native.as_ptr() as usize,
        code: code.as_ptr() as usize,
    })
}

fn verify_handler(
    container: &Bound<'_, PyAny>,
    registry: &Bound<'_, PyModule>,
    list_name: &str,
    marker: &str,
    expected: Option<HandlerIdentity>,
) -> BlResult<()> {
    let callback = match registry.getattr(marker) {
        Ok(callback) => callback,
        Err(error) if error.is_instance_of::<PyAttributeError>(registry.py()) => {
            return Err(handler_integrity_error(list_name, "was removed"));
        }
        Err(error) => return Err(BlError::PyError(error)),
    };
    let identity = callback_identity(&callback)?;
    if expected.is_some_and(|expected| expected.callback != identity.callback) {
        return Err(BlError::DependencyError(format!(
            "Blender {list_name} handler identity changed; raw handler mutation invalidates safe document liveness"
        )));
    }
    if expected.is_some_and(|expected| expected.native != identity.native) {
        return Err(BlError::DependencyError(format!(
            "Blender {list_name} handler implementation changed: native binding changed; raw handler mutation invalidates safe document liveness"
        )));
    }
    if expected.is_some_and(|expected| expected.code != identity.code) {
        return Err(BlError::DependencyError(format!(
            "Blender {list_name} handler implementation changed: code object changed; raw handler mutation invalidates safe document liveness"
        )));
    }
    let list = match container.getattr(list_name) {
        Ok(list) => list,
        Err(error) if error.is_instance_of::<PyAttributeError>(container.py()) => {
            return Err(handler_integrity_error(list_name, "list was removed"));
        }
        Err(error) => return Err(BlError::PyError(error)),
    };
    let mut matches = 0;
    for item in list.try_iter()? {
        let item = item?;
        if item.as_ptr() == callback.as_ptr()
            && expected.is_none_or(|expected| expected.callback == item.as_ptr() as usize)
        {
            matches += 1;
        }
    }
    match matches {
        1 => Ok(()),
        0 => Err(handler_integrity_error(list_name, "was removed")),
        _ => Err(handler_integrity_error(list_name, "was duplicated")),
    }
}

fn handler_integrity_error(list_name: &str, reason: &str) -> BlError {
    BlError::DependencyError(format!(
        "Blender {list_name} handler {reason}; raw handler mutation invalidates safe document liveness"
    ))
}

fn verify_handlers(py: Python<'_>, expected: Option<HandlerIdentities>) -> BlResult<()> {
    let container = handlers(py)?;
    let registry = handler_registry(py, HandlerRegistryMode::Existing)?;
    verify_handler(
        &container,
        &registry,
        "load_pre",
        "_blr_load_pre_callback",
        expected.map(|expected| expected.pre),
    )?;
    verify_handler(
        &container,
        &registry,
        "load_post",
        "_blr_load_post_callback",
        expected.map(|expected| expected.post),
    )?;
    verify_handler(
        &container,
        &registry,
        "load_post_fail",
        "_blr_load_post_fail_callback",
        expected.map(|expected| expected.post_fail),
    )?;
    Ok(())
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
    /// `Python::initialize` is the one `PyO3` lifecycle operation which may panic. Its panic is
    /// caught and translated to [`BlError`]. After initialization, [`Python::try_attach`] is used
    /// so an unavailable or finalizing interpreter becomes an error rather than a panic.
    ///
    /// Ownership is claimed before Python initialization and is never rolled back if
    /// initialization or validation fails. The runtime is process-lifetime state; use a child
    /// process for a fresh runtime.
    ///
    /// Activation cannot certify a load which the embedding application started before this
    /// call: the handlers installed here cannot retroactively observe its `load_pre`. Blender 5.2
    /// exposes no reliable preflight query for that in-flight boundary, so callers must wait for
    /// it to settle before activation. If activation already occurred, the initial session-owned
    /// epoch and a late `load_post` are not proof; remain in the raw embedding tier until a
    /// subsequent load initiated through this API completes its callbacks.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] when another thread already owns the Blender runtime.
    /// Returns [`BlError::DependencyError`] when the runtime is already invalidated, Python
    /// initialization panics, the interpreter cannot be attached, Python is older than 3.10, or
    /// `bpy` cannot be imported or is not exactly [`blr_sys::BLENDER_VERSION`]. Failure to install
    /// or verify the persistent load handlers is also returned and invalidates the runtime.
    pub fn initialize() -> BlResult<Self> {
        Ok(Self {
            runtime: Rc::new(SessionRuntime::initialize()?),
        })
    }

    /// Creates a session from an already attached Python token.
    ///
    /// The owner-thread check runs before importing `bpy` or reading any Blender state. This is
    /// useful for callers which own the `PyO3` initialization/attachment boundary themselves.
    ///
    /// Activation cannot certify a load which the embedding application started before this
    /// call: the handlers installed here cannot retroactively observe its `load_pre`. Blender 5.2
    /// exposes no reliable preflight query for that in-flight boundary, so callers must wait for
    /// it to settle before activation. If activation already occurred, the initial session-owned
    /// epoch and a late `load_post` are not proof; remain in the raw embedding tier until a
    /// subsequent load initiated through this API completes its callbacks.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] when another thread already owns the Blender runtime.
    /// Returns [`BlError::DependencyError`] when the runtime is already invalidated, Python is
    /// older than 3.10, or `bpy` cannot be imported or is not exactly
    /// [`blr_sys::BLENDER_VERSION`]. Failure to install or verify the persistent load handlers is
    /// also returned and invalidates the runtime.
    pub fn from_attached(py: Python<'_>) -> BlResult<Self> {
        Ok(Self {
            runtime: Rc::new(SessionRuntime::from_attached(py)?),
        })
    }

    /// Borrows this session through an already attached Python token.
    ///
    /// The current-thread check happens before the token is used. The returned access is tied to
    /// both the session borrow and the Python attachment. Safe access is rejected while a Blender
    /// document load is transitioning, and the process is terminally invalidated when this entry
    /// detects that a persistent load handler was removed, replaced, or had its persistent marker
    /// changed through the raw API. Raw removal, document loading, and exact reinsertion before a
    /// safe entry is an uncertifiable raw-only boundary; start a fresh process before resuming safe
    /// use. When the document is invalidated after a failed or ambiguous load, this remains a
    /// runtime/raw recovery tier; use [`crate::BlendProject::attach_current`] before treating
    /// handles as safe. If a body invokes a load callback, the post-body generation check returns a
    /// stale-document or invalidated-runtime error even when the body itself returns `Ok`.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] off the owner thread, [`BlError::DependencyError`] when
    /// the runtime is invalidated, and [`BlError::StaleDocument`] while a document load is
    /// transitioning or the document changes during the check. A failed persistent-handler check
    /// is returned and terminally invalidates the runtime.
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
    /// [`Self::from_attached`] when the embedding application owns initialization. When the
    /// document is invalidated, this is a runtime/raw capability for explicit recovery only;
    /// document-bound handles must use an epoch-checked [`crate::BlendProject`].
    ///
    /// # Errors
    ///
    /// Before `f` runs, returns [`BlError::ValueError`] off the owner thread,
    /// [`BlError::DependencyError`] when the runtime is invalidated or Python cannot be attached,
    /// and [`BlError::StaleDocument`] while a document load is transitioning. A failed
    /// persistent-handler check terminally invalidates the runtime and is returned. Otherwise the
    /// error from `f` is returned; if the post-body lifecycle or handler check also fails, both
    /// are returned as [`BlError::PrimaryAndCleanup`], and a post-body failure alone is returned
    /// even when `f` succeeded.
    pub fn with_python<'session, R>(
        &'session self,
        f: impl for<'py> FnOnce(SessionAccess<'session, 'py>) -> BlResult<R>,
    ) -> BlResult<R> {
        self.runtime.with_python(self, f)
    }

    pub(crate) fn with_python_runtime<'session, R>(
        &'session self,
        f: impl for<'py> FnOnce(SessionAccess<'session, 'py>) -> BlResult<R>,
    ) -> BlResult<R> {
        self.runtime.with_python(self, f)
    }

    pub(crate) fn with_python_transition<'session, R>(
        &'session self,
        f: impl for<'py> FnOnce(SessionAccess<'session, 'py>) -> BlResult<R>,
    ) -> BlResult<R> {
        self.runtime.with_python_transition(self, f)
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

    pub(crate) fn begin_document_transition(&self) -> BlResult<()> {
        self.runtime.begin_document_transition()
    }

    pub(crate) fn document_transition_guard(&self) -> DocumentTransitionGuard<'_> {
        DocumentTransitionGuard::new(self)
    }

    pub(crate) fn finish_document_transition(&self) -> BlResult<()> {
        self.runtime.finish_document_transition()
    }

    pub(crate) fn fail_document_transition(&self) -> BlResult<()> {
        self.runtime.fail_document_transition()
    }

    pub(crate) fn current_document_epoch(&self) -> BlResult<u64> {
        self.runtime.current_document_epoch()
    }

    pub(crate) fn ensure_document(&self, expected_epoch: u64) -> BlResult<()> {
        self.runtime.ensure_document(expected_epoch)
    }

    pub(crate) fn attach_current_document(&self) -> BlResult<u64> {
        self.runtime.attach_current_document(self)
    }

    /// Terminally invalidates the process runtime after a contained unwind left a safe mutation
    /// uncertain.
    ///
    /// Mutation plans hold no session handle, but every [`SessionAccess`] belongs to the one
    /// process runtime, so this is the same terminal transition as an uncertain override cleanup:
    /// the runtime is invalidated before any override manager is released.
    pub(crate) fn invalidate_after_unwind() {
        if let Some(process) = PROCESS_RUNTIME.get() {
            process.invalidate();
        }
    }

    /// Installs an active process runtime owned by the current thread and returns a probe for
    /// its terminal state. The registry is process-wide and permanent, so only an isolated child
    /// test process may call this.
    #[cfg(test)]
    pub(crate) fn install_process_runtime_for_test() -> impl Fn() -> bool {
        let process = Arc::clone(
            PROCESS_RUNTIME
                .get_or_init(|| Arc::new(ProcessRuntime::active_for_test(thread::current().id()))),
        );
        move || process.state() == SessionState::Invalidated
    }

    /// Drives the installed process runtime through Blender's persistent load callbacks, as a
    /// user handler that loads a file with no override open does. The runtime stays active and
    /// the document moves to a fresh externally owned epoch. Only an isolated child test process
    /// that called [`Self::install_process_runtime_for_test`] may call this.
    #[cfg(test)]
    pub(crate) fn load_external_document_for_test() {
        let process = PROCESS_RUNTIME
            .get()
            .expect("an installed test process runtime");
        process.load_pre();
        process.load_post();
    }
}

/// A borrowed, owner-checked view of Python for one [`BlenderSession`].
///
/// This is intentionally a capability wrapper, not a safe replacement for `PyO3`. Calling
/// [`raw_python`](Self::raw_python) explicitly opts into the raw `Python`/`blr_sys` layer for the
/// duration of the borrow. It carries runtime validity, not a document epoch; generated Blender
/// handles obtained through it are therefore a deliberate raw-handle liveness tier after a load.
/// Use [`crate::BlendProject`] for epoch-checked document operations. The access is neither
/// [`Send`] nor [`Sync`].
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
    _not_send_sync: PhantomData<Rc<()>>,
}

/// Formats the session only; the attached-interpreter token has no `Debug` representation.
impl Debug for SessionAccess<'_, '_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionAccess")
            .field("session", self.session)
            .finish_non_exhaustive()
    }
}

impl<'py> SessionAccess<'_, 'py> {
    /// Checks process liveness and owner-thread identity without touching Python.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] off the owner thread and
    /// [`BlError::DependencyError`] after terminal runtime invalidation.
    pub(crate) fn ensure_live(self) -> BlResult<()> {
        self.session.runtime.process.ensure_live()
    }

    /// Checks liveness and returns the raw token for a safe operation boundary.
    ///
    /// `SessionAccess` is copyable and its raw Python token remains an explicit escape hatch;
    /// callers that cross callbacks, user closures, or cleanup must check again before continuing.
    /// This check does not validate document-bound handles or an epoch. Use
    /// [`Self::ensure_document_epoch`] for an epoch-bound operation.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] off the owner thread and
    /// [`BlError::DependencyError`] after terminal runtime invalidation.
    pub(crate) fn checked_python(self) -> BlResult<Python<'py>> {
        self.ensure_live()?;
        Ok(self.py)
    }

    /// Checks liveness and that the current document is still the one at `expected_epoch`.
    ///
    /// Any ready document qualifies, including the session's startup document that no project has
    /// attached; project handles add their own ownership check. A different epoch, or a document
    /// in transition or invalidated, is stale.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] off the owner thread,
    /// [`BlError::DependencyError`] after terminal runtime invalidation, and
    /// [`BlError::StaleDocument`] when the current document epoch differs.
    pub(crate) fn ensure_document_epoch(self, expected_epoch: u64) -> BlResult<()> {
        self.ensure_live()?;
        match self.session.runtime.current_document_epoch() {
            Ok(actual_epoch) if actual_epoch == expected_epoch => Ok(()),
            Ok(actual_epoch) => Err(BlError::StaleDocument {
                expected_epoch,
                actual_epoch: Some(actual_epoch),
            }),
            Err(BlError::StaleDocument { actual_epoch, .. }) => Err(BlError::StaleDocument {
                expected_epoch,
                actual_epoch,
            }),
            Err(error) => Err(error),
        }
    }

    /// Returns the raw `PyO3` token for explicitly raw `bpy`, `blr_sys`, or `PyO3` operations.
    ///
    /// Raw calls are a liveness escape: if they replace the current document, callers must not
    /// reuse document-bound safe handles unless they recover with
    /// [`crate::BlendProject::attach_current`]. Removing or mutating the runtime's persistent load
    /// handlers, including their `_bpy_persistent` markers, terminally invalidates safe session
    /// access when detected. Removing one, loading a document, and restoring the exact callback
    /// before safe entry cannot be certified; that sequence requires a fresh process for safe use.
    #[must_use]
    pub const fn raw_python(&self) -> Python<'py> {
        self.py
    }

    /// Returns the session owner for diagnostics without touching Python.
    #[must_use]
    pub fn owner_thread(&self) -> ThreadId {
        self.session.owner_thread()
    }

    /// Captures the current document epoch for a temporary context override.
    pub(crate) fn temp_override_epoch(self) -> BlResult<u64> {
        self.session.runtime.current_document_epoch()
    }

    /// Returns a no-Python poison operation for uncertain temporary-context cleanup.
    ///
    /// A context manager can have changed Blender state before a failing `__exit__` reports its
    /// error. The runtime is therefore terminally invalidated; document reattachment cannot prove
    /// that the native context stack was restored.
    pub(crate) fn temp_override_poisoner(self) -> Arc<dyn Fn() + Send + Sync + 'static> {
        let process = Arc::clone(&self.session.runtime.process);
        Arc::new(move || process.invalidate())
    }

    #[cfg(test)]
    pub(crate) fn temp_override_invalidation_probe(self) -> Arc<dyn Fn() -> bool + Send + Sync> {
        let process = Arc::clone(&self.session.runtime.process);
        Arc::new(move || process.state() == SessionState::Invalidated)
    }
}

/// Checks process liveness when a process runtime has been initialized.
///
/// Runtime-independent cleanup paths may run before activation; those remain permitted. Once a
/// process runtime exists, only its owner may continue using safe Blender operations.
pub(crate) fn ensure_live_if_initialized() -> BlResult<()> {
    match PROCESS_RUNTIME.get() {
        Some(process) => process.ensure_live(),
        None => Ok(()),
    }
}

/// Reads `bpy.app.version` as a semantic version without an owner check.
///
/// The runtime reads it directly, rather than through [`crate::bpy::app::version`], so it does not
/// depend on the dynamic `bpy` helper layer that is built on it.
pub(crate) fn bpy_version_raw(py: Python<'_>) -> BlResult<Version> {
    let [major, minor, patch]: [u8; 3] = py
        .import(intern!(py, "bpy"))?
        .getattr(intern!(py, "app"))?
        .getattr(intern!(py, "version"))?
        .extract()?;
    Ok(Version::new(
        u64::from(major),
        u64::from(minor),
        u64::from(patch),
    ))
}

fn verify_runtime_compatibility(py: Python<'_>) -> BlResult<()> {
    let min_python = Version::new(3, 10, 0);
    let (major, minor, patch) = blr_sys::BLENDER_VERSION;
    let required_bpy = Version::new(major, minor, patch);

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

    let actual_bpy = bpy_version_raw(py)?;
    if actual_bpy != required_bpy {
        return Err(BlError::DependencyError(format!(
            "The required version of the Python module of Blender (`bpy`) is exactly \"{required_bpy}\" but the current version is \"{actual_bpy}\""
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

fn stale_document(expected_epoch: u64, actual_epoch: Option<u64>) -> BlError {
    BlError::StaleDocument {
        expected_epoch,
        actual_epoch,
    }
}

fn stale_for_documents(expected: DocumentState, actual: DocumentState) -> BlError {
    let expected_epoch = match expected {
        DocumentState::Ready { epoch, .. } => epoch,
        DocumentState::Transitioning(_) | DocumentState::Invalidated => 0,
    };
    let actual_epoch = match actual {
        DocumentState::Ready { epoch, .. } => Some(epoch),
        DocumentState::Transitioning(_) | DocumentState::Invalidated => None,
    };
    stale_document(expected_epoch, actual_epoch)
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
    use crate::domain::{OperatorArguments, OperatorId, OperatorRequest};
    use crate::export::ObjExporter;
    use crate::import::ObjImporter;
    use crate::project::BlendProject;
    use crate::runtime::{OperatorExecutionError, OperatorExecutor};
    use crate::types::objects::{mesh_geometry, object, physics};
    use crate::types::{TempOverride, nodes};
    use crate::utils::{test_child, test_tracing};
    use std::cell::Cell;
    use std::process::Command;
    use std::{env, fs, panic, process};

    #[test]
    fn project_transition_entry_and_exit_require_both_document_and_callback_phase() {
        let lifecycle = |document, phase| LifecycleState {
            state: SessionState::Active,
            document,
            next_epoch: 1,
            project_callback_phase: phase,
        };
        let project = DocumentState::Transitioning(TransitionOrigin::Project);
        let external = DocumentState::Transitioning(TransitionOrigin::External);
        let awaiting = Some(ProjectCallbackPhase::AwaitingPre);
        let completed = Some(ProjectCallbackPhase::Completed);
        let cases = [
            (project, awaiting, PythonBoundary::Entry, true),
            (project, completed, PythonBoundary::Entry, false),
            (project, None, PythonBoundary::Entry, false),
            (external, awaiting, PythonBoundary::Entry, false),
            (
                DocumentState::Invalidated,
                awaiting,
                PythonBoundary::Entry,
                false,
            ),
            (project, completed, PythonBoundary::Exit, true),
            (project, awaiting, PythonBoundary::Exit, false),
            (project, None, PythonBoundary::Exit, false),
            (external, completed, PythonBoundary::Exit, false),
            (
                DocumentState::Invalidated,
                completed,
                PythonBoundary::Exit,
                false,
            ),
        ];
        for (document, phase, boundary, expected) in cases {
            assert_eq!(
                python_entry_matches_lifecycle(
                    lifecycle(document, phase),
                    PythonEntry::ProjectTransition,
                    boundary,
                ),
                expected,
                "document {document:?} with phase {phase:?} at {boundary:?}"
            );
        }
    }

    fn poison_mutex<T: Send>(mutex: &Mutex<T>) {
        thread::scope(|scope| {
            let worker = scope.spawn(|| {
                let _guard = mutex.lock().expect("test mutex starts unpoisoned");
                panic!("poison test mutex");
            });
            assert!(
                worker.join().is_err(),
                "worker must panic while holding the mutex"
            );
        });
    }

    #[test]
    fn poisoned_process_locks_terminalize_without_reactivation() {
        let owner_thread = thread::current().id();

        let lifecycle = ProcessRuntime::new(owner_thread);
        poison_mutex(&lifecycle.lifecycle);
        assert!(
            !lifecycle.is_terminal(),
            "poison is detected on lock access"
        );
        assert!(
            matches!(lifecycle.ensure_live(), Err(BlError::DependencyError(_))),
            "reading a poisoned lifecycle lock must report a dependency error",
        );
        assert!(
            lifecycle.is_terminal(),
            "lifecycle lock poison must terminalize the process"
        );
        assert_eq!(lifecycle.lifecycle().state, SessionState::Invalidated);
        assert!(
            matches!(lifecycle.activate(), Err(BlError::DependencyError(_))),
            "a poisoned lifecycle must reject activation",
        );
        assert!(lifecycle.is_terminal(), "terminal state must stay sticky");

        let handlers = ProcessRuntime::new(owner_thread);
        poison_mutex(&handlers.handlers);
        assert!(!handlers.is_terminal(), "poison is detected on lock access");
        assert!(
            matches!(
                handlers.handler_identities(),
                Err(BlError::DependencyError(_))
            ),
            "a poisoned handler registry lock must block identity lookup",
        );
        assert!(
            handlers.is_terminal(),
            "handler lock poison must terminalize the process"
        );
        assert!(
            matches!(handlers.ensure_live(), Err(BlError::DependencyError(_))),
            "liveness must reject the process after handler lock poison",
        );
        assert!(
            matches!(handlers.activate(), Err(BlError::DependencyError(_))),
            "activation must stay blocked after handler lock poison",
        );
        assert!(handlers.is_terminal(), "terminal state must stay sticky");
    }

    #[test]
    fn off_owner_error_precedes_terminal_state_in_both_entry_gates() {
        let owner_thread = thread::current().id();
        let process = Arc::new(ProcessRuntime::active_for_test(owner_thread));
        process.mark_terminal();
        let error = thread::spawn(move || process.ensure_live())
            .join()
            .expect("process liveness check must not panic")
            .expect_err("off-owner access must be rejected");
        assert!(
            matches!(error, BlError::ValueError(_)),
            "process liveness must report the thread violation first, got {error:?}",
        );

        let runtime = SessionRuntime::active_for_test(owner_thread);
        runtime.process.mark_terminal();
        let error = thread::spawn(move || runtime.entry_state(SessionEntry::Stable))
            .join()
            .expect("session entry check must not panic")
            .expect_err("off-owner session entry must be rejected");
        assert!(
            matches!(error, BlError::ValueError(_)),
            "session entry must report the thread violation first, got {error:?}",
        );
    }

    #[test]
    fn cache_clear_failures_retain_every_error_in_order() {
        let mut failure = None;
        retain_cache_clear_error(&mut failure, BlError::ValueError("first".into()));
        retain_cache_clear_error(&mut failure, BlError::DependencyError("second".into()));
        retain_cache_clear_error(
            &mut failure,
            BlError::StaleDocument {
                expected_epoch: 3,
                actual_epoch: Some(4),
            },
        );

        let Some(BlError::PrimaryAndCleanup { primary, cleanup }) = failure else {
            panic!("all cache clear errors must be retained");
        };
        assert!(
            matches!(
                *primary,
                BlError::PrimaryAndCleanup { primary, cleanup }
                    if matches!(*primary, BlError::ValueError(ref message) if message == "first")
                        && matches!(
                            *cleanup,
                            BlError::DependencyError(ref message) if message == "second"
                        )
            ),
            "the first cache failure must precede the second in the error chain",
        );
        assert!(
            matches!(
                *cleanup,
                BlError::StaleDocument {
                    expected_epoch: 3,
                    actual_epoch: Some(4),
                }
            ),
            "the cache error chain must end with stale epochs 3 and 4, got {cleanup:?}",
        );
    }

    #[test]
    fn transition_finish_preserves_callback_failure_with_cleanup_failure() {
        let _python = test_tracing::python_test_lock();
        let process = ProcessRuntime::active_for_test(thread::current().id());
        process
            .begin_project_transition()
            .expect("begin transition");
        process.load_pre();
        process.load_pre();

        let result = process.finish_project_transition_with_cleanup(|| {
            process.mark_terminal();
            Err(BlError::DependencyError("cache cleanup failed".into()))
        });
        let Err(BlError::PrimaryAndCleanup { primary, cleanup }) = result else {
            panic!("transition and cleanup errors must both be returned: {result:?}");
        };
        assert!(
            matches!(
                *primary,
                BlError::DependencyError(ref message)
                    if message.contains("callbacks were ambiguous")
            ),
            "the primary error must identify ambiguous load callbacks, got {primary:?}",
        );
        assert!(
            matches!(
                *cleanup,
                BlError::DependencyError(ref message) if message == "cache cleanup failed"
            ),
            "the callback error must retain its cache cleanup failure, got {cleanup:?}",
        );
        assert_eq!(process.document(), DocumentState::Invalidated);
        assert!(
            process.is_terminal(),
            "cleanup failure after ambiguous callbacks is terminal"
        );
    }

    #[test]
    fn transition_epoch_overflow_preserves_cleanup_failure() {
        let _python = test_tracing::python_test_lock();
        let process = ProcessRuntime::active_for_test(thread::current().id());
        process
            .begin_project_transition()
            .expect("begin transition");
        process.load_pre();
        process.load_post();
        process.set_next_epoch_for_test(u64::MAX);

        let result = process.finish_project_transition_with_cleanup(|| {
            process.mark_terminal();
            Err(BlError::DependencyError("cache cleanup failed".into()))
        });
        let Err(BlError::PrimaryAndCleanup { primary, cleanup }) = result else {
            panic!("epoch and cleanup errors must both be returned: {result:?}");
        };
        assert!(
            matches!(
                *primary,
                BlError::ValueError(ref message) if message.contains("epoch overflowed")
            ),
            "the primary error must identify document epoch overflow, got {primary:?}",
        );
        assert!(
            matches!(
                *cleanup,
                BlError::DependencyError(ref message) if message == "cache cleanup failed"
            ),
            "the epoch overflow error must retain the cache cleanup failure, got {cleanup:?}",
        );
        assert_eq!(process.document(), DocumentState::Invalidated);
        assert!(
            process.is_terminal(),
            "failed cache cleanup after epoch overflow is terminal"
        );
    }

    #[test]
    fn explicit_transition_failure_preserves_operator_and_cleanup_errors() {
        let session = active_test_session();
        let mut transition = DocumentTransitionGuard::new(&session);
        transition.started = true;

        let error = transition.fail_with_primary_and_cleanup(
            BlError::ValueError("operator failed".into()),
            || {
                session.runtime.process.mark_terminal();
                Err(BlError::DependencyError("cache cleanup failed".into()))
            },
        );
        assert!(
            matches!(
                error,
                BlError::PrimaryAndCleanup { primary, cleanup }
                    if matches!(
                        *primary,
                        BlError::ValueError(ref message) if message == "operator failed"
                    ) && matches!(
                        *cleanup,
                        BlError::DependencyError(ref message) if message == "cache cleanup failed"
                    )
            ),
            "explicit transition failure must pair the operator error with its cleanup error",
        );
        assert!(!transition.started, "cleanup must remain at-most-once");
        assert_eq!(session.runtime.process.state(), SessionState::Invalidated);
        transition
            .fail()
            .expect("a second fail must not repeat cleanup");
    }

    #[test]
    fn compatibility_rejection_trace_omits_path() {
        let secret_path = "/private/users/alice/blender/python";
        let error = BlError::DependencyError(format!("interpreter at {secret_path} is invalid"));
        let ((), capture) = test_tracing::with_capture(|| {
            log_compatibility_rejection(&error);
        });
        let event = capture.events_named("blender session compatibility rejected")[0];
        assert_eq!(event.field("status"), Some("error"));
        assert_eq!(event.field("category"), Some("dependency"));
        assert!(
            !format!("{event:?}").contains(secret_path),
            "compatibility rejection tracing must omit the interpreter path",
        );
        assert!(
            error.to_string().contains(secret_path),
            "the returned compatibility error must keep the interpreter path, got {error:?}",
        );
    }

    // Override state needs Python managers, and a live override changes each transition's outcome
    // (terminal invalidation or rejection), so the Python-backed `temp_override` tests cover it:
    // `external_load_with_live_override_stays_terminal`, `project_transition_rejects_live_override`
    // and `invalidation_releases_managers_after_registry_borrow`. Every transition below reaches it
    // through the same `clear_document_caches` call these probes observe.
    fn assert_document_cache_fanout(transition: impl FnOnce()) {
        let mode = object::document_cache_probe_for_test();
        let mesh = mesh_geometry::document_cache_probe_for_test();
        let nodes = nodes::document_cache_probe_for_test();
        let physics = physics::document_cache_probe_for_test();
        transition();
        mode();
        mesh();
        nodes().expect("node document cache probe must clear");
        physics();
    }

    #[test]
    fn document_lifecycle_clears_each_cache_through_its_lookup() {
        const CHILD: &str = "BLR_DOCUMENT_CACHE_FANOUT_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "runtime::session::tests::document_lifecycle_clears_each_cache_through_its_lookup",
                CHILD,
                "1",
            );
            return;
        }
        let transitions: [fn(&ProcessRuntime); 5] = [
            |process| {
                process
                    .begin_project_transition()
                    .expect("begin transition");
            },
            ProcessRuntime::load_pre,
            ProcessRuntime::load_post_fail,
            |process| {
                let _ = process.invalidate_document();
            },
            ProcessRuntime::invalidate,
        ];
        for transition in transitions {
            let process = ProcessRuntime::active_for_test(thread::current().id());
            assert_document_cache_fanout(|| transition(&process));
        }
        // Seed AFTER begin so this proves finish's own failure clear, not begin's clear.
        let process = ProcessRuntime::active_for_test(thread::current().id());
        process
            .begin_project_transition()
            .expect("begin transition");
        assert_document_cache_fanout(|| {
            let result = process.finish_project_transition();
            assert!(
                matches!(result, Err(BlError::DependencyError(_))),
                "finish without load_post must report a dependency error, got {result:?}"
            );
            assert_eq!(process.document(), DocumentState::Invalidated);
        });
        // Seed AFTER begin so this proves load_post_fail's project-phase clear.
        let process = ProcessRuntime::active_for_test(thread::current().id());
        process
            .begin_project_transition()
            .expect("begin transition");
        assert_document_cache_fanout(|| {
            process.load_post_fail();
            assert_eq!(
                process.document(),
                DocumentState::Transitioning(TransitionOrigin::Project)
            );
        });
        let process = ProcessRuntime::active_for_test(thread::current().id());
        process.load_pre();
        process.set_next_epoch_for_test(u64::MAX);
        assert_document_cache_fanout(|| {
            process.load_post();
            assert_eq!(process.document(), DocumentState::Invalidated);
        });
        let process = ProcessRuntime::active_for_test(thread::current().id());
        process
            .begin_project_transition()
            .expect("begin transition");
        process.load_pre();
        process.load_post();
        process.set_next_epoch_for_test(u64::MAX);
        assert_document_cache_fanout(|| {
            assert!(
                matches!(
                    process.finish_project_transition(),
                    Err(BlError::ValueError(_))
                ),
                "epoch overflow during project finish must report a value error",
            );
            assert_eq!(process.document(), DocumentState::Invalidated);
        });
    }

    fn active_test_session() -> BlenderSession {
        BlenderSession {
            runtime: Rc::new(SessionRuntime::active_for_test(thread::current().id())),
        }
    }

    #[test]
    fn wrong_thread_is_rejected_before_python_access() {
        const CHILD: &str = "BLR_SESSION_WRONG_THREAD_CHILD";
        if env::var_os(CHILD).is_some() {
            thread_safety::claim_owner().expect("test thread should claim the owner");
            let result = thread::spawn(|| {
                matches!(BlenderSession::initialize(), Err(BlError::ValueError(_)))
            })
            .join()
            .expect("wrong-thread probe should not panic");
            assert!(
                result,
                "initialization off the owner thread must return a value error"
            );
            return;
        }

        test_child::run_exact_child(
            "runtime::session::tests::wrong_thread_is_rejected_before_python_access",
            CHILD,
            "1",
        );
    }

    #[test]
    fn runtime_reset_is_process_scoped() {
        const CHILD: &str = "BLR_SESSION_RESET_POLICY_CHILD";
        if env::var_os(CHILD).is_some() {
            let owner = thread_safety::claim_owner().expect("child process starts unclaimed");
            assert_eq!(thread_safety::bpy_thread_id(), Some(owner));
            return;
        }

        // A child process starts with a fresh owner registry. There is intentionally no in-process
        // reset API because Python/Blender finalization is not safe for this embedded runtime.
        test_child::run_exact_child(
            "runtime::session::tests::runtime_reset_is_process_scoped",
            CHILD,
            "1",
        );
    }

    #[test]
    fn unmatched_child_filter_is_not_accepted_as_a_pass() {
        let missing_test = "runtime::session::tests::intentionally_missing_child_test";
        let output = Command::new(env::current_exe().expect("test binary path"))
            .args(["--exact", missing_test])
            .output()
            .expect("child test process should start");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success(),
            "libtest no-match control changed: {stdout}"
        );
        assert!(
            stdout.lines().any(|line| {
                line.starts_with("test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured;")
            }),
            "the unmatched filter must produce a zero-test summary, got {stdout}",
        );
        assert!(
            test_child::validate_child_test_passed(&output, missing_test).is_err(),
            "zero-test child must fail the exact-child-result assertion"
        );
    }

    #[test]
    fn invalidation_is_shared_and_blocks_attachment_entry() {
        const CHILD: &str = "BLR_SESSION_INVALIDATION_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "runtime::session::tests::invalidation_is_shared_and_blocks_attachment_entry",
                CHILD,
                "1",
            );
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
            matches!(
                result,
                Err(BlError::DependencyError(message)) if message.contains("invalidated")
            ),
            "the cloned session must report invalidation when attaching to Python",
        );
        assert!(
            !closure_called.get(),
            "an invalidated clone must never enter the Python closure"
        );
        assert_eq!(clone.runtime.process.state(), SessionState::Invalidated);
    }

    #[test]
    fn document_epoch_check_accepts_the_session_startup_document() {
        const CHILD: &str = "BLR_SESSION_STARTUP_EPOCH_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "runtime::session::tests::document_epoch_check_accepts_the_session_startup_document",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| {
            install_fake_bpy(py, blr_sys::BLENDER_VERSION);
            // No project attaches the startup document, so its epoch is session-owned. Safe
            // operations on it compare epochs only; project ownership is the project's own check.
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let epoch = access.temp_override_epoch()?;
            assert!(
                access.ensure_document_epoch(epoch).is_ok(),
                "safe access must accept the startup document at epoch {epoch}",
            );
            assert!(
                matches!(
                    access.ensure_document_epoch(epoch + 1),
                    Err(BlError::StaleDocument {
                        expected_epoch,
                        actual_epoch: Some(actual),
                    }) if expected_epoch == epoch + 1 && actual == epoch
                ),
                "stale access must report the requested epoch and startup epoch {epoch}",
            );
            Ok::<(), BlError>(())
        })
        .expect("startup document epoch check");
    }

    #[test]
    fn retained_access_rejects_use_after_terminal_invalidation() {
        const CHILD: &str = "BLR_SESSION_RETAINED_ACCESS_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "runtime::session::tests::retained_access_rejects_use_after_terminal_invalidation",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| {
            install_fake_bpy(py, blr_sys::BLENDER_VERSION);
            py.run(
                c"import bpy\nclass Context:\n    property_calls = 0\n    exit_calls = 0\n    @property\n    def temp_override(self):\n        self.property_calls += 1\n        context = self\n        class Manager:\n            def __enter__(self):\n                return None\n            def __exit__(self, *exc):\n                context.exit_calls += 1\n                raise RuntimeError('injected fake override exit failure')\n        return lambda *args, **kwargs: Manager()\nbpy.context = Context()\n",
                None,
                None,
            )?;
            let session = BlenderSession::from_attached(py)?;
            let _project = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let epoch = access.temp_override_epoch()?;
            assert!(access.ensure_live().is_ok(), "access must be live before override failure");
            assert!(
                access.ensure_document_epoch(epoch).is_ok(),
                "access must accept the active project's epoch {epoch}",
            );
            assert!(
                matches!(
                    access.ensure_document_epoch(epoch + 1),
                    Err(BlError::StaleDocument { .. })
                ),
                "access must reject a project epoch newer than {epoch}",
            );

            let overrides = PyDict::new(py);
            let mut guard = TempOverride::try_new(access, &overrides)?;
            assert!(
                matches!(guard.close(access), Err(BlError::PyError(_))),
                "closing the override must return the injected Python exit error",
            );

            assert!(
                matches!(
                    access.ensure_live(),
                    Err(BlError::DependencyError(message)) if message.contains("invalidated")
                ),
                "failed override exit must invalidate retained access",
            );
            assert!(
                matches!(
                    access.checked_python(),
                    Err(BlError::DependencyError(message)) if message.contains("invalidated")
                ),
                "retained access must deny Python after override exit fails",
            );
            assert!(
                matches!(
                    TempOverride::try_new(access, &overrides),
                    Err(BlError::DependencyError(message)) if message.contains("invalidated")
                ),
                "invalidated access must refuse to open another override",
            );
            let request = OperatorRequest::new(
                OperatorId::new("test", "operation"),
                OperatorArguments::new(),
            );
            let mut executor = crate::runtime::BlenderOperatorExecutor::new(access);
            assert!(
                matches!(
                    OperatorExecutor::execute(&mut executor, &request),
                    Err(OperatorExecutionError::Adapter(_))
                ),
                "an executor holding invalidated access must fail at the adapter boundary",
            );
            assert_eq!(
                py.import("bpy")?
                    .getattr("context")?
                    .getattr("property_calls")?
                    .extract::<usize>()?,
                1,
                "retained access must reject before a second Python property query"
            );
            assert_eq!(
                py.import("bpy")?
                    .getattr("context")?
                    .getattr("exit_calls")?
                    .extract::<usize>()?,
                1,
                "failed __exit__ must be attempted exactly once"
            );
            Ok::<(), BlError>(())
        })
        .expect("retained-access child must complete");
    }

    #[test]
    fn retained_runtime_guard_rejects_terminal_invalidation() {
        const CHILD: &str = "BLR_SESSION_RETAINED_RUNTIME_GUARD_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "runtime::session::tests::retained_runtime_guard_rejects_terminal_invalidation",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| {
            install_fake_bpy(py, blr_sys::BLENDER_VERSION);
            let session = BlenderSession::from_attached(py)?;
            let sibling = session.clone();
            let access = session.access(py)?;
            let process = Arc::clone(&session.runtime.process);
            let next_epoch = process.lifecycle().next_epoch;
            assert!(access.ensure_live().is_ok(), "the retained guard must start live");
            assert!(
                Arc::ptr_eq(&process, &sibling.runtime.process),
                "cloning the session must share the live process runtime",
            );

            let wrong_thread = Arc::clone(&process);
            let error = thread::spawn(move || wrong_thread.ensure_live())
                .join()
                .expect("owner check must not panic")
                .expect_err("the non-owner must be rejected");
            assert!(
                matches!(
                    error,
                    BlError::ValueError(message)
                        if message == "Cannot use the Python API of Blender from a thread other than its owner."
                ),
                "off-owner liveness must return the Blender thread ownership error",
            );
            assert_eq!(process.lifecycle().next_epoch, next_epoch);

            process.invalidate();
            process.invalidate();
            assert_eq!(process.state(), SessionState::Invalidated);
            assert_eq!(process.lifecycle().next_epoch, next_epoch);
            assert!(
                Arc::ptr_eq(&process, &sibling.runtime.process),
                "the clone must keep the same process runtime after repeated invalidation",
            );
            assert!(
                matches!(
                    access.ensure_live(),
                    Err(BlError::DependencyError(message)) if message.contains("invalidated")
                ),
                "a retained guard must observe terminal state on its next liveness query",
            );
            Ok::<(), BlError>(())
        })
        .expect("retained-runtime-guard child must complete");
    }

    #[test]
    fn independently_constructed_sessions_share_runtime_invalidation() {
        let _python = test_tracing::python_test_lock();
        let first = active_test_session();
        let second = BlenderSession {
            runtime: Rc::new(SessionRuntime {
                process: Arc::clone(&first.runtime.process),
            }),
        };

        first.runtime.invalidate();

        assert!(
            matches!(
                second.runtime.ensure_entry(),
                Err(BlError::DependencyError(message)) if message.contains("invalidated")
            ),
            "a separate session must reject entry after the shared runtime is invalidated",
        );
    }

    #[test]
    fn stale_project_is_rejected_before_blender_access() {
        let _python = test_tracing::python_test_lock();
        let session = active_test_session();
        let project = BlendProject::from_session_epoch_for_test(&session, 1);

        let _ = session.runtime.process.invalidate_document();

        assert!(
            matches!(
                project.save("stale.blend"),
                Err(BlError::StaleDocument { .. })
            ),
            "saving a project whose document was invalidated must report staleness",
        );
        assert!(
            matches!(project.save(""), Err(BlError::StaleDocument { .. })),
            "stale document rejection must precede empty save path validation",
        );
        assert!(
            matches!(
                project.import_default("unsupported.invalid"),
                Err(BlError::StaleDocument { .. })
            ),
            "stale document rejection must precede import format selection",
        );
        assert!(
            matches!(
                project.export_default("unsupported.invalid"),
                Err(BlError::StaleDocument { .. })
            ),
            "stale document rejection must precede export format selection",
        );
        assert!(
            matches!(
                project.import(&ObjImporter::default(), "missing.obj"),
                Err(BlError::StaleDocument { .. })
            ),
            "stale document rejection must precede access to the missing obj input",
        );
        assert!(
            matches!(
                project.export(&ObjExporter::default(), "stale.obj"),
                Err(BlError::StaleDocument { .. })
            ),
            "an invalidated project must reject explicit obj export before Python entry",
        );
        assert!(
            matches!(
                project.append_objects("missing-library.blend", &[] as &[&str]),
                Err(BlError::StaleDocument { .. })
            ),
            "append must reject an invalidated document before resolving the source library",
        );
        assert!(
            matches!(
                project.link_objects("missing-library.blend", &[] as &[&str]),
                Err(BlError::StaleDocument { .. })
            ),
            "link must reject an invalidated document even for an empty object list",
        );
    }

    #[test]
    fn stale_project_operations_do_not_dispatch_python_operators() {
        const CHILD: &str = "BLR_SESSION_STALE_PROJECT_OPERATIONS_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "runtime::session::tests::stale_project_operations_do_not_dispatch_python_operators",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| {
            use std::ffi::CString;

            install_fake_bpy(py, blr_sys::BLENDER_VERSION);
            let session = BlenderSession::from_attached(py)?;
            let project = BlendProject::empty(&session)?;
            let handlers = py.import("bpy")?.getattr("app")?.getattr("handlers")?;
            handlers
                .getattr("load_pre")?
                .call_method1("__getitem__", (0,))?
                .call0()?;
            handlers
                .getattr("load_post")?
                .call_method1("__getitem__", (0,))?
                .call0()?;

            let instrumentation = CString::new(concat!(
                "import bpy, types\n",
                "counter = {'save': 0, 'import': 0, 'export': 0, 'library': 0}\n",
                "def counted(name):\n",
                "    def operator(**kwargs):\n",
                "        counter[name] += 1\n",
                "        return {'FINISHED'}\n",
                "    operator.poll = lambda: True\n",
                "    return operator\n",
                "bpy.ops.wm.save_mainfile = counted('save')\n",
                "bpy.ops.import_scene = types.SimpleNamespace(obj=counted('import'))\n",
                "bpy.ops.export_scene = types.SimpleNamespace(obj=counted('export'))\n",
                "class Libraries:\n",
                "    def load(self, *args, **kwargs):\n",
                "        counter['library'] += 1\n",
                "        raise RuntimeError('stale project reached bpy.data.libraries.load')\n",
                "bpy.data.libraries = Libraries()\n",
            ))
            .expect("instrumentation source has no interior NUL");
            py.run(instrumentation.as_c_str(), None, None)?;

            let import_path =
                env::temp_dir().join(format!("blr-stale-import-{}.obj", process::id()));
            fs::write(&import_path, b"not dispatched")?;
            assert!(
                matches!(
                    project.save("stale.blend"),
                    Err(BlError::StaleDocument { .. })
                ),
                "save must reject the old project after the load callbacks replace its document",
            );
            assert!(
                matches!(
                    project.import(&ObjImporter::default(), &import_path),
                    Err(BlError::StaleDocument { .. })
                ),
                "obj import into the replaced document must report staleness for {import_path:?}",
            );
            assert!(
                matches!(
                    project.export(&ObjExporter::default(), "stale.obj"),
                    Err(BlError::StaleDocument { .. })
                ),
                "obj export from the replaced document must fail before operator dispatch",
            );
            assert!(
                matches!(
                    project.append_objects("missing-library.blend", &[] as &[&str]),
                    Err(BlError::StaleDocument { .. })
                ),
                "append into a replaced document must fail before the library loader runs",
            );
            assert!(
                matches!(
                    project.link_objects("missing-library.blend", &[] as &[&str]),
                    Err(BlError::StaleDocument { .. })
                ),
                "link into a replaced document must report staleness before library dispatch",
            );
            py.run(
                c"assert counter == {'save': 0, 'import': 0, 'export': 0, 'library': 0}\n",
                None,
                None,
            )?;
            fs::remove_file(import_path)?;
            Ok::<(), BlError>(())
        })
        .expect("stale-project operation child must complete");
    }

    #[test]
    fn document_callbacks_replace_the_generation_without_resurrecting_the_old_one() {
        let _python = test_tracing::python_test_lock();
        let process = ProcessRuntime::active_for_test(thread::current().id());
        assert_eq!(
            process.document(),
            DocumentState::Ready {
                epoch: 1,
                ownership: ReadyOwnership::Project,
            }
        );

        process.load_post();
        assert_eq!(
            process.document(),
            DocumentState::Ready {
                epoch: 1,
                ownership: ReadyOwnership::Project,
            }
        );

        process.load_pre();
        assert_eq!(
            process.document(),
            DocumentState::Transitioning(TransitionOrigin::External)
        );

        process.load_post();
        assert_eq!(
            process.document(),
            DocumentState::Ready {
                epoch: 2,
                ownership: ReadyOwnership::External,
            }
        );

        process.load_post_fail();
        assert_eq!(process.document(), DocumentState::Invalidated);
        process.load_post();
        assert_eq!(process.document(), DocumentState::Invalidated);
        assert_eq!(process.lifecycle().next_epoch, 2);
    }

    #[test]
    fn project_transition_accepts_only_one_callback_pair() {
        let _python = test_tracing::python_test_lock();
        let process = ProcessRuntime::active_for_test(thread::current().id());
        process
            .begin_project_transition()
            .expect("active test session should begin a transition");

        process.load_pre();
        process.load_post();

        assert_eq!(
            process.document(),
            DocumentState::Transitioning(TransitionOrigin::Project)
        );
        process
            .finish_project_transition()
            .expect("one matching callback pair should complete the transition");
        assert_eq!(
            process.document(),
            DocumentState::Ready {
                epoch: 2,
                ownership: ReadyOwnership::Project,
            }
        );
    }

    #[test]
    fn nested_project_callbacks_make_the_outer_transition_ambiguous() {
        let _python = test_tracing::python_test_lock();
        let process = ProcessRuntime::active_for_test(thread::current().id());
        process
            .begin_project_transition()
            .expect("active test session should begin a transition");

        process.load_pre();
        process.load_pre();
        process.load_post();
        process.load_post();

        assert_eq!(
            process.document(),
            DocumentState::Transitioning(TransitionOrigin::Project)
        );
        assert!(
            process.finish_project_transition().is_err(),
            "project finish must reject nested load callback pairs",
        );
        assert_eq!(process.document(), DocumentState::Invalidated);
    }

    #[test]
    fn callbacks_after_outer_post_make_the_transition_ambiguous() {
        let _python = test_tracing::python_test_lock();
        let process = ProcessRuntime::active_for_test(thread::current().id());
        process
            .begin_project_transition()
            .expect("active test session should begin a transition");

        process.load_pre();
        process.load_post();
        assert_eq!(
            process.document(),
            DocumentState::Transitioning(TransitionOrigin::Project)
        );

        process.load_pre();
        process.load_post();

        assert_eq!(
            process.document(),
            DocumentState::Transitioning(TransitionOrigin::Project)
        );
        assert!(
            process.finish_project_transition().is_err(),
            "project finish must reject a second pair after the outer load completed",
        );
        assert_eq!(process.document(), DocumentState::Invalidated);
    }

    #[test]
    fn extra_project_callback_without_pre_is_rejected() {
        let _python = test_tracing::python_test_lock();
        let process = ProcessRuntime::active_for_test(thread::current().id());
        process
            .begin_project_transition()
            .expect("active test session should begin a transition");

        process.load_post();

        assert_eq!(
            process.document(),
            DocumentState::Transitioning(TransitionOrigin::Project)
        );
        assert!(
            process.finish_project_transition().is_err(),
            "project finish must reject a load_post without a matching load_pre",
        );
        assert_eq!(process.document(), DocumentState::Invalidated);
    }

    #[test]
    fn project_callback_failure_stays_ambiguous_until_outer_finish() {
        let _python = test_tracing::python_test_lock();
        let process = ProcessRuntime::active_for_test(thread::current().id());
        process
            .begin_project_transition()
            .expect("active test session should begin a transition");

        process.load_pre();
        process.load_post_fail();
        process.load_pre();
        process.load_post();

        assert_eq!(
            process.document(),
            DocumentState::Transitioning(TransitionOrigin::Project)
        );
        assert!(
            process.finish_project_transition().is_err(),
            "a later successful load pair must not erase the earlier load failure",
        );
        assert_eq!(process.document(), DocumentState::Invalidated);
    }

    #[test]
    fn project_transition_epoch_overflow_is_terminal_at_finish() {
        let _python = test_tracing::python_test_lock();
        let process = ProcessRuntime::active_for_test(thread::current().id());
        process.set_next_epoch_for_test(u64::MAX);
        process
            .begin_project_transition()
            .expect("active test session should begin a transition");
        process.load_pre();
        process.load_post();

        assert!(
            matches!(
                process.finish_project_transition(),
                Err(BlError::ValueError(message)) if message.contains("epoch overflowed")
            ),
            "a valid load pair must still fail if assigning its document epoch would overflow",
        );
        assert_eq!(process.document(), DocumentState::Invalidated);
        assert_eq!(process.lifecycle().next_epoch, u64::MAX);
    }

    #[test]
    fn document_epoch_overflow_is_terminal_for_document_liveness() {
        let _python = test_tracing::python_test_lock();
        let process = ProcessRuntime::active_for_test(thread::current().id());
        process.set_next_epoch_for_test(u64::MAX);

        process.load_pre();
        process.load_post();

        assert_eq!(process.document(), DocumentState::Invalidated);
        assert_eq!(process.lifecycle().next_epoch, u64::MAX);
    }

    #[test]
    fn foreign_thread_load_callback_terminally_invalidates_without_unwinding() {
        let _python = test_tracing::python_test_lock();
        let process = Arc::new(ProcessRuntime::active_for_test(thread::current().id()));
        let foreign = Arc::clone(&process);
        let result = thread::spawn(move || foreign.load_pre()).join();

        assert!(result.is_ok(), "foreign callback must not unwind");
        assert_eq!(process.state(), SessionState::Invalidated);
        assert_eq!(process.document(), DocumentState::Invalidated);
    }

    #[test]
    fn concurrent_foreign_callbacks_leave_one_terminal_lifecycle_state() {
        use std::sync::Barrier;
        let _python = test_tracing::python_test_lock();

        let process = Arc::new(ProcessRuntime::active_for_test(thread::current().id()));
        let barrier = Arc::new(Barrier::new(3));
        let first = Arc::clone(&process);
        let first_barrier = Arc::clone(&barrier);
        let first_thread = thread::spawn(move || {
            first_barrier.wait();
            first.load_post();
        });
        let second = Arc::clone(&process);
        let second_barrier = Arc::clone(&barrier);
        let second_thread = thread::spawn(move || {
            second_barrier.wait();
            second.load_post_fail();
        });
        barrier.wait();
        first_thread.join().expect("first callback should join");
        second_thread.join().expect("second callback should join");

        let lifecycle = process.lifecycle();
        assert_eq!(lifecycle.state, SessionState::Invalidated);
        assert_eq!(lifecycle.document, DocumentState::Invalidated);
    }

    #[test]
    fn reentrant_load_post_fail_invalidates_with_python_success() {
        const CHILD: &str = "BLR_SESSION_REENTRANT_POST_FAIL_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "runtime::session::tests::reentrant_load_post_fail_invalidates_with_python_success",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| {
            install_fake_bpy(py, blr_sys::BLENDER_VERSION);
            let session = BlenderSession::from_attached(py)?;
            let project = BlendProject::empty(&session)?;
            let entered = Cell::new(false);
            let result = session.with_python(|access| {
                entered.set(true);
                let handlers = access
                    .raw_python()
                    .import("bpy")?
                    .getattr("app")?
                    .getattr("handlers")?;
                handlers.getattr("load_post_fail")?.get_item(0)?.call0()?;
                Ok::<(), BlError>(())
            });

            assert!(
                entered.get(),
                "the callback must run from inside an admitted Python closure"
            );
            assert!(
                matches!(result, Err(BlError::StaleDocument { .. })),
                "reentrant load failure must override the successful closure, got {result:?}",
            );
            assert_eq!(session.runtime.document(), DocumentState::Invalidated);
            assert!(
                matches!(
                    project.save("reentrant-stale.blend"),
                    Err(BlError::StaleDocument { .. })
                ),
                "the project must reject save after the reentrant load failure",
            );
            Ok::<(), BlError>(())
        })
        .expect("reentrant load-post-fail child must complete");
    }

    #[test]
    fn foreign_python_load_callback_invalidates_before_safe_entry() {
        const CHILD: &str = "BLR_SESSION_FOREIGN_CALLBACK_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "runtime::session::tests::foreign_python_load_callback_invalidates_before_safe_entry",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        let session = Python::attach(|py| {
            install_fake_bpy(py, blr_sys::BLENDER_VERSION);
            BlenderSession::from_attached(py)
        })
        .expect("fake bpy must activate");

        let callback_succeeded = thread::spawn(|| {
            Python::attach(|py| {
                let handlers = py.import("bpy")?.getattr("app")?.getattr("handlers")?;
                handlers.getattr("load_pre")?.get_item(0)?.call0()?;
                Ok::<bool, PyErr>(true)
            })
            .expect("foreign Python callback attachment must not panic")
        })
        .join()
        .expect("foreign callback thread should join");
        assert!(
            callback_succeeded,
            "the off-owner load_pre callback must return normally"
        );

        let entered = Cell::new(false);
        let result = session.with_python(|_| {
            entered.set(true);
            Ok::<(), BlError>(())
        });
        assert!(
            matches!(
                result,
                Err(BlError::DependencyError(message)) if message.contains("invalidated")
            ),
            "the foreign load callback must invalidate the session before its next Python entry",
        );
        assert!(!entered.get(), "stale entry must fail before Python body");
    }

    #[test]
    fn transition_completion_requires_a_load_post_callback() {
        let _python = test_tracing::python_test_lock();
        let session = active_test_session();
        session
            .runtime
            .begin_document_transition()
            .expect("active test session should begin a transition");

        let result = session.runtime.finish_document_transition();

        assert!(
            matches!(
                result,
                Err(BlError::DependencyError(message))
                    if message.contains("without invoking load_post")
            ),
            "finishing without load_post must identify the missing callback",
        );
        assert_eq!(session.runtime.document(), DocumentState::Invalidated);
    }

    #[test]
    fn transition_guard_invalidates_after_dispatch_unwinds() {
        let _python = test_tracing::python_test_lock();
        // The fake session does not initialize Python; the unwind path must remain Rust-only.
        let session = active_test_session();
        let result = panic::catch_unwind(AssertUnwindSafe(|| {
            let mut guard = session.document_transition_guard();
            guard
                .begin()
                .expect("active test session should begin a transition");
            assert_eq!(
                session.runtime.document(),
                DocumentState::Transitioning(TransitionOrigin::Project)
            );
            panic!("injected dispatch panic");
        }));

        assert!(
            result.is_err(),
            "the injected dispatch panic must reach the unwind handler"
        );
        assert_eq!(session.runtime.document(), DocumentState::Invalidated);
    }

    #[test]
    fn lifecycle_is_monotonic_after_invalidation() {
        let _python = test_tracing::python_test_lock();
        let session = active_test_session();
        assert_eq!(session.runtime.process.state(), SessionState::Active);
        assert_eq!(session.owner_thread(), thread::current().id());

        session.runtime.invalidate();
        session.runtime.invalidate();

        assert_eq!(session.runtime.process.state(), SessionState::Invalidated);
        assert!(
            matches!(
                session.runtime.ensure_entry(),
                Err(BlError::DependencyError(message)) if message.contains("fresh process")
            ),
            "safe entry after terminal invalidation must require a fresh process",
        );
    }

    #[test]
    fn invalidation_and_release_events_are_captured() {
        use tracing::Level;
        let _python = test_tracing::python_test_lock();

        let ((), log) = test_tracing::with_capture(|| {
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
        assert_eq!(invalidated.fields, [] as [(String, String); 0]);
        let released = &log.events[1];
        assert_eq!(released.level, Level::DEBUG);
        assert_eq!(released.field_keys(), ["session_state"]);
        assert_eq!(released.field("session_state"), Some("invalidated"));
    }

    /// Installs a fake `bpy` in `sys.modules` reporting `version`, with a
    /// `bpy.ops.test.finished` operator. Only for child-process tests: the fake is
    /// process-global and is deliberately not removed.
    fn install_fake_bpy(py: Python<'_>, version: (u64, u64, u64)) {
        use std::ffi::CString;

        let code = format!(
            concat!(
                "import sys, types\n",
                "fake_bpy = types.SimpleNamespace()\n",
                "fake_bpy.app = types.SimpleNamespace()\n",
                "fake_bpy.app.version = ({}, {}, {})\n",
                "fake_bpy.app.handlers = types.SimpleNamespace()\n",
                "fake_bpy.app.handlers.load_pre = []\n",
                "fake_bpy.app.handlers.load_post = []\n",
                "fake_bpy.app.handlers.load_post_fail = []\n",
                "def persistent(callback):\n",
                "    callback._bpy_persistent = None\n",
                "    return callback\n",
                "fake_bpy.app.handlers.persistent = persistent\n",
                "fake_bpy.data = types.SimpleNamespace()\n",
                "fake_bpy.ops = types.SimpleNamespace()\n",
                "fake_bpy.ops.wm = types.SimpleNamespace()\n",
                "def poll_true():\n",
                "    return True\n",
                "def read_factory_settings(**kwargs):\n",
                "    [handler() for handler in list(fake_bpy.app.handlers.load_pre)]\n",
                "    [handler() for handler in list(fake_bpy.app.handlers.load_post)]\n",
                "    return {{'FINISHED'}}\n",
                "read_factory_settings.poll = poll_true\n",
                "fake_bpy.ops.wm.read_factory_settings = read_factory_settings\n",
                "def open_mainfile(**kwargs):\n",
                "    [handler() for handler in list(fake_bpy.app.handlers.load_pre)]\n",
                "    [handler() for handler in list(fake_bpy.app.handlers.load_post)]\n",
                "    return {{'FINISHED'}}\n",
                "open_mainfile.poll = poll_true\n",
                "fake_bpy.ops.wm.open_mainfile = open_mainfile\n",
                "fake_bpy.ops.test = types.SimpleNamespace()\n",
                "fake_bpy.ops.test.finished = lambda **kwargs: {{'FINISHED'}}\n",
                "sys.modules['bpy'] = fake_bpy\n",
            ),
            version.0, version.1, version.2,
        );
        let code = CString::new(code).expect("fake bpy source has no interior NUL");
        py.run(code.as_c_str(), None, None)
            .expect("fake bpy module must install");
    }

    #[test]
    fn independently_constructed_sessions_share_process_runtime() {
        const CHILD: &str = "BLR_SESSION_SHARED_PROCESS_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "runtime::session::tests::independently_constructed_sessions_share_process_runtime",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| {
            install_fake_bpy(py, blr_sys::BLENDER_VERSION);
            let first = BlenderSession::from_attached(py)?;
            let _project = BlendProject::empty(&first)?;
            let second = BlenderSession::from_attached(py)?;
            assert!(
                Arc::ptr_eq(&first.runtime.process, &second.runtime.process),
                "independent attachments must reuse the same process runtime",
            );
            assert_eq!(second.runtime.current_document_epoch()?, 2);

            let handlers = py.import("bpy")?.getattr("app")?.getattr("handlers")?;
            assert_eq!(handlers.getattr("load_pre")?.len()?, 1);
            assert_eq!(handlers.getattr("load_post")?.len()?, 1);
            assert_eq!(handlers.getattr("load_post_fail")?.len()?, 1);

            first.runtime.invalidate();
            assert!(
                matches!(
                    second.runtime.ensure_entry(),
                    Err(BlError::DependencyError(message)) if message.contains("invalidated")
                ),
                "invalidating the first attachment must block entry through the second",
            );
            Ok::<(), BlError>(())
        })
        .expect("shared process-runtime child must complete");
    }

    #[test]
    fn preexisting_handler_registry_is_rejected_before_callback_installation() {
        const CHILD: &str = "BLR_SESSION_HOSTILE_REGISTRY_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "runtime::session::tests::preexisting_handler_registry_is_rejected_before_callback_installation",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| {
            install_fake_bpy(py, blr_sys::BLENDER_VERSION);
            py.run(
                c"import sys, types\n\
sys.modules['_blr_runtime_handlers'] = types.ModuleType('_blr_runtime_handlers')\n",
                None,
                None,
            )?;
            let result = BlenderSession::from_attached(py);
            assert!(
                matches!(
                    result,
                    Err(BlError::DependencyError(message))
                        if message.contains("already occupied")
                ),
                "attachment must report a registry name collision before installing callbacks",
            );
            let handlers = py.import("bpy")?.getattr("app")?.getattr("handlers")?;
            assert_eq!(handlers.getattr("load_pre")?.len()?, 0);
            assert_eq!(handlers.getattr("load_post")?.len()?, 0);
            assert_eq!(handlers.getattr("load_post_fail")?.len()?, 0);
            Ok::<(), BlError>(())
        })
        .expect("hostile registry child must complete");
    }

    #[test]
    fn handler_install_failure_rolls_back_in_reverse_order() {
        const CHILD: &str = "BLR_SESSION_HANDLER_INSTALL_ROLLBACK_CHILD";
        let Ok(mode) = env::var(CHILD) else {
            for mode in ["clean", "absent", "post", "both"] {
                test_child::run_exact_child(
                    "runtime::session::tests::handler_install_failure_rolls_back_in_reverse_order",
                    CHILD,
                    mode,
                );
            }
            return;
        };

        Python::initialize();
        Python::attach(|py| {
            install_fake_bpy(py, blr_sys::BLENDER_VERSION);
            let globals = PyDict::new(py);
            globals.set_item("mode", mode.as_str())?;
            py.run(
                c"import bpy
events = []
class HandlerList(list):
    def __init__(self, name):
        self.name = name
        self.original = object()
        super().__init__([self.original])
    def append(self, callback):
        events.append('append ' + self.name)
        if self.name == 'fail':
            if mode == 'absent':
                handlers.load_pre.pop()
            raise RuntimeError('append fail')
        super().append(callback)
    def remove(self, callback):
        events.append('remove ' + self.name)
        if mode == 'both' or (mode == 'post' and self.name == 'post'):
            raise RuntimeError('remove ' + self.name)
        super().remove(callback)
handlers = bpy.app.handlers
handlers.load_pre = HandlerList('pre')
handlers.load_post = HandlerList('post')
handlers.load_post_fail = HandlerList('fail')
",
                Some(&globals),
                None,
            )?;
            let error = BlenderSession::from_attached(py)
                .expect_err("the final handler append must fail session activation");
            assert_handler_install_failure(&error, &mode);

            let mut expected_events =
                vec!["append pre", "append post", "append fail", "remove post"];
            if mode != "absent" {
                expected_events.push("remove pre");
            }
            let events: Vec<String> = py.eval(c"events", Some(&globals), None)?.extract()?;
            assert_eq!(events, expected_events, "handler rollback order in {mode}");

            let container = handlers(py)?;
            let registry = handler_registry(py, HandlerRegistryMode::Existing)?;
            for (list_name, marker, retained) in [
                ("load_pre", "_blr_load_pre_callback", mode == "both"),
                (
                    "load_post",
                    "_blr_load_post_callback",
                    matches!(mode.as_str(), "post" | "both"),
                ),
                ("load_post_fail", "_blr_load_post_fail_callback", false),
            ] {
                let list = container.getattr(list_name)?;
                assert_eq!(
                    list.len()?,
                    1 + usize::from(retained),
                    "{mode}: {list_name}"
                );
                assert!(
                    list.get_item(0)?.is(&list.getattr("original")?),
                    "{mode}: {list_name} must retain its original callback"
                );
                if retained {
                    assert!(
                        list.get_item(1)?.is(&registry.getattr(marker)?),
                        "{mode}: {list_name} must retain the exact callback whose removal failed"
                    );
                }
            }
            Ok::<(), BlError>(())
        })
        .expect("handler installation rollback scenario must complete");
    }

    /// Checks the original append error and the ordered removal errors, when present.
    fn assert_handler_install_failure(error: &BlError, mode: &str) {
        let assert_python_error = |error: &BlError, message: &str| {
            assert!(
                matches!(error, BlError::PyError(error) if error.to_string() == message),
                "expected {message}, got {error:?} in {mode}"
            );
        };
        match (mode, error) {
            ("both", BlError::PrimaryAndCleanup { primary, cleanup }) => {
                assert_python_error(primary, "RuntimeError: append fail");
                let BlError::PrimaryAndCleanup { primary, cleanup } = &**cleanup else {
                    panic!("expected both removal errors, got {cleanup:?}");
                };
                assert_python_error(primary, "RuntimeError: remove post");
                assert_python_error(cleanup, "RuntimeError: remove pre");
            }
            ("post", BlError::PrimaryAndCleanup { primary, cleanup }) => {
                assert_python_error(primary, "RuntimeError: append fail");
                assert_python_error(cleanup, "RuntimeError: remove post");
            }
            _ => assert_python_error(error, "RuntimeError: append fail"),
        }
    }

    #[test]
    fn persistent_marker_removal_invalidates_safe_access() {
        const CHILD: &str = "BLR_SESSION_HANDLER_MARKER_REMOVAL_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "runtime::session::tests::persistent_marker_removal_invalidates_safe_access",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| {
            install_fake_bpy(py, blr_sys::BLENDER_VERSION);
            let session = BlenderSession::from_attached(py)?;
            py.run(
                c"import sys\n\
registry = sys.modules['_blr_runtime_handlers']\n\
del registry._blr_load_pre_callback._bpy_persistent\n",
                None,
                None,
            )?;

            let entered = Cell::new(false);
            let result = session.with_python(|_| {
                entered.set(true);
                Ok(())
            });
            assert!(
                matches!(
                    result,
                    Err(BlError::DependencyError(message))
                        if message.contains("persistent marker was removed")
                ),
                "safe entry must report that the load handler lost its persistent marker",
            );
            assert!(
                !entered.get(),
                "a missing handler marker must block the Python closure"
            );
            assert_eq!(session.runtime.process.state(), SessionState::Invalidated);
            Ok::<(), BlError>(())
        })
        .expect("persistent-marker child must complete");
    }

    #[test]
    fn persistent_marker_wrong_value_invalidates_safe_access() {
        const CHILD: &str = "BLR_SESSION_HANDLER_MARKER_VALUE_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "runtime::session::tests::persistent_marker_wrong_value_invalidates_safe_access",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| {
            install_fake_bpy(py, blr_sys::BLENDER_VERSION);
            let session = BlenderSession::from_attached(py)?;
            py.run(
                c"import sys\n\
registry = sys.modules['_blr_runtime_handlers']\n\
registry._blr_load_pre_callback._bpy_persistent = True\n",
                None,
                None,
            )?;

            let entered = Cell::new(false);
            let result = session.with_python(|_| {
                entered.set(true);
                Ok(())
            });
            assert!(
                matches!(
                    result,
                    Err(BlError::DependencyError(message))
                        if message.contains("persistent marker was changed")
                ),
                "safe entry must diagnose a replaced persistent marker",
            );
            assert!(
                !entered.get(),
                "a replaced handler marker must block the Python closure"
            );
            assert_eq!(session.runtime.process.state(), SessionState::Invalidated);
            Ok::<(), BlError>(())
        })
        .expect("persistent-marker-value child must complete");
    }

    #[test]
    fn external_load_post_can_be_attached_once() {
        const CHILD: &str = "BLR_SESSION_EXTERNAL_LOAD_ATTACH_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "runtime::session::tests::external_load_post_can_be_attached_once",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| {
            install_fake_bpy(py, blr_sys::BLENDER_VERSION);
            let session = BlenderSession::from_attached(py)?;
            let _project = BlendProject::empty(&session)?;
            let handlers = py.import("bpy")?.getattr("app")?.getattr("handlers")?;
            handlers
                .getattr("load_pre")?
                .call_method1("__getitem__", (0,))?
                .call0()?;
            assert_eq!(
                session.runtime.document(),
                DocumentState::Transitioning(TransitionOrigin::External)
            );
            handlers
                .getattr("load_post")?
                .call_method1("__getitem__", (0,))?
                .call0()?;
            assert_eq!(
                session.runtime.document(),
                DocumentState::Ready {
                    epoch: 3,
                    ownership: ReadyOwnership::External,
                }
            );

            let attached = BlendProject::attach_current(&session)
                .expect("external successful load must be attachable");
            assert_eq!(
                session.runtime.document(),
                DocumentState::Ready {
                    epoch: 3,
                    ownership: ReadyOwnership::Project,
                }
            );
            assert!(
                matches!(
                    BlendProject::attach_current(&session),
                    Err(BlError::StaleDocument {
                        actual_epoch: Some(3),
                        ..
                    })
                ),
                "reattachment must report epoch 3 as stale once a project owns it",
            );
            drop(attached);
            Ok::<(), BlError>(())
        })
        .expect("external-load attachment child must complete");
    }

    #[test]
    fn ambiguous_project_load_can_be_recovered_with_explicit_attachment() {
        const CHILD: &str = "BLR_SESSION_AMBIGUOUS_PROJECT_ATTACH_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "runtime::session::tests::ambiguous_project_load_can_be_recovered_with_explicit_attachment",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| {
            install_fake_bpy(py, blr_sys::BLENDER_VERSION);
            let session = BlenderSession::from_attached(py)?;
            py.run(
                c"import bpy

def ambiguous_read(**kwargs):
    handlers = bpy.app.handlers
    [handler() for handler in list(handlers.load_pre)]
    [handler() for handler in list(handlers.load_pre)]
    [handler() for handler in list(handlers.load_post)]
    [handler() for handler in list(handlers.load_post)]
    return {'FINISHED'}

ambiguous_read.poll = lambda: True
bpy.ops.wm.read_factory_settings = ambiguous_read
",
                None,
                None,
            )?;

            let result = BlendProject::empty(&session);
            assert!(
                matches!(result, Err(BlError::StaleDocument { .. })),
                "ambiguous callbacks must block project creation as stale, got {result:?}",
            );
            assert_eq!(session.runtime.document(), DocumentState::Invalidated);

            let attached = BlendProject::attach_current(&session)
                .expect("ambiguous project load must remain recoverable");
            assert_eq!(
                session.runtime.document(),
                DocumentState::Ready {
                    epoch: 2,
                    ownership: ReadyOwnership::Project,
                }
            );
            drop(attached);
            Ok::<(), BlError>(())
        })
        .expect("ambiguous-project attachment child must complete");
    }

    #[test]
    fn late_external_load_post_after_activation_is_not_certification() {
        const CHILD: &str = "BLR_SESSION_LATE_ACTIVATION_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "runtime::session::tests::late_external_load_post_after_activation_is_not_certification",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| {
            install_fake_bpy(py, blr_sys::BLENDER_VERSION);
            // Simulate an embedding-owned load that started before activation. No callback exists
            // yet, so this pre-event cannot be observed by the safe runtime.
            py.run(
                c"import bpy\n\
[handler() for handler in list(bpy.app.handlers.load_pre)]\n",
                None,
                None,
            )?;
            let session = BlenderSession::from_attached(py)?;
            assert_eq!(
                session.runtime.document(),
                DocumentState::Ready {
                    epoch: 1,
                    ownership: ReadyOwnership::Session,
                }
            );

            // The late post callback is deliberately ignored because its matching pre callback
            // was missed. Activation must not certify the external load boundary retroactively.
            py.run(
                c"import bpy\n\
[handler() for handler in list(bpy.app.handlers.load_post)]\n",
                None,
                None,
            )?;
            assert_eq!(
                session.runtime.document(),
                DocumentState::Ready {
                    epoch: 1,
                    ownership: ReadyOwnership::Session,
                }
            );
            assert!(
                matches!(
                    BlendProject::attach_current(&session),
                    Err(BlError::StaleDocument {
                        actual_epoch: Some(1),
                        ..
                    })
                ),
                "a late load_post must leave startup epoch 1 ineligible for project attachment",
            );

            let project = BlendProject::empty(&session)
                .expect("subsequent API-owned load must establish a project epoch");
            assert_eq!(
                session.runtime.document(),
                DocumentState::Ready {
                    epoch: 2,
                    ownership: ReadyOwnership::Project,
                }
            );
            drop(project);
            Ok::<(), BlError>(())
        })
        .expect("late-activation child must complete");
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "linear child-process scenario drives every fake load callback in lifecycle order"
    )]
    fn fake_load_callbacks_drive_lifecycle_and_explicit_attachment() {
        const CHILD: &str = "BLR_SESSION_DOCUMENT_CALLBACK_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "runtime::session::tests::fake_load_callbacks_drive_lifecycle_and_explicit_attachment",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| {
            install_fake_bpy(py, blr_sys::BLENDER_VERSION);
            let session = BlenderSession::from_attached(py).expect("fake bpy must activate");
            let first = BlendProject::empty(&session)
                .expect("fake factory-settings operation must complete");
            assert_eq!(
                session.runtime.document(),
                DocumentState::Ready {
                    epoch: 2,
                    ownership: ReadyOwnership::Project,
                }
            );

            py.run(
                c"import bpy\n\
op = lambda **kwargs: {'FINISHED'}\n\
op.poll = lambda: False\n\
bpy.ops.wm.read_factory_settings = op\n",
                None,
                None,
            )?;
            let poll_failure = BlendProject::empty(&session);
            assert!(
                matches!(
                    poll_failure,
                    Err(BlError::ValueError(message)) if message.contains("poll failed")
                ),
                "resetting to factory settings must surface the operator poll rejection",
            );
            assert_eq!(
                session.runtime.document(),
                DocumentState::Ready {
                    epoch: 2,
                    ownership: ReadyOwnership::Project,
                }
            );

            py.run(
                c"import bpy\n\
del bpy.ops.wm.read_factory_settings\n",
                None,
                None,
            )?;
            let lookup_failure = BlendProject::empty(&session);
            assert!(
                matches!(lookup_failure, Err(BlError::PyError(_))),
                "missing factory settings operator must raise in Python, got {lookup_failure:?}",
            );
            assert_eq!(
                session.runtime.document(),
                DocumentState::Ready {
                    epoch: 2,
                    ownership: ReadyOwnership::Project,
                }
            );

            py.run(
                c"import bpy\n\
op = lambda **kwargs: ([handler() for handler in list(bpy.app.handlers.load_pre)], [handler() for handler in list(bpy.app.handlers.load_post)], {'FINISHED'})[-1]\n\
op.poll = lambda: True\n\
bpy.ops.wm.read_factory_settings = op\n",
                None,
                None,
            )?;

            let second = BlendProject::empty(&session)
                .expect("second fake factory-settings operation must complete");
            assert_eq!(
                session.runtime.document(),
                DocumentState::Ready {
                    epoch: 3,
                    ownership: ReadyOwnership::Project,
                }
            );
            assert!(
                matches!(first.save("stale-after-empty.blend"), Err(BlError::StaleDocument { .. })),
                "resetting to factory settings must block save through the first project",
            );
            assert!(
                matches!(
                    first.import_default("unsupported.invalid"),
                    Err(BlError::StaleDocument { .. })
                ),
                "import through the pre-reset project must report staleness before format lookup",
            );
            assert!(
                matches!(
                    first.export_default("unsupported.invalid"),
                    Err(BlError::StaleDocument { .. })
                ),
                "export through the pre-reset project must report staleness before format lookup",
            );

            let open_path = env::temp_dir().join(format!(
                "blr-runtime-open-{}-{}.blend",
                process::id(),
                session.runtime.current_document_epoch()?
            ));
            fs::write(&open_path, b"fake blend")?;
            let _third = BlendProject::open(&session, &open_path)
                .expect("fake open operation must complete");
            fs::remove_file(&open_path)?;
            assert_eq!(
                session.runtime.document(),
                DocumentState::Ready {
                    epoch: 4,
                    ownership: ReadyOwnership::Project,
                }
            );
            assert!(
                matches!(
                    BlendProject::attach_current(&session),
                    Err(BlError::StaleDocument {
                        actual_epoch: Some(4),
                        ..
                    })
                ),
                "opening the blend file must reserve epoch 4 for its project handle",
            );
            assert!(
                matches!(second.save("stale-after-open.blend"), Err(BlError::StaleDocument { .. })),
                "opening a blend file must block save through the superseded project",
            );
            assert!(
                matches!(
                    second.import_default("unsupported.invalid"),
                    Err(BlError::StaleDocument { .. })
                ),
                "opening a blend file must retire the prior project's import access",
            );
            assert!(
                matches!(
                    second.export_default("unsupported.invalid"),
                    Err(BlError::StaleDocument { .. })
                ),
                "opening a blend file must retire the prior project's export access",
            );

            let preflight = BlendProject::open(&session, "missing.blend");
            assert!(
                matches!(preflight, Err(BlError::ValueError(_))),
                "open preflight must return a value error for a missing file, got {preflight:?}",
            );
            assert_eq!(
                session.runtime.document(),
                DocumentState::Ready {
                    epoch: 4,
                    ownership: ReadyOwnership::Project,
                }
            );

            #[cfg(unix)]
            {
                use std::ffi::OsString;
                use std::os::unix::ffi::OsStringExt;
                let mut invalid_name = format!("blr-open-{}-", process::id()).into_bytes();
                invalid_name.push(0xff);
                invalid_name.extend_from_slice(b".blend");
                let invalid_utf8 = env::temp_dir().join(OsString::from_vec(invalid_name));
                fs::write(&invalid_utf8, b"")?;
                let preflight = BlendProject::open(&session, &invalid_utf8);
                assert!(
                    matches!(preflight, Err(BlError::ValueError(_))),
                    "open must reject a non-utf-8 path with a value error, got {preflight:?}",
                );
                assert_eq!(
                    session.runtime.document(),
                    DocumentState::Ready {
                        epoch: 4,
                        ownership: ReadyOwnership::Project,
                    }
                );
                fs::remove_file(invalid_utf8)?;
            }

            let handlers = py.import("bpy")?.getattr("app")?.getattr("handlers")?;
            handlers
                .getattr("load_pre")?
                .call_method1("__getitem__", (0,))?
                .call0()?;
            assert_eq!(
                session.runtime.document(),
                DocumentState::Transitioning(TransitionOrigin::External)
            );
            handlers
                .getattr("load_post_fail")?
                .call_method1("__getitem__", (0,))?
                .call0()?;
            assert_eq!(session.runtime.document(), DocumentState::Invalidated);

            let attached = BlendProject::attach_current(&session)
                .expect("explicit attachment must recover an invalidated document");
            assert_eq!(
                session.runtime.document(),
                DocumentState::Ready {
                    epoch: 5,
                    ownership: ReadyOwnership::Project,
                }
            );
            assert!(
                matches!(first.save("stale.blend"), Err(BlError::StaleDocument { .. })),
                "reattaching after external load failure must leave the old project unable to save",
            );
            assert!(
                matches!(
                    first.import_default("unsupported.invalid"),
                    Err(BlError::StaleDocument { .. })
                ),
                "recovery by explicit attachment must leave the old project's imports stale",
            );
            assert!(
                matches!(
                    first.export_default("unsupported.invalid"),
                    Err(BlError::StaleDocument { .. })
                ),
                "recovery by explicit attachment must leave the old project's exports stale",
            );
            handlers.getattr("load_pre")?.call_method0("clear")?;
            let entered = Cell::new(false);
            let integrity = session.with_python(|_| {
                entered.set(true);
                Ok(())
            });
            assert!(
                matches!(integrity, Err(BlError::DependencyError(_))),
                "clearing load_pre handlers must break safe entry, got {integrity:?}",
            );
            assert!(!entered.get(), "the removed load_pre callback must block the Python body");
            assert_eq!(session.runtime.process.state(), SessionState::Invalidated);
            drop(attached);
            Ok::<(), BlError>(())
        })
        .expect("document callback child must complete");
    }

    fn run_handler_mutation_child(native_only: bool) -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| {
            use std::ffi::CString;

            install_fake_bpy(py, blr_sys::BLENDER_VERSION);
            let session = BlenderSession::from_attached(py)?;
            let mutation = if native_only {
                "    registry._blr_load_post_callback.__globals__['_blr_native'] = foreign_callback\n"
            } else {
                "    registry._blr_load_post_callback.__code__ = foreign_callback.__code__\n"
            };
            let mutation_code = CString::new(format!(
                concat!(
                    "import bpy, sys\n",
                    "def mutate_read(**kwargs):\n",
                    "    [handler() for handler in list(bpy.app.handlers.load_pre)]\n",
                    "    registry = sys.modules['_blr_runtime_handlers']\n",
                    "    registry._blr_load_post_callback.__globals__['_blr_original_native'] = registry._blr_load_post_callback.__globals__['_blr_native']\n",
                    "    globals()['_blr_original_native'] = registry._blr_load_post_callback.__globals__['_blr_native']\n",
                    "    def foreign_callback(*args, **kwargs):\n",
                    "        return _blr_original_native(*args, **kwargs)\n",
                    "{}",
                    "    [handler() for handler in list(bpy.app.handlers.load_post)]\n",
                    "    return {{'FINISHED'}}\n",
                    "mutate_read.poll = lambda: True\n",
                    "bpy.ops.wm.read_factory_settings = mutate_read\n",
                ),
                mutation,
            ))
            .expect("handler mutation source has no interior NUL");
            py.run(mutation_code.as_c_str(), None, None)?;

            let result = BlendProject::empty(&session);
            let expected = if native_only {
                "native binding changed"
            } else {
                "code object changed"
            };
            assert!(
                matches!(
                    result,
                    Err(BlError::DependencyError(message)) if message.contains(expected)
                ),
                "project creation must detect load handler tampering: {expected}",
            );
            assert_eq!(session.runtime.process.state(), SessionState::Invalidated);
            Ok::<(), BlError>(())
        })
    }

    #[test]
    fn handler_native_mutation_during_load_is_detected_before_project_return() {
        const CHILD: &str = "BLR_SESSION_HANDLER_NATIVE_MUTATION_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "runtime::session::tests::handler_native_mutation_during_load_is_detected_before_project_return",
                CHILD,
                "1",
            );
            return;
        }

        run_handler_mutation_child(true).expect("native-handler-mutation child must complete");
    }

    #[test]
    fn handler_code_mutation_during_load_is_detected_before_project_return() {
        const CHILD: &str = "BLR_SESSION_HANDLER_CODE_MUTATION_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "runtime::session::tests::handler_code_mutation_during_load_is_detected_before_project_return",
                CHILD,
                "1",
            );
            return;
        }

        run_handler_mutation_child(false).expect("code-handler-mutation child must complete");
    }

    #[test]
    fn session_lifecycle_events_cover_claim_activation_operator_and_release() {
        use crate::domain::{OperatorArguments, OperatorId, OperatorRequest};
        use crate::runtime::{BlenderOperatorExecutor, OperatorExecutor};
        use tracing::Level;

        const CHILD: &str = "BLR_SESSION_TRACE_LIFECYCLE_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "runtime::session::tests::session_lifecycle_events_cover_claim_activation_operator_and_release",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        let ((), log) = test_tracing::with_capture(|| {
            Python::attach(|py| {
                install_fake_bpy(py, blr_sys::BLENDER_VERSION);
                let session = BlenderSession::from_attached(py)
                    .expect("fake bpy matching the generated runtime must activate");
                session
                    .with_python(|access| {
                        let mut executor = BlenderOperatorExecutor::new(access);
                        let request = OperatorRequest::new(
                            OperatorId::new("test", "finished"),
                            OperatorArguments::new(),
                        );
                        executor
                            .execute(&request)
                            .map(|outcome| {
                                assert!(
                                    outcome.is_finished(),
                                    "the traced operator must report finished, got {outcome:?}",
                                );
                            })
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
        assert_eq!(activated.fields, [] as [(String, String); 0]);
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
        use tracing::Level;

        const CHILD: &str = "BLR_SESSION_TRACE_REJECTION_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "runtime::session::tests::session_compatibility_rejection_events_are_captured",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        let ((), log) = test_tracing::with_capture(|| {
            Python::attach(|py| {
                // The previous patch release is rejected: activation requires the exact version.
                install_fake_bpy(py, (5, 2, 0));
                let error = BlenderSession::from_attached(py)
                    .expect_err("fake bpy with a mismatched version must be rejected");
                assert!(
                    matches!(error, BlError::DependencyError(_)),
                    "version mismatch must surface a dependency error, got {error:?}",
                );
                let message = error.to_string();
                assert!(
                    message.contains(&format!(
                        r#"exactly "{}.{}.{}""#,
                        blr_sys::BLENDER_VERSION.0,
                        blr_sys::BLENDER_VERSION.1,
                        blr_sys::BLENDER_VERSION.2
                    )),
                    "{message}"
                );
                assert!(
                    message.contains(r#"current version is "5.2.0""#),
                    "{message}"
                );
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
        assert_eq!(rejected.field_keys(), ["status", "category"]);
        assert_eq!(rejected.field("status"), Some("error"));
        assert_eq!(rejected.field("category"), Some("dependency"));
        let invalidated = log.events_named("blender session invalidated")[0];
        assert_eq!(invalidated.level, Level::WARN);
        let released = log.events_named("blender session released")[0];
        assert_eq!(released.field("session_state"), Some("invalidated"));
    }
}
