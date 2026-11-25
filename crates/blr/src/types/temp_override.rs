//! RAII wrapper around `bpy.context.temp_override(**overrides)`.
use crate::error::BlError;
use crate::result::Result;
use crate::runtime::invalidation::OverrideHooks;
use crate::runtime::{SessionAccess, invalidation};
use crate::utils::python_helpers;
use crate::{bpy, runtime};
use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods};
use pyo3::{Bound, Py, PyAny, Python, intern};
use std::any::Any;
use std::cell::RefCell;
use std::fmt::{Debug, Formatter};
use std::marker::PhantomData;
use std::panic::AssertUnwindSafe;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::thread::{self, ThreadId};
use std::{fmt, mem, panic, result};

#[derive(Clone, Copy, Default, Eq, PartialEq)]
struct OverrideToken(u64);
type ContextPoisoner = Arc<dyn Fn() + Send + Sync + 'static>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
enum OverrideState {
    Active = 0,
    Deferred = 1,
    Entering = 2,
    Exiting = 3,
    Closed = 4,
    Failed = 5,
}

impl OverrideState {
    fn from_u8(value: u8) -> Self {
        match value {
            0 => Self::Active,
            1 => Self::Deferred,
            2 => Self::Entering,
            3 => Self::Exiting,
            4 => Self::Closed,
            _ => Self::Failed,
        }
    }
}

struct OverrideStatus(AtomicU8);

impl OverrideStatus {
    fn new(state: OverrideState) -> Arc<Self> {
        Arc::new(Self(AtomicU8::new(state as u8)))
    }

    fn load(&self) -> OverrideState {
        OverrideState::from_u8(self.0.load(Ordering::Acquire))
    }

    fn store(&self, state: OverrideState) {
        self.0.store(state as u8, Ordering::Release);
    }
}

struct RegistryEntry {
    token: OverrideToken,
    epoch: u64,
    state: OverrideState,
    status: Arc<OverrideStatus>,
    manager: Option<Py<PyAny>>,
}

#[derive(Default)]
struct OverrideRegistry {
    next_token: OverrideToken,
    entries: Vec<RegistryEntry>,
    entering: bool,
}

thread_local! {
    static OVERRIDE_REGISTRY: RefCell<OverrideRegistry> = RefCell::new(OverrideRegistry::default());
}

enum ExitClaim {
    Claimed {
        token: OverrideToken,
        manager: Py<PyAny>,
        epoch: u64,
    },
    OutOfOrder,
    Missing,
    Failed,
}

fn registry_error(message: &'static str) -> BlError {
    BlError::DependencyError(message.to_owned())
}

fn with_registry<R>(f: impl FnOnce(&mut OverrideRegistry) -> R) -> Result<R> {
    // Every mutation of the owner-thread registry passes here, so the runtime learns about it
    // before any override can exist. Repeated registration keeps the first hooks.
    invalidation::register_overrides(OverrideHooks {
        has_active: has_active_overrides,
        invalidate_all,
    });
    OVERRIDE_REGISTRY
        .try_with(|cell| {
            let mut registry = cell
                .try_borrow_mut()
                .map_err(|_| registry_error("temporary context registry was reentered"))?;
            Ok(f(&mut registry))
        })
        .map_err(|_| registry_error("temporary context registry is unavailable"))?
}

impl OverrideRegistry {
    fn purge_failed(&mut self) -> Vec<Py<PyAny>> {
        let mut released = Vec::new();
        let mut kept = Vec::with_capacity(self.entries.len());
        for mut entry in self.entries.drain(..) {
            let state = entry.status.load();
            let keep = !matches!(state, OverrideState::Closed | OverrideState::Failed)
                && !matches!(entry.state, OverrideState::Closed | OverrideState::Failed);
            if keep {
                kept.push(entry);
            } else {
                entry.status.store(OverrideState::Failed);
                if let Some(manager) = entry.manager.take() {
                    released.push(manager);
                }
            }
        }
        self.entries = kept;
        released
    }

    fn begin_enter(&mut self) -> Result<()> {
        if self.entering
            || self.entries.iter().any(|entry| {
                matches!(
                    entry.status.load(),
                    OverrideState::Entering | OverrideState::Exiting
                ) || matches!(
                    entry.state,
                    OverrideState::Entering | OverrideState::Exiting
                )
            })
        {
            return Err(BlError::ValueError(
                "temporary context override entry is already in progress".to_owned(),
            ));
        }
        self.entering = true;
        Ok(())
    }

    fn end_enter(&mut self) {
        self.entering = false;
    }

    fn register(
        &mut self,
        epoch: u64,
        manager: &mut Option<Py<PyAny>>,
    ) -> Result<(OverrideToken, Arc<OverrideStatus>)> {
        if self.entries.iter().any(|entry| {
            matches!(
                entry.status.load(),
                OverrideState::Entering | OverrideState::Exiting
            ) || matches!(
                entry.state,
                OverrideState::Entering | OverrideState::Exiting
            )
        }) {
            return Err(BlError::ValueError(
                "temporary context override entry is already in progress".to_owned(),
            ));
        }
        let token = OverrideToken(
            self.next_token
                .0
                .checked_add(1)
                .ok_or_else(|| registry_error("temporary context override token overflowed"))?,
        );
        self.next_token = token;
        let status = OverrideStatus::new(OverrideState::Entering);
        let manager = manager
            .take()
            .ok_or_else(|| registry_error("temporary context manager was already consumed"))?;
        self.entries.push(RegistryEntry {
            token,
            epoch,
            state: OverrideState::Entering,
            status: Arc::clone(&status),
            manager: Some(manager),
        });
        Ok((token, status))
    }

    fn take_manager(&mut self, token: OverrideToken) -> result::Result<Py<PyAny>, ExitClaim> {
        if self.entries.last().is_none_or(|top| top.token != token) {
            return Err(ExitClaim::OutOfOrder);
        }
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.token == token) else {
            return Err(ExitClaim::Missing);
        };
        match entry.status.load() {
            OverrideState::Failed
            | OverrideState::Closed
            | OverrideState::Entering
            | OverrideState::Exiting => return Err(ExitClaim::Failed),
            OverrideState::Active | OverrideState::Deferred => {}
        }
        let Some(manager) = entry.manager.take() else {
            entry.state = OverrideState::Failed;
            entry.status.store(OverrideState::Failed);
            return Err(ExitClaim::Failed);
        };
        entry.state = OverrideState::Exiting;
        entry.status.store(OverrideState::Exiting);
        Ok(manager)
    }

    fn take_manager_for_enter(
        &mut self,
        token: OverrideToken,
    ) -> result::Result<Py<PyAny>, ExitClaim> {
        if self.entries.last().is_none_or(|top| top.token != token) {
            return Err(ExitClaim::OutOfOrder);
        }
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.token == token) else {
            return Err(ExitClaim::Missing);
        };
        if entry.status.load() != OverrideState::Entering || entry.state != OverrideState::Entering
        {
            return Err(ExitClaim::Failed);
        }
        entry.manager.take().ok_or_else(|| {
            entry.state = OverrideState::Failed;
            entry.status.store(OverrideState::Failed);
            ExitClaim::Failed
        })
    }

    fn take_deferred(&mut self) -> Option<ExitClaim> {
        let entry = self.entries.last_mut()?;
        if entry.status.load() == OverrideState::Failed || entry.state == OverrideState::Failed {
            return Some(ExitClaim::Failed);
        }
        if entry.state != OverrideState::Deferred {
            return None;
        }
        let token = entry.token;
        let epoch = entry.epoch;
        let Some(manager) = entry.manager.take() else {
            entry.state = OverrideState::Failed;
            entry.status.store(OverrideState::Failed);
            return Some(ExitClaim::Failed);
        };
        entry.state = OverrideState::Exiting;
        entry.status.store(OverrideState::Exiting);
        Some(ExitClaim::Claimed {
            token,
            manager,
            epoch,
        })
    }

    fn put_manager(&mut self, token: OverrideToken, manager: &mut Option<Py<PyAny>>) -> bool {
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.token == token) else {
            return false;
        };
        if entry.status.load() != OverrideState::Entering
            || entry.state != OverrideState::Entering
            || entry.manager.is_some()
        {
            return false;
        }
        let Some(manager) = manager.take() else {
            return false;
        };
        entry.manager = Some(manager);
        entry.state = OverrideState::Active;
        entry.status.store(OverrideState::Active);
        true
    }

    fn defer(&mut self, token: OverrideToken) -> bool {
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.token == token) else {
            return false;
        };
        if entry.status.load() != OverrideState::Active || entry.manager.is_none() {
            return false;
        }
        entry.state = OverrideState::Deferred;
        entry.status.store(OverrideState::Deferred);
        true
    }

    fn complete(&mut self, token: OverrideToken) -> Vec<Py<PyAny>> {
        let Some(index) = self.entries.iter().position(|entry| entry.token == token) else {
            return Vec::new();
        };
        let mut entry = self.entries.remove(index);
        entry.state = OverrideState::Closed;
        entry.status.store(OverrideState::Closed);
        entry.manager.take().into_iter().collect()
    }

    fn fail_all(&mut self) -> Vec<Py<PyAny>> {
        let mut released = Vec::new();
        for mut entry in mem::take(&mut self.entries) {
            entry.status.store(OverrideState::Failed);
            if let Some(manager) = entry.manager.take() {
                released.push(manager);
            }
        }
        released
    }
}

struct EnterReservation {
    active: bool,
}

impl EnterReservation {
    fn acquire() -> Result<Self> {
        let result = with_registry(OverrideRegistry::begin_enter)?;
        result?;
        Ok(Self { active: true })
    }
}

impl Drop for EnterReservation {
    fn drop(&mut self) {
        if self.active {
            let _ = with_registry(OverrideRegistry::end_enter);
        }
    }
}

fn register_override(
    epoch: u64,
    manager: Py<PyAny>,
) -> Result<(OverrideToken, Arc<OverrideStatus>)> {
    let mut manager = Some(manager);
    let (result, released) = with_registry(|registry| {
        let released = registry.purge_failed();
        let result = registry.register(epoch, &mut manager);
        (result, released)
    })?;
    drop(released);
    result
}

fn take_manager(token: OverrideToken) -> result::Result<Py<PyAny>, ExitClaim> {
    match with_registry(|registry| registry.take_manager(token)) {
        Ok(Ok(manager)) => Ok(manager),
        Ok(Err(claim)) => Err(claim),
        Err(_) => Err(ExitClaim::Failed),
    }
}

fn take_manager_for_enter(token: OverrideToken) -> result::Result<Py<PyAny>, ExitClaim> {
    match with_registry(|registry| registry.take_manager_for_enter(token)) {
        Ok(Ok(manager)) => Ok(manager),
        Ok(Err(claim)) => Err(claim),
        Err(_) => Err(ExitClaim::Failed),
    }
}

fn take_deferred() -> Result<Option<ExitClaim>> {
    with_registry(OverrideRegistry::take_deferred)
}

fn put_manager(token: OverrideToken, manager: &mut Option<Py<PyAny>>) -> Result<bool> {
    with_registry(|registry| registry.put_manager(token, manager))
}

fn defer_override(token: OverrideToken) -> bool {
    with_registry(|registry| registry.defer(token)).unwrap_or(false)
}

fn complete_override(token: OverrideToken) -> Result<()> {
    let released = with_registry(|registry| registry.complete(token))?;
    drop(released);
    Ok(())
}

fn fail_all_overrides() {
    let released = with_registry(OverrideRegistry::fail_all).unwrap_or_default();
    drop(released);
}

/// Reports whether this owner thread has a live or in-progress context override.
pub(crate) fn has_active_overrides() -> bool {
    OVERRIDE_REGISTRY
        .try_with(|cell| {
            cell.try_borrow().map_or(true, |registry| {
                registry.entering || !registry.entries.is_empty()
            })
        })
        .unwrap_or(true)
}

/// Invalidates all owner-thread context overrides before a Blender document or runtime change.
///
/// This function does not call a manager's `__exit__`. Removed Python handles are dropped only
/// after the registry borrow is released because their Python destructors may reenter Rust.
/// Callers must keep the runtime terminal when the native context stack can no longer be proven
/// restored.
pub(crate) fn invalidate_all() -> bool {
    let result = with_registry(|registry| {
        let had_overrides = registry.entering || !registry.entries.is_empty();
        let released = registry.fail_all();
        (had_overrides, released)
    });
    match result {
        Ok((had_overrides, released)) => {
            drop(released);
            had_overrides
        }
        Err(_) => true,
    }
}

fn poison_and_fail(poisoner: &ContextPoisoner) {
    (poisoner)();
    fail_all_overrides();
}

fn mark_failed(status: &OverrideStatus, poisoner: &ContextPoisoner) {
    status.store(OverrideState::Failed);
    poison_and_fail(poisoner);
}

fn stale_epoch(expected: u64, actual: Result<u64>) -> BlError {
    match actual {
        Ok(actual) => BlError::StaleDocument {
            expected_epoch: expected,
            actual_epoch: Some(actual),
        },
        Err(error) => error,
    }
}

fn ensure_epoch(expected: u64, actual: Result<u64>) -> Result<()> {
    match actual {
        Ok(actual) if actual == expected => Ok(()),
        other => Err(stale_epoch(expected, other)),
    }
}

/// A context override is tied to the current document generation, but does not require an
/// attached `BlendProject`. Keep its historical epoch-only check while still rejecting terminal
/// runtime invalidation before consulting document state.
fn ensure_access_epoch(access: SessionAccess<'_, '_>, expected: u64) -> Result<()> {
    access.ensure_live()?;
    ensure_epoch(expected, runtime::current_document_epoch())
}

fn panic_error(payload: &(dyn Any + Send)) -> BlError {
    let message = payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| {
            payload
                .downcast_ref::<&str>()
                .map(|value| (*value).to_owned())
        })
        .unwrap_or_else(|| "unknown panic payload".to_owned());
    BlError::DependencyError(format!("temporary context cleanup panicked: {message}"))
}

fn call_exit(py: Python<'_>, manager: &Py<PyAny>) -> Result<()> {
    match panic::catch_unwind(AssertUnwindSafe(|| {
        manager
            .bind(py)
            .call_method1(intern!(py, "__exit__"), (py.None(), py.None(), py.None()))
            .map(|_| ())
            .map_err(BlError::from)
    })) {
        Ok(result) => result,
        Err(payload) => Err(panic_error(payload.as_ref())),
    }
}

fn call_exit_attached(manager: &Py<PyAny>) -> Option<Result<()>> {
    if let Err(error) = runtime::ensure_live_if_initialized() {
        return Some(Err(error));
    }
    match panic::catch_unwind(AssertUnwindSafe(|| {
        Python::try_attach(|py| call_exit(py, manager))
    })) {
        Ok(Some(result)) => Some(result),
        Ok(None) => None,
        Err(payload) => Some(Err(panic_error(payload.as_ref()))),
    }
}

fn claim_error(claim: &ExitClaim) -> BlError {
    match claim {
        ExitClaim::OutOfOrder => {
            BlError::ValueError("TempOverride guards must be closed in LIFO order".to_owned())
        }
        ExitClaim::Missing | ExitClaim::Failed => BlError::StaleDocument {
            expected_epoch: 0,
            actual_epoch: None,
        },
        ExitClaim::Claimed { .. } => registry_error("temporary context exit claim was invalid"),
    }
}

fn finish_exit(
    token: OverrideToken,
    status: &OverrideStatus,
    success: bool,
    poisoner: &ContextPoisoner,
) -> Result<()> {
    if success {
        match complete_override(token) {
            Ok(()) => Ok(()),
            Err(error) => {
                mark_failed(status, poisoner);
                Err(error)
            }
        }
    } else {
        mark_failed(status, poisoner);
        Ok(())
    }
}

fn drain_deferred(access: SessionAccess<'_, '_>, poisoner: &ContextPoisoner) -> Result<()> {
    loop {
        let claim = match take_deferred() {
            Ok(claim) => claim,
            Err(error) => {
                poison_and_fail(poisoner);
                return Err(error);
            }
        };
        let Some(claim) = claim else {
            return Ok(());
        };
        let ExitClaim::Claimed {
            token,
            manager,
            epoch,
        } = claim
        else {
            poison_and_fail(poisoner);
            return Err(BlError::StaleDocument {
                expected_epoch: 0,
                actual_epoch: None,
            });
        };

        if let Err(error) = ensure_access_epoch(access, epoch) {
            poison_and_fail(poisoner);
            return Err(error);
        }
        let result = access
            .checked_python()
            .and_then(|py| call_exit(py, &manager))
            .and_then(|()| ensure_access_epoch(access, epoch));
        if let Err(error) = result {
            poison_and_fail(poisoner);
            return Err(error);
        }
        if let Err(error) = complete_override(token) {
            poison_and_fail(poisoner);
            return Err(error);
        }
    }
}

fn drain_deferred_drop(poisoner: &ContextPoisoner) -> Result<()> {
    loop {
        let claim = match take_deferred() {
            Ok(claim) => claim,
            Err(error) => {
                poison_and_fail(poisoner);
                return Err(error);
            }
        };
        let Some(claim) = claim else {
            return Ok(());
        };
        let ExitClaim::Claimed {
            token,
            manager,
            epoch,
        } = claim
        else {
            poison_and_fail(poisoner);
            return Err(BlError::StaleDocument {
                expected_epoch: 0,
                actual_epoch: None,
            });
        };

        if let Err(error) = ensure_epoch(epoch, runtime::current_document_epoch()) {
            poison_and_fail(poisoner);
            return Err(error);
        }
        let Some(result) = call_exit_attached(&manager) else {
            poison_and_fail(poisoner);
            return Err(BlError::DependencyError(
                "Python was unavailable; temporary context override cleanup was skipped".to_owned(),
            ));
        };
        let result = result;
        let result = result.and_then(|()| ensure_epoch(epoch, runtime::current_document_epoch()));
        if let Err(error) = result {
            poison_and_fail(poisoner);
            return Err(error);
        }
        if let Err(error) = complete_override(token) {
            poison_and_fail(poisoner);
            return Err(error);
        }
    }
}

/// A thread-affine context override which must be closed explicitly.
///
/// `TempOverride` registers its Python context manager with an owner-thread stack until
/// [`Self::close`] is called. The close is idempotent and claims the top stack entry before
/// invoking Python, so a failing `__exit__` is not retried by a later close or by `Drop`. An
/// explicit close which is out of order returns an error without consuming the guard. An
/// out-of-order `Drop` defers its manager until inner guards close. Cleanup uncertainty terminally
/// invalidates the process runtime because Blender cannot certify that its native context stack
/// was restored. `Drop` is only a best-effort fallback because Rust cannot return a cleanup error
/// from a destructor.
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
    token: Option<OverrideToken>,
    status: Arc<OverrideStatus>,
    epoch: u64,
    owner_thread: ThreadId,
    poisoner: ContextPoisoner,
    _not_send_sync: PhantomData<Rc<()>>,
}

/// Formats lifecycle state only; it never calls into Python.
impl Debug for TempOverride {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("TempOverride")
            .field("epoch", &self.epoch)
            .field("closed", &self.token.is_none())
            .finish_non_exhaustive()
    }
}

impl TempOverride {
    /// Runs `f` while a temporary context override is active, then closes it.
    ///
    /// Normal returns always attempt checked cleanup. If both `f` and cleanup fail, both errors
    /// are retained. If `f` panics, unwinding uses the guard's existing best-effort `Drop`
    /// cleanup. Any nested guards created by `f` must be closed before it returns; returning with
    /// one open preserves the existing LIFO behavior. Raw Python handles may escape through `R`,
    /// and this helper does not extend their validity or provide a stronger lifetime guarantee.
    ///
    /// # Errors
    ///
    /// Returns any error from [`TempOverride::try_new`] without calling `f`. Otherwise returns the
    /// error from `f` or from [`TempOverride::close`], or [`BlError::PrimaryAndCleanup`] when both
    /// fail.
    pub fn with<'session, 'py, R>(
        access: SessionAccess<'session, 'py>,
        overrides: &Bound<'py, PyDict>,
        f: impl FnOnce(SessionAccess<'session, 'py>) -> Result<R>,
    ) -> Result<R> {
        access.ensure_live()?;
        let mut guard = Self::try_new(access, overrides)?;
        let primary = f(access);
        let cleanup = guard.close(access);
        python_helpers::finish_with_cleanup(primary, cleanup)
    }

    /// Enters a temporary context override built from `overrides`.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] when no document is ready or the document changes while
    /// entering, [`BlError::ValueError`] when another override entry is already in progress,
    /// [`BlError::DependencyError`] when the override registry is unavailable or `__enter__`
    /// panics, and [`BlError::PyError`] when `bpy.context.temp_override` rejects `overrides` or
    /// `__enter__` raises. After a failed `__enter__`, `__exit__` is still attempted; a cleanup
    /// failure is returned with the primary error as [`BlError::PrimaryAndCleanup`] and invalidates
    /// the runtime.
    pub fn try_new<'py>(
        access: SessionAccess<'_, 'py>,
        overrides: &Bound<'py, PyDict>,
    ) -> Result<Self> {
        let py = access.checked_python()?;
        let epoch = access.temp_override_epoch()?;
        let poisoner = access.temp_override_poisoner();
        let _enter_reservation = EnterReservation::acquire()?;
        let span = tracing::debug_span!(
            "blr.context.override",
            resource = "temp_override",
            operation = "enter",
            override_count = overrides.len(),
        );
        let _entered = span.enter();
        tracing::debug!("entering temporary context override");
        let inner = bpy::context::fn_temp_override(py)
            .and_then(|function| function.call((), Some(overrides)).map_err(BlError::from));
        let inner = python_helpers::finish_with_cleanup(inner, access.ensure_live())?;
        let (token, status) = register_override(epoch, inner.unbind())?;

        let manager = match take_manager_for_enter(token) {
            Ok(manager) => manager,
            Err(claim) => {
                mark_failed(&status, &poisoner);
                return Err(claim_error(&claim));
            }
        };
        let enter_result = panic::catch_unwind(AssertUnwindSafe(|| {
            manager
                .bind(py)
                .call_method0(intern!(py, "__enter__"))
                .map(|_| ())
                .map_err(BlError::from)
        }))
        .map_err(|payload| panic_error(payload.as_ref()))
        .and_then(|result| result)
        .and_then(|()| access.ensure_live());

        let mut manager = Some(manager);
        match put_manager(token, &mut manager) {
            Ok(true) => {}
            Ok(false) => {
                mark_failed(&status, &poisoner);
                drop(manager);
                return Err(BlError::StaleDocument {
                    expected_epoch: epoch,
                    actual_epoch: None,
                });
            }
            Err(error) => {
                mark_failed(&status, &poisoner);
                drop(manager);
                return Err(error);
            }
        }

        if let Err(primary) = enter_result {
            let mut cleanup_finished = false;
            let cleanup = match ensure_access_epoch(access, epoch) {
                Ok(()) => match take_manager(token) {
                    Ok(manager) => {
                        cleanup_finished = true;
                        let cleanup = call_exit(py, &manager);
                        let cleanup = cleanup.and_then(|()| ensure_access_epoch(access, epoch));
                        let success = cleanup.is_ok();
                        let finish = finish_exit(token, &status, success, &poisoner);
                        match (cleanup, finish) {
                            (Ok(()), Err(error)) => Err(error),
                            (cleanup, _) => cleanup,
                        }
                    }
                    Err(claim) => Err(claim_error(&claim)),
                },
                Err(error) => Err(error),
            };
            if cleanup.is_err() && !cleanup_finished {
                mark_failed(&status, &poisoner);
            }
            return python_helpers::finish_with_cleanup(Err(primary), cleanup);
        }

        if let Err(error) = ensure_access_epoch(access, epoch) {
            mark_failed(&status, &poisoner);
            return Err(error);
        }
        let guard = Self {
            token: Some(token),
            status,
            epoch,
            owner_thread: access.owner_thread(),
            poisoner,
            _not_send_sync: PhantomData,
        };
        tracing::debug!("temporary context override entered");
        Ok(guard)
    }

    /// Exits the override on its owning thread.
    ///
    /// The guard token is consumed and its registry entry is marked exiting before `__exit__`
    /// runs. A second call therefore succeeds without touching Python, while an open resource
    /// passed an access from the wrong owner fails before any Python operation.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::WrongOwner`] when the current thread or `access` is not the guard's
    /// owner, even after the guard has closed, and [`BlError::ValueError`] without consuming the
    /// guard when an inner guard is still open. While open, it returns [`BlError::StaleDocument`]
    /// when the document changed since entry, [`BlError::PyError`] when `__exit__` raises, and
    /// [`BlError::DependencyError`] when `__exit__` panics or the registry is unavailable; these
    /// failures consume the guard and invalidate the runtime. Errors from exiting deferred outer
    /// guards are returned the same way.
    pub fn close(&mut self, access: SessionAccess<'_, '_>) -> Result<()> {
        self.ensure_owner(access)?;
        let Some(token) = self.token else {
            return Ok(());
        };
        if let Err(error) = access.ensure_live() {
            self.token = None;
            mark_failed(&self.status, &self.poisoner);
            return Err(error);
        }

        if let Err(error) = ensure_access_epoch(access, self.epoch) {
            self.token = None;
            mark_failed(&self.status, &self.poisoner);
            return Err(error);
        }

        let manager = match take_manager(token) {
            Ok(manager) => manager,
            Err(ExitClaim::OutOfOrder) => {
                return Err(BlError::ValueError(
                    "TempOverride guards must be closed in LIFO order".to_owned(),
                ));
            }
            Err(claim) => {
                self.token = None;
                mark_failed(&self.status, &self.poisoner);
                return Err(claim_error(&claim));
            }
        };
        self.token = None;
        let result = access
            .checked_python()
            .and_then(|py| call_exit(py, &manager))
            .and_then(|()| ensure_access_epoch(access, self.epoch));
        let success = result.is_ok();
        let finish = finish_exit(token, &self.status, success, &self.poisoner);
        let result = match (result, finish) {
            (Ok(()), Err(error)) => Err(error),
            (result, _) => result,
        };
        result?;
        drain_deferred(access, &self.poisoner)?;
        access.ensure_live()?;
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
        let _ = panic::catch_unwind(AssertUnwindSafe(|| {
            let Some(token) = self.token.take() else {
                return;
            };

            let current = thread::current().id();
            if current != self.owner_thread {
                self.status.store(OverrideState::Failed);
                (self.poisoner)();
                tracing::warn!(
                    resource = "temp_override",
                    operation = "drop",
                    owner_thread = ?self.owner_thread,
                    current_thread = ?current,
                    "temporary context override dropped from the wrong thread; Python cleanup skipped",
                );
                return;
            }

            if let Err(error) = ensure_epoch(self.epoch, runtime::current_document_epoch()) {
                mark_failed(&self.status, &self.poisoner);
                record_drop_cleanup(Some(Err(error)));
                return;
            }

            let claim = match take_manager(token) {
                Ok(manager) => Some(manager),
                Err(ExitClaim::OutOfOrder) => {
                    if !defer_override(token) {
                        mark_failed(&self.status, &self.poisoner);
                    }
                    return;
                }
                Err(_) => {
                    mark_failed(&self.status, &self.poisoner);
                    return;
                }
            };

            let Some(manager) = claim else {
                return;
            };
            let cleanup = call_exit_attached(&manager);
            let cleanup = match cleanup {
                Some(cleanup) => cleanup
                    .and_then(|()| ensure_epoch(self.epoch, runtime::current_document_epoch())),
                None => Err(BlError::DependencyError(
                    "Python was unavailable; temporary context override cleanup was skipped"
                        .to_owned(),
                )),
            };
            let cleanup = match cleanup {
                Err(error) => {
                    mark_failed(&self.status, &self.poisoner);
                    Err(error)
                }
                Ok(()) => match complete_override(token) {
                    Err(error) => {
                        mark_failed(&self.status, &self.poisoner);
                        Err(error)
                    }
                    Ok(()) => {
                        // `drain_deferred_drop` poisons before releasing any remaining managers.
                        drain_deferred_drop(&self.poisoner)
                    }
                },
            };
            record_drop_cleanup(Some(cleanup));
        }));
    }
}

fn record_drop_cleanup(cleanup: Option<Result<()>>) {
    match cleanup {
        Some(Ok(())) => tracing::debug!(
            resource = "temp_override",
            operation = "drop",
            "temporary context override exited during Drop"
        ),
        Some(Err(error)) => log_override_cleanup_failure(&error),
        None => tracing::warn!(
            resource = "temp_override",
            operation = "drop",
            "Python was unavailable; temporary context override cleanup was skipped"
        ),
    }
}

fn log_override_cleanup_failure(error: &BlError) {
    tracing::warn!(
        resource = "temp_override",
        operation = "drop",
        category = error.tracing_category(),
        "temporary context override cleanup failed during Drop"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn override_cleanup_trace_omits_path_and_keeps_returned_error() {
        let secret_path = "/private/users/alice/context.blend";
        let error = BlError::ValueError(format!("context cleanup failed at {secret_path}"));
        let ((), capture) = test_tracing::with_capture(|| log_override_cleanup_failure(&error));
        let event =
            capture.events_named("temporary context override cleanup failed during Drop")[0];
        assert_eq!(event.field("category"), Some("value"));
        assert!(
            !format!("{event:?}").contains(secret_path),
            "cleanup trace omits the path"
        );
        assert!(
            error.to_string().contains(secret_path),
            "returned cleanup error retains the path"
        );
    }
    use crate::runtime::BlenderSession;
    use crate::utils::{test_child, test_tracing};
    use pyo3::PyResult;
    use pyo3::exceptions::PyRuntimeError;
    use pyo3::types::{PyCFunction, PyTuple};
    use std::cell::Cell;
    use std::ffi::CString;
    use std::sync::atomic::AtomicUsize;
    use std::{env, panic};
    use tracing::span::{Attributes, Id, Record};
    use tracing::subscriber::Interest;
    use tracing::{Event, Metadata, Subscriber, subscriber};

    struct PanicSubscriber {
        events: Arc<AtomicUsize>,
        panic_on: usize,
    }

    impl Subscriber for PanicSubscriber {
        fn register_callsite(&self, _metadata: &'static Metadata<'static>) -> Interest {
            Interest::always()
        }

        fn enabled(&self, _metadata: &Metadata<'_>) -> bool {
            true
        }

        fn new_span(&self, _attributes: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }

        fn record(&self, _span: &Id, _values: &Record<'_>) {}

        fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

        fn event(&self, _event: &Event<'_>) {
            let count = self.events.fetch_add(1, Ordering::Relaxed) + 1;
            assert_ne!(count, self.panic_on, "injected tracing subscriber panic");
        }

        fn enter(&self, _span: &Id) {}

        fn exit(&self, _span: &Id) {}
    }

    fn install_fake_bpy(py: Python<'_>) -> Result<()> {
        let code = CString::new(
            r"import sys, types
fake_bpy = types.SimpleNamespace()
fake_bpy.app = types.SimpleNamespace()
fake_bpy.app.version = (5, 3, 0)
fake_bpy.app.handlers = types.SimpleNamespace()
fake_bpy.app.handlers.load_pre = []
fake_bpy.app.handlers.load_post = []
fake_bpy.app.handlers.load_post_fail = []
def persistent(callback):
    callback._bpy_persistent = None
    return callback
fake_bpy.app.handlers.persistent = persistent
class FakeOverride:
    def __init__(self, context, name):
        self.context = context
        self.name = name
    def __enter__(self):
        self.context.enter_calls += 1
        self.context.enter_names.append(self.name)
        self.context.stack.append(self.name)
        if self.context.reenter_on_enter is not None:
            self.context.reenter_on_enter()
        if self.context.fail_enter:
            raise RuntimeError('injected enter failure')
        return self
    def __del__(self):
        self.context.del_calls += 1
        if self.context.on_del is not None:
            try:
                self.context.del_result = self.context.on_del()
            except Exception as error:
                self.context.del_result = type(error).__name__
    def __exit__(self, exc_type, exc_value, traceback):
        self.context.exit_calls += 1
        self.context.exit_names.append(self.name)
        if not self.context.stack or self.context.stack[-1] != self.name:
            self.context.order_errors += 1
        else:
            self.context.stack.pop()
        if self.context.reenter_on_exit is not None:
            self.context.reenter_on_exit()
        if self.context.fail_exit or self.name in self.context.fail_exit_names:
            raise RuntimeError('injected exit failure')
class FakeContext:
    def __init__(self):
        self.enter_calls = 0
        self.exit_calls = 0
        self.enter_names = []
        self.exit_names = []
        self.stack = []
        self.order_errors = 0
        self.fail_enter = False
        self.fail_exit = False
        self.fail_exit_names = []
        self.reenter_on_enter = None
        self.reenter_on_exit = None
        self.del_calls = 0
        self.del_result = None
        self.on_del = None
        self.last_override = None
    def temp_override(self, **kwargs):
        override = FakeOverride(self, kwargs.get('name', 'unnamed'))
        self.last_override = override
        return override
fake_bpy.context = FakeContext()
sys.modules['bpy'] = fake_bpy
",
        )
        .expect("fake bpy source has no interior NUL");
        py.run(code.as_c_str(), None, None).map_err(BlError::from)
    }

    #[test]
    fn enter_failure_attempts_exit_and_preserves_both_errors() {
        const CHILD: &str = "BLR_TEMP_OVERRIDE_ENTER_FAILURE_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::temp_override::tests::enter_failure_attempts_exit_and_preserves_both_errors",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let overrides = PyDict::new(py);
            let context = py.import("bpy")?.getattr("context")?;
            context.setattr("fail_enter", true)?;
            context.setattr("fail_exit", true)?;
            let Err(error) = TempOverride::try_new(access, &overrides) else {
                panic!("injected __enter__ must fail");
            };
            match error {
                BlError::PrimaryAndCleanup { primary, cleanup } => {
                    assert!(
                        primary.to_string().contains("injected enter failure"),
                        "entry failure remains primary"
                    );
                    assert!(
                        cleanup.to_string().contains("injected exit failure"),
                        "cleanup failure remains paired"
                    );
                }
                error => panic!("expected primary and cleanup errors, got {error:?}"),
            }
            assert_eq!(context.getattr("enter_calls")?.extract::<usize>()?, 1);
            assert_eq!(context.getattr("exit_calls")?.extract::<usize>()?, 1);
            assert!(
                matches!(session.access(py), Err(BlError::DependencyError(_))),
                "failed entry invalidates the session"
            );
            Ok(())
        })
        .expect("TempOverride enter-failure child must complete");
    }

    #[test]
    fn with_combines_body_and_cleanup_results() {
        const CHILD: &str = "BLR_TEMP_OVERRIDE_WITH_RESULTS_CHILD";
        let Ok(case) = env::var(CHILD) else {
            let test_name = "types::temp_override::tests::with_combines_body_and_cleanup_results";
            for case in ["ok-ok", "err-ok", "ok-err", "err-err"] {
                test_child::run_exact_child(test_name, CHILD, case);
            }
            return;
        };

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let overrides = PyDict::new(py);
            let context = py.import("bpy")?.getattr("context")?;
            let body_fails = case.starts_with("err-");
            let cleanup_fails = case.ends_with("-err");
            context.setattr("fail_exit", cleanup_fails)?;
            let calls = Cell::new(0);
            let result = TempOverride::with(access, &overrides, |callback_access| {
                assert_eq!(callback_access.owner_thread(), access.owner_thread());
                calls.set(calls.get() + 1);
                if body_fails {
                    Err(BlError::ValueError("injected body failure".to_owned()))
                } else {
                    Ok(42)
                }
            });

            assert_eq!(calls.get(), 1);
            assert_eq!(context.getattr("exit_calls")?.extract::<usize>()?, 1);
            assert_eq!(context.getattr("stack")?.len()?, 0);
            match (body_fails, cleanup_fails, result) {
                (false, false, Ok(42)) => {}
                (true, false, Err(BlError::ValueError(message))) => {
                    assert!(message.contains("injected body failure"), "body failure is returned");
                }
                (false, true, Err(BlError::PyError(error))) => {
                    assert!(error.to_string().contains("injected exit failure"), "cleanup failure is returned");
                    assert!(matches!(session.access(py), Err(BlError::DependencyError(_))), "cleanup failure invalidates the session");
                }
                (true, true, Err(BlError::PrimaryAndCleanup { primary, cleanup })) => {
                    assert!(primary.to_string().contains("injected body failure"), "body failure remains primary");
                    assert!(cleanup.to_string().contains("injected exit failure"), "cleanup failure remains paired");
                    assert!(matches!(session.access(py), Err(BlError::DependencyError(_))), "paired cleanup failure invalidates the session");
                }
                (body_fails, cleanup_fails, result) => panic!(
                    "unexpected result for body_fails={body_fails}, cleanup_fails={cleanup_fails}: {result:?}"
                ),
            }
            Ok(())
        })
        .expect("TempOverride::with result child must complete");
    }

    #[test]
    fn with_skips_callback_when_enter_fails() {
        const CHILD: &str = "BLR_TEMP_OVERRIDE_WITH_ENTER_FAILURE_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::temp_override::tests::with_skips_callback_when_enter_fails",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let overrides = PyDict::new(py);
            let context = py.import("bpy")?.getattr("context")?;
            context.setattr("fail_enter", true)?;
            context.setattr("fail_exit", true)?;
            let calls = Cell::new(0);
            let error = TempOverride::with(access, &overrides, |_| {
                calls.set(calls.get() + 1);
                Ok(())
            })
            .expect_err("injected enter failure must be returned");
            assert_eq!(calls.get(), 0);
            assert_eq!(context.getattr("enter_calls")?.extract::<usize>()?, 1);
            assert_eq!(context.getattr("exit_calls")?.extract::<usize>()?, 1);
            match error {
                BlError::PrimaryAndCleanup { primary, cleanup } => {
                    assert!(
                        primary.to_string().contains("injected enter failure"),
                        "entry failure remains primary"
                    );
                    assert!(
                        cleanup.to_string().contains("injected exit failure"),
                        "cleanup failure remains paired"
                    );
                }
                error => panic!("expected paired entry and cleanup errors, got {error:?}"),
            }
            Ok(())
        })
        .expect("TempOverride::with entry-failure child must complete");
    }

    #[test]
    fn with_preserves_unwind_cleanup_and_nested_lifo_order() {
        const CHILD: &str = "BLR_TEMP_OVERRIDE_WITH_UNWIND_NESTED_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::temp_override::tests::with_preserves_unwind_cleanup_and_nested_lifo_order",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let context = py.import("bpy")?.getattr("context")?;
            let panic_overrides = PyDict::new(py);
            let panic = panic::catch_unwind(AssertUnwindSafe(|| {
                TempOverride::with(access, &panic_overrides, |_| -> Result<()> {
                    panic!("injected scoped body panic");
                })
            }));
            assert!(panic.is_err(), "scoped body panic propagates");
            assert_eq!(context.getattr("exit_calls")?.extract::<usize>()?, 1);
            assert_eq!(context.getattr("stack")?.len()?, 0);

            let outer_overrides = PyDict::new(py);
            outer_overrides.set_item("name", "outer")?;
            let inner_overrides = PyDict::new(py);
            inner_overrides.set_item("name", "inner")?;
            TempOverride::with(access, &outer_overrides, |access| {
                TempOverride::with(access, &inner_overrides, |_| Ok(()))
            })?;
            assert_eq!(context.getattr("exit_calls")?.extract::<usize>()?, 3);
            assert_eq!(context.getattr("stack")?.len()?, 0);
            assert_eq!(context.getattr("order_errors")?.extract::<usize>()?, 0);
            assert_eq!(
                context.getattr("exit_names")?.extract::<Vec<String>>()?,
                vec!["unnamed", "inner", "outer"]
            );
            Ok(())
        })
        .expect("TempOverride::with unwind/nested child must complete");
    }

    #[test]
    fn new_tracing_panic_drops_registered_manager() {
        const CHILD: &str = "BLR_TEMP_OVERRIDE_NEW_TRACING_PANIC_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::temp_override::tests::new_tracing_panic_drops_registered_manager",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let overrides = PyDict::new(py);
            let events = Arc::new(AtomicUsize::new(0));
            let result = subscriber::with_default(
                PanicSubscriber {
                    events,
                    panic_on: 2,
                },
                || {
                    panic::catch_unwind(AssertUnwindSafe(|| {
                        TempOverride::try_new(access, &overrides)
                    }))
                },
            );
            assert!(result.is_err(), "the second enter event must panic");
            assert!(
                !has_active_overrides(),
                "panicking enter hook leaves no active override"
            );
            let context = py.import("bpy")?.getattr("context")?;
            assert_eq!(context.getattr("exit_calls")?.extract::<usize>()?, 1);
            assert_eq!(context.getattr("stack")?.len()?, 0);
            Ok(())
        })
        .expect("new tracing panic child must complete");
    }

    #[test]
    fn close_tracing_panic_drains_deferred_managers() {
        const CHILD: &str = "BLR_TEMP_OVERRIDE_CLOSE_TRACING_PANIC_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::temp_override::tests::close_tracing_panic_drains_deferred_managers",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let outer_overrides = PyDict::new(py);
            outer_overrides.set_item("name", "outer")?;
            let inner_overrides = PyDict::new(py);
            inner_overrides.set_item("name", "inner")?;
            let outer = TempOverride::try_new(access, &outer_overrides)?;
            let mut inner = TempOverride::try_new(access, &inner_overrides)?;
            drop(outer);

            let result = subscriber::with_default(
                PanicSubscriber {
                    events: Arc::new(AtomicUsize::new(0)),
                    panic_on: 1,
                },
                || panic::catch_unwind(AssertUnwindSafe(|| inner.close(access))),
            );
            assert!(result.is_err(), "the close event must panic");
            assert!(
                !has_active_overrides(),
                "panicking close hook leaves no active override"
            );
            let context = py.import("bpy")?.getattr("context")?;
            assert_eq!(context.getattr("exit_calls")?.extract::<usize>()?, 2);
            assert_eq!(context.getattr("stack")?.len()?, 0);
            assert_eq!(
                context.getattr("exit_names")?.extract::<Vec<String>>()?,
                vec!["inner", "outer"]
            );
            Ok(())
        })
        .expect("close tracing panic child must complete");
    }

    #[test]
    fn deferred_drop_failure_reports_deferred_error() {
        const CHILD: &str = "BLR_TEMP_OVERRIDE_DEFERRED_DROP_FAILURE_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::temp_override::tests::deferred_drop_failure_reports_deferred_error",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let outer_overrides = PyDict::new(py);
            outer_overrides.set_item("name", "outer")?;
            let inner_overrides = PyDict::new(py);
            inner_overrides.set_item("name", "inner")?;
            let outer = TempOverride::try_new(access, &outer_overrides)?;
            let inner = TempOverride::try_new(access, &inner_overrides)?;
            drop(outer);

            let context = py.import("bpy")?.getattr("context")?;
            context
                .getattr("fail_exit_names")?
                .call_method1("append", ("outer",))?;
            let ((), log) = test_tracing::with_capture(|| drop(inner));
            assert!(
                !has_active_overrides(),
                "drop cleanup leaves no active override"
            );
            assert_eq!(context.getattr("exit_calls")?.extract::<usize>()?, 2);
            assert_eq!(context.getattr("stack")?.len()?, 0);
            let cleanup_events =
                log.events_named("temporary context override cleanup failed during Drop");
            assert_eq!(cleanup_events.len(), 1);
            assert_eq!(
                cleanup_events[0].field_keys(),
                ["resource", "operation", "category"]
            );
            assert_eq!(cleanup_events[0].field("category"), Some("python"));
            Ok(())
        })
        .expect("deferred-drop failure child must complete");
    }

    #[test]
    fn nested_overrides_require_lifo_close() {
        const CHILD: &str = "BLR_TEMP_OVERRIDE_LIFO_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::temp_override::tests::nested_overrides_require_lifo_close",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let outer_overrides = PyDict::new(py);
            outer_overrides.set_item("name", "outer")?;
            let inner_overrides = PyDict::new(py);
            inner_overrides.set_item("name", "inner")?;
            let mut outer = TempOverride::try_new(access, &outer_overrides)?;
            let mut inner = TempOverride::try_new(access, &inner_overrides)?;

            let error = outer
                .close(access)
                .expect_err("closing the outer guard first must fail");
            assert!(
                matches!(error, BlError::ValueError(message) if message.contains("LIFO")),
                "out-of-order close reports the LIFO violation"
            );
            assert_eq!(
                py.import("bpy")?
                    .getattr("context")?
                    .getattr("exit_calls")?
                    .extract::<usize>()?,
                0
            );

            inner.close(access)?;
            outer.close(access)?;
            outer.close(access)?;
            let context = py.import("bpy")?.getattr("context")?;
            assert_eq!(context.getattr("order_errors")?.extract::<usize>()?, 0);
            assert_eq!(context.getattr("stack")?.len()?, 0);
            assert_eq!(
                context.getattr("exit_names")?.extract::<Vec<String>>()?,
                vec!["inner", "outer"]
            );
            Ok(())
        })
        .expect("LIFO child must complete");
    }

    #[test]
    fn out_of_order_drop_defers_until_inner_close() {
        const CHILD: &str = "BLR_TEMP_OVERRIDE_DEFERRED_DROP_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::temp_override::tests::out_of_order_drop_defers_until_inner_close",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let outer_overrides = PyDict::new(py);
            outer_overrides.set_item("name", "outer")?;
            let inner_overrides = PyDict::new(py);
            inner_overrides.set_item("name", "inner")?;
            let outer = TempOverride::try_new(access, &outer_overrides)?;
            let mut inner = TempOverride::try_new(access, &inner_overrides)?;
            drop(outer);

            let context = py.import("bpy")?.getattr("context")?;
            assert_eq!(context.getattr("exit_calls")?.extract::<usize>()?, 0);
            inner.close(access)?;
            assert_eq!(context.getattr("order_errors")?.extract::<usize>()?, 0);
            assert_eq!(context.getattr("stack")?.len()?, 0);
            assert_eq!(context.getattr("exit_calls")?.extract::<usize>()?, 2);
            assert_eq!(
                context.getattr("exit_names")?.extract::<Vec<String>>()?,
                vec!["inner", "outer"]
            );
            Ok(())
        })
        .expect("deferred-drop child must complete");
    }

    #[test]
    fn reentrant_enter_fails_closed_without_stale_exit() {
        const CHILD: &str = "BLR_TEMP_OVERRIDE_REENTRANT_ENTER_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::temp_override::tests::reentrant_enter_fails_closed_without_stale_exit",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            py.run(
                c"import bpy\nbpy.context.reenter_on_enter = lambda: bpy.app.handlers.load_pre[0]()\n",
                None,
                None,
            )?;
            let overrides = PyDict::new(py);
            let Err(error) = TempOverride::try_new(access, &overrides) else {
                panic!("reentrant document transition must reject the guard");
            };
            assert!(matches!(error, BlError::StaleDocument { .. }), "reentrant transition rejects the override");
            let context = py.import("bpy")?.getattr("context")?;
            assert_eq!(context.getattr("enter_calls")?.extract::<usize>()?, 1);
            assert_eq!(context.getattr("exit_calls")?.extract::<usize>()?, 0);
            assert!(matches!(session.access(py), Err(BlError::DependencyError(_))), "reentrant transition invalidates the session");
            Ok(())
        })
        .expect("reentrant-enter child must complete");
    }

    #[test]
    fn external_load_with_live_override_stays_terminal() {
        const CHILD: &str = "BLR_TEMP_OVERRIDE_EXTERNAL_LOAD_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::temp_override::tests::external_load_with_live_override_stays_terminal",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let invalidation_probe = access.temp_override_invalidation_probe();
            let overrides = PyDict::new(py);
            let mut guard = TempOverride::try_new(access, &overrides)?;
            let context = py.import("bpy")?.getattr("context")?;
            let on_del = PyCFunction::new_closure(
                py,
                None,
                None,
                move |_args: &Bound<'_, PyTuple>,
                      _kwargs: Option<&Bound<'_, PyDict>>|
                      -> PyResult<bool> { Ok(invalidation_probe()) },
            )?;
            context.setattr("on_del", on_del)?;
            context.setattr("last_override", py.None())?;
            let handlers = py.import("bpy")?.getattr("app")?.getattr("handlers")?;
            handlers.getattr("load_pre")?.get_item(0)?.call0()?;
            assert!(
                matches!(
                    session.access(py),
                    Err(BlError::DependencyError(message)) if message.contains("invalidated")
                ),
                "load pre invalidates session access"
            );
            py.import("gc")?.call_method0("collect")?;
            assert_eq!(context.getattr("del_calls")?.extract::<usize>()?, 1);
            assert!(
                context.getattr("del_result")?.extract::<bool>()?,
                "manager destructor observes invalidated access"
            );
            handlers.getattr("load_post")?.get_item(0)?.call0()?;
            assert!(
                matches!(
                    session.access(py),
                    Err(BlError::DependencyError(message)) if message.contains("invalidated")
                ),
                "load post keeps session access invalidated"
            );
            drop(
                guard
                    .close(access)
                    .expect_err("terminal load must reject cleanup"),
            );
            Ok(())
        })
        .expect("external-load child must complete");
    }

    #[test]
    fn project_transition_rejects_live_override() {
        const CHILD: &str = "BLR_TEMP_OVERRIDE_PROJECT_TRANSITION_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::temp_override::tests::project_transition_rejects_live_override",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let overrides = PyDict::new(py);
            let guard = TempOverride::try_new(access, &overrides)?;
            let error = session
                .begin_document_transition()
                .expect_err("project transitions must reject live overrides");
            assert!(
                matches!(
                    error,
                    BlError::ValueError(message)
                        if message.contains("temporary context overrides")
                ),
                "document transition rejects live overrides"
            );
            drop(guard);
            Ok(())
        })
        .expect("project-transition child must complete");
    }

    #[test]
    fn reentrant_exit_fails_closed_after_one_exit() {
        const CHILD: &str = "BLR_TEMP_OVERRIDE_REENTRANT_EXIT_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::temp_override::tests::reentrant_exit_fails_closed_after_one_exit",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let overrides = PyDict::new(py);
            let mut guard = TempOverride::try_new(access, &overrides)?;
            py.run(
                c"import bpy\nbpy.context.reenter_on_exit = lambda: bpy.app.handlers.load_pre[0]()\n",
                None,
                None,
            )?;
            let Err(error) = guard.close(access) else {
                panic!("reentrant exit must report stale context");
            };
            assert!(matches!(
                error,
                BlError::DependencyError(message) if message.contains("invalidated")
            ), "reentrant exit reports invalidated context");
            let context = py.import("bpy")?.getattr("context")?;
            assert_eq!(context.getattr("exit_calls")?.extract::<usize>()?, 1);
            assert!(matches!(session.access(py), Err(BlError::DependencyError(_))), "reentrant exit invalidates the session");
            Ok(())
        })
        .expect("reentrant-exit child must complete");
    }

    #[test]
    fn exit_failure_poison_precedes_manager_destructor() {
        const CHILD: &str = "BLR_TEMP_OVERRIDE_EXIT_DESTRUCTOR_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::temp_override::tests::exit_failure_poison_precedes_manager_destructor",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let invalidation_probe = access.temp_override_invalidation_probe();
            let context = py.import("bpy")?.getattr("context")?;
            let on_del = PyCFunction::new_closure(
                py,
                None,
                None,
                move |_args: &Bound<'_, PyTuple>,
                      _kwargs: Option<&Bound<'_, PyDict>>|
                      -> PyResult<bool> {
                    if invalidation_probe() {
                        Ok(true)
                    } else {
                        Err(PyRuntimeError::new_err(
                            "safe session access remained available during manager destruction",
                        ))
                    }
                },
            )?;
            context.setattr("on_del", on_del)?;

            let overrides = PyDict::new(py);
            let mut guard = TempOverride::try_new(access, &overrides)?;
            context.setattr("last_override", py.None())?;
            context.setattr("fail_exit", true)?;
            let error = guard
                .close(access)
                .expect_err("injected exit failure must be returned");
            assert!(
                error.to_string().contains("injected exit failure"),
                "injected exit failure is returned"
            );
            drop(error);
            py.import("gc")?.call_method0("collect")?;
            assert_eq!(context.getattr("del_calls")?.extract::<usize>()?, 1);
            assert!(
                context.getattr("del_result")?.extract::<bool>()?,
                "manager destructor observes invalidated access"
            );
            assert!(
                matches!(session.access(py), Err(BlError::DependencyError(_))),
                "exit failure invalidates the session"
            );
            Ok(())
        })
        .expect("exit-destructor child must complete");
    }

    #[test]
    fn invalidation_releases_managers_after_registry_borrow() {
        const CHILD: &str = "BLR_TEMP_OVERRIDE_INVALIDATION_DESTRUCTOR_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::temp_override::tests::invalidation_releases_managers_after_registry_borrow",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let context = py.import("bpy")?.getattr("context")?;
            let on_del = PyCFunction::new_closure(
                py,
                None,
                None,
                |_args: &Bound<'_, PyTuple>,
                 _kwargs: Option<&Bound<'_, PyDict>>|
                 -> PyResult<bool> { Ok(!has_active_overrides()) },
            )?;
            context.setattr("on_del", on_del)?;

            let overrides = PyDict::new(py);
            let guard = TempOverride::try_new(access, &overrides)?;
            context.setattr("last_override", py.None())?;
            assert!(
                invalidate_all(),
                "override invalidation releases registered managers"
            );
            py.import("gc")?.call_method0("collect")?;
            assert_eq!(context.getattr("del_calls")?.extract::<usize>()?, 1);
            assert!(
                context.getattr("del_result")?.extract::<bool>()?,
                "manager destructor observes the released registry"
            );
            drop(guard);
            Ok(())
        })
        .expect("invalidation-destructor child must complete");
    }

    #[test]
    fn exit_failure_invalidates_runtime_and_is_not_retried() {
        const CHILD: &str = "BLR_TEMP_OVERRIDE_EXIT_FAILURE_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::temp_override::tests::exit_failure_invalidates_runtime_and_is_not_retried",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let overrides = PyDict::new(py);
            let mut guard = TempOverride::try_new(access, &overrides)?;
            let context = py.import("bpy")?.getattr("context")?;
            context.setattr("fail_exit", true)?;
            let error = guard
                .close(access)
                .expect_err("injected exit failure must be returned");
            assert!(
                error.to_string().contains("injected exit failure"),
                "injected exit failure is returned"
            );
            drop(guard);
            assert_eq!(context.getattr("exit_calls")?.extract::<usize>()?, 1);
            assert!(
                matches!(session.access(py), Err(BlError::DependencyError(_))),
                "exit failure invalidates the session"
            );
            Ok(())
        })
        .expect("exit-failure child must complete");
    }
}
