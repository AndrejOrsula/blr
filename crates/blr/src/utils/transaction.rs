//! Private mutation-plan support for multi-step Blender operations.
//!
//! A mutation is deliberately represented as a short, local plan rather than a public
//! transaction abstraction.  The runner owns only the rollback actions that have been registered
//! after successful mutation steps; callers keep the domain-specific plan and its Blender handles.
//!
//! Unwinding is contained, not absorbed. A panic in the plan, in an inverse or in a rollback
//! diagnostic cannot skip the remaining inverses. The first payload resumes once the rollback loop
//! has finished, and the runtime is terminally invalidated when the outermost plan exits, because
//! the unwind discards the returned error which would otherwise describe what rollback restored.
//! This containment is best-effort defense in depth (README, Runtime), not a guarantee any
//! caller may rely on: it applies only while unwinding, and a `panic = "abort"` build, or a second
//! panic that escapes a destructor during an unwind, aborts the process before the remaining
//! inverses run.

use crate::error::BlError;
use crate::result::Result;
use crate::runtime::{BlenderSession, DocumentBinding};
use std::any::Any;
use std::cell::Cell;
use std::panic::AssertUnwindSafe;

use crate::runtime;
pub(crate) use crate::runtime::DispatchOutcome;
use std::{mem, panic};

type RollbackAction<'scope> = Box<dyn FnOnce() -> Result<()> + 'scope>;
type PanicPayload = Box<dyn Any + Send>;

/// Why a plan stopped before it committed.
enum Abort {
    Error(BlError),
    Panic(PanicPayload),
}

impl Abort {
    /// Bounded category for the rollback diagnostics; a panic payload is never rendered.
    fn tracing_category(&self) -> &'static str {
        match self {
            Self::Error(error) => error.tracing_category(),
            Self::Panic(_) => "panic",
        }
    }
}

/// The first panic caught during rollback; every later payload is discarded.
#[derive(Default)]
struct DeferredUnwind(Option<PanicPayload>);

impl DeferredUnwind {
    fn defer(&mut self, payload: PanicPayload) {
        if self.0.is_none() {
            self.0 = Some(payload);
        } else {
            discard(payload);
        }
    }

    /// Runs `f` as its own unwind boundary, so a panic cannot skip the remaining rollback.
    fn contain(&mut self, f: impl FnOnce()) {
        if let Err(payload) = panic::catch_unwind(AssertUnwindSafe(f)) {
            self.defer(payload);
        }
    }

    /// Runs one inverse. Its panic is an uncertain cleanup: it is reported like a failed inverse
    /// and deferred, so the remaining inverses still run.
    fn inverse(&mut self, inverse: RollbackAction<'_>) -> Result<()> {
        panic::catch_unwind(AssertUnwindSafe(inverse)).unwrap_or_else(|payload| {
            let error = BlError::DependencyError(format!(
                "rollback action panicked: {}",
                panic_message(payload.as_ref()),
            ));
            self.defer(payload);
            Err(error)
        })
    }

    /// Returns only when rollback caught no panic.
    fn resume_if_caught(self) {
        if let Some(payload) = self.0 {
            resume_uncertain(payload);
        }
    }

    /// Resumes the plan's own panic, which precedes any caught during its rollback.
    fn resume_original(self, original: PanicPayload) -> ! {
        if let Some(later) = self.0 {
            discard(later);
        }
        resume_uncertain(original)
    }
}

#[derive(Clone, Copy)]
struct RunState {
    depth: usize,
    invalidation_pending: bool,
}

thread_local! {
    /// Nesting depth of [`run`] on this thread, and whether a contained panic is still waiting for
    /// the outermost run to invalidate the runtime.
    static RUN_SCOPE: Cell<RunState> = const { Cell::new(RunState {
        depth: 0,
        invalidation_pending: false,
    }) };
}

/// Keeps terminal invalidation behind the outermost [`run`]'s rollback loop.
///
/// Plans nest: a plan step or an inverse can run its own plan. A nested plan that caught a panic
/// only marks the invalidation pending, so the enclosing rollback still runs every remaining
/// inverse against a live runtime. The outermost scope invalidates on exit, after its own loop,
/// including when code between the two swallowed the nested panic.
struct RunScope;

impl RunScope {
    fn enter() -> Self {
        let _ = RUN_SCOPE.try_with(|scope| {
            let state = scope.get();
            scope.set(RunState {
                depth: state.depth.saturating_add(1),
                invalidation_pending: state.invalidation_pending,
            });
        });
        Self
    }
}

impl Drop for RunScope {
    fn drop(&mut self) {
        let invalidate = RUN_SCOPE
            .try_with(|scope| {
                let state = scope.get();
                let depth = state.depth.saturating_sub(1);
                let invalidate = depth == 0 && state.invalidation_pending;
                scope.set(RunState {
                    depth,
                    invalidation_pending: state.invalidation_pending && !invalidate,
                });
                invalidate
            })
            .unwrap_or(false);
        if invalidate {
            invalidate_runtime();
        }
    }
}

/// Marks the runtime for terminal invalidation when the outermost [`run`] exits.
///
/// Deferring keeps every enclosing rollback loop running against a live runtime; without a
/// thread-local scope the runtime is invalidated at once.
fn mark_uncertain() {
    let marked = RUN_SCOPE.try_with(|scope| {
        let state = scope.get();
        scope.set(RunState {
            depth: state.depth,
            invalidation_pending: true,
        });
    });
    if marked.is_err() {
        invalidate_runtime();
    }
}

/// Marks the runtime for terminal invalidation, then resumes `payload`.
///
/// Called only after a rollback loop has finished. A panic can interrupt a step after Blender
/// changed but before its inverse was registered, and the unwind drops the paired error which
/// would report a failed or partial rollback, so the runtime cannot stay valid over that outcome.
fn resume_uncertain(payload: PanicPayload) -> ! {
    mark_uncertain();
    panic::resume_unwind(payload)
}

fn invalidate_runtime() {
    if let Err(nested) = panic::catch_unwind(BlenderSession::invalidate_after_unwind) {
        discard(nested);
    }
}

/// Drops a secondary panic payload without letting its destructor unwind.
fn discard(payload: PanicPayload) {
    if let Err(nested) = panic::catch_unwind(AssertUnwindSafe(move || drop(payload))) {
        mem::forget(nested);
    }
}

fn panic_message(payload: &(dyn Any + Send)) -> &str {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("unknown panic payload")
}

/// Fallible rollback runner used by bounded domain mutation plans.
///
/// Only [`run`] builds a runner, so every plan has its unwind containment and run scope.
pub(crate) struct RollbackRunner<'scope> {
    operation: &'static str,
    completed_steps: usize,
    irreversible_steps: usize,
    rollback_actions: Vec<RollbackAction<'scope>>,
    /// The document the plan started against, or `None` when no process runtime existed then.
    document: Option<DocumentBinding>,
}

impl<'scope> RollbackRunner<'scope> {
    /// Binds the plan to the current document. Inverses hold handles from that document, so
    /// rollback refuses to run them once the document epoch has changed.
    fn new(operation: &'static str) -> Self {
        Self {
            operation,
            completed_steps: 0,
            irreversible_steps: 0,
            rollback_actions: Vec::new(),
            document: runtime::document_binding_if_initialized(),
        }
    }

    /// Whether the runtime now exposes a different document than the plan started against.
    fn document_changed(&self) -> bool {
        self.document
            .is_some_and(|start| runtime::document_binding_if_initialized() != Some(start))
    }

    /// Applies one reversible step.  The caller must register its inverse only after this returns
    /// `Ok`, which makes an inverse impossible to run for a mutation that did not commit.
    #[cfg(test)]
    pub(crate) fn step<T>(&mut self, apply: impl FnOnce() -> Result<T>) -> Result<T> {
        let value = apply()?;
        self.completed_steps += 1;
        Ok(value)
    }

    /// Applies work for which Blender cannot promise that an error means "nothing changed".
    /// Successful work is still counted as a completed step; a failed attempt is surfaced as a
    /// partial mutation before the already-registered reversible work is rolled back.
    pub(crate) fn non_restorable_step<T>(
        &mut self,
        apply: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        match apply() {
            Ok(value) => {
                self.completed_steps += 1;
                Ok(value)
            }
            Err(source) => Err(BlError::PartialMutation {
                operation: self.operation,
                // The failing step may have mutated Blender before returning an error, but it is
                // not known to have committed. Report only the preceding confirmed steps.
                completed_steps: self.completed_steps,
                source: Box::new(source),
            }),
        }
    }

    /// Applies a fenced, non-restorable step without claiming a mutation when its leading fence
    /// prevented the Blender call. Once dispatch starts, an error remains partial because the
    /// postcondition may be uncertain.
    pub(crate) fn non_restorable_dispatch<T>(
        &mut self,
        apply: impl FnOnce() -> DispatchOutcome<T>,
    ) -> Result<T> {
        match apply() {
            DispatchOutcome::Blocked(error) => Err(error),
            DispatchOutcome::Attempted(result) => self.non_restorable_step(|| result),
        }
    }

    /// Registers an exact inverse before dispatch, then discards only that inverse when the
    /// leading fence proves that Blender was never called. The inverse remains available for an
    /// attempted call, including an error or unwind whose mutation postcondition is uncertain.
    pub(crate) fn non_restorable_dispatch_with_rollback<T>(
        &mut self,
        apply: impl FnOnce() -> DispatchOutcome<T>,
        rollback: impl FnOnce() -> Result<()> + 'scope,
    ) -> Result<T> {
        let rollback_count = self.rollback_actions.len();
        self.register_rollback(rollback);
        match apply() {
            DispatchOutcome::Blocked(error) => {
                debug_assert_eq!(
                    self.rollback_actions.len(),
                    rollback_count + 1,
                    "a blocked dispatch must leave only the just-registered rollback to discard"
                );
                self.rollback_actions.pop();
                Err(error)
            }
            DispatchOutcome::Attempted(result) => self.non_restorable_step(|| result),
        }
    }

    /// Applies a mutation for which no inverse is available. A failure from this call is
    /// immediately partial; if it succeeds and a later step fails, the later primary error is
    /// wrapped as partial before ordinary rollback actions run.
    pub(crate) fn irreversible_step<T>(&mut self, apply: impl FnOnce() -> Result<T>) -> Result<T> {
        let value = self.non_restorable_step(apply)?;
        self.irreversible_steps += 1;
        Ok(value)
    }

    /// Fenced counterpart to [`Self::irreversible_step`].
    pub(crate) fn irreversible_dispatch<T>(
        &mut self,
        apply: impl FnOnce() -> DispatchOutcome<T>,
    ) -> Result<T> {
        let value = self.non_restorable_dispatch(apply)?;
        self.irreversible_steps += 1;
        Ok(value)
    }

    /// Registers an inverse or exact snapshot restore. A restore may be registered before an
    /// uncertain descriptor call when it is safe and idempotent against the pre-call state.
    pub(crate) fn register_rollback(&mut self, rollback: impl FnOnce() -> Result<()> + 'scope) {
        self.rollback_actions.push(Box::new(rollback));
    }

    /// Wraps a returned primary error as a partial mutation once; a panic stays a panic.
    fn partial(&self, primary: Abort) -> Abort {
        match primary {
            Abort::Error(primary) if !matches!(primary, BlError::PartialMutation { .. }) => {
                Abort::Error(BlError::PartialMutation {
                    operation: self.operation,
                    completed_steps: self.completed_steps,
                    source: Box::new(primary),
                })
            }
            primary => primary,
        }
    }

    fn rollback(mut self, primary: Abort) -> BlError {
        let mut primary = if self.irreversible_steps > 0 {
            self.partial(primary)
        } else {
            primary
        };
        // Each diagnostic and each inverse is its own unwind boundary; a caught panic is deferred
        // until the loop below has run every remaining inverse in LIFO order.
        let mut unwind = DeferredUnwind::default();
        // Structured primary/rollback diagnostics: the runner is the only seam that knows the
        // plan shape, so it reports the primary error and per-action rollback failures here.
        // The combined error below still carries every diagnostic for the caller; warn level is
        // reserved for the rollback-action failures this seam owns.
        unwind.contain(|| {
            tracing::debug!(
                operation = self.operation,
                completed_steps = self.completed_steps,
                irreversible_steps = self.irreversible_steps,
                rollback_action_count = self.rollback_actions.len(),
                primary_category = primary.tracing_category(),
                "mutation rollback started"
            );
        });
        let mut cleanup_errors = Vec::new();
        // Index in rollback execution order (actions run in reverse registration order).
        let mut rollback_action_index = 0_usize;
        let mut failed_rollback_count = 0_usize;
        while !self.rollback_actions.is_empty() {
            // An invalidated runtime, or a document replaced since the plan started (a step or an
            // inverse ran a handler that loaded a file), leaves every remaining inverse holding
            // handles it must not write through. Both skips report partial state.
            let skip = match runtime::ensure_live_if_initialized() {
                Err(liveness) => Some(RollbackSkip::NotLive(liveness)),
                Ok(()) if self.document_changed() => Some(RollbackSkip::DocumentChanged),
                Ok(()) => None,
            };
            if let Some(skip) = skip {
                let skipped_count = self.rollback_actions.len();
                let skipped = skip.error(skipped_count);
                unwind.contain(|| match skip {
                    RollbackSkip::NotLive(_) => tracing::warn!(
                        operation = self.operation,
                        rollback_action_index,
                        skipped_rollback_action_count = skipped_count,
                        cleanup_category = skipped.tracing_category(),
                        "rollback actions skipped because Blender runtime is not live"
                    ),
                    RollbackSkip::DocumentChanged => tracing::warn!(
                        operation = self.operation,
                        rollback_action_index,
                        skipped_rollback_action_count = skipped_count,
                        cleanup_category = skipped.tracing_category(),
                        "rollback actions skipped because the Blender document changed"
                    ),
                });
                if matches!(skip, RollbackSkip::DocumentChanged) {
                    // The runtime stays active over a load, so nothing else stops later safe calls
                    // from building on the half-applied plan.
                    mark_uncertain();
                }
                cleanup_errors.push(skipped);
                failed_rollback_count += skipped_count;
                break;
            }
            let Some(rollback) = self.rollback_actions.pop() else {
                break;
            };
            if let Err(error) = unwind.inverse(rollback) {
                unwind.contain(|| {
                    tracing::warn!(
                        operation = self.operation,
                        rollback_action_index,
                        cleanup_category = error.tracing_category(),
                        "rollback action failed"
                    );
                });
                cleanup_errors.push(error);
                failed_rollback_count += 1;
            }
            rollback_action_index += 1;
        }
        // A skipped or failed inverse leaves the plan half restored, whatever made it fail.
        if failed_rollback_count > 0 {
            primary = self.partial(primary);
        }
        unwind.contain(|| {
            tracing::debug!(
                operation = self.operation,
                failed_rollback_count,
                "mutation rollback completed"
            );
        });

        // A caught panic resumes only here, after the loop, and terminal invalidation waits for
        // the outermost run's scope: no inverse may observe a runtime invalidated by an earlier
        // panic in the same or an enclosing rollback.
        let primary = match primary {
            Abort::Error(primary) => {
                unwind.resume_if_caught();
                primary
            }
            Abort::Panic(payload) => unwind.resume_original(payload),
        };
        match combine_diagnostics(cleanup_errors) {
            Some(cleanup) => BlError::PrimaryAndCleanup {
                primary: Box::new(primary),
                cleanup: Box::new(cleanup),
            },
            None => primary,
        }
    }
}

/// Runs a domain-specific mutation plan and rolls back every committed step when the plan fails.
///
/// The plan is bound to the document current when it starts. Rollback runs the registered
/// inverses in LIFO order and stops before the next one once the runtime is no longer live or the
/// document epoch has changed; a document change also terminally invalidates the runtime when the
/// outermost run exits. A returned primary error is wrapped as [`BlError::PartialMutation`] once
/// an irreversible step completed or any inverse failed or was skipped, and every cleanup error is
/// paired with it in execution order.
///
/// A panic from the plan is contained only long enough to run the registered inverses, then the
/// original panic resumes. A panic during rollback resumes after the remaining inverses ran. Either
/// way the outermost run terminally invalidates the runtime as it exits.
pub(crate) fn run<'a, T, F>(operation: &'static str, plan: F) -> Result<T>
where
    F: FnOnce(&mut RollbackRunner<'a>) -> Result<T>,
{
    // Declared first so it drops last: after the rollback below has finished.
    let _scope = RunScope::enter();
    let mut runner = RollbackRunner::new(operation);
    let primary = match panic::catch_unwind(AssertUnwindSafe(|| plan(&mut runner))) {
        Ok(Ok(value)) => return Ok(value),
        Ok(Err(primary)) => Abort::Error(primary),
        Err(payload) => Abort::Panic(payload),
    };
    Err(runner.rollback(primary))
}

/// Why rollback stopped before running every remaining inverse.
enum RollbackSkip {
    NotLive(BlError),
    DocumentChanged,
}

impl RollbackSkip {
    fn error(&self, skipped_count: usize) -> BlError {
        BlError::DependencyError(match self {
            Self::NotLive(liveness) => format!(
                "rollback skipped {skipped_count} remaining action(s) because the Blender runtime is not live: {liveness}"
            ),
            Self::DocumentChanged => format!(
                "rollback skipped {skipped_count} remaining action(s) because the Blender document changed since the mutation started"
            ),
        })
    }
}

/// Retains every diagnostic in execution order by nesting the existing binary error shape.
fn combine_diagnostics(errors: Vec<BlError>) -> Option<BlError> {
    errors
        .into_iter()
        .reduce(|primary, cleanup| BlError::PrimaryAndCleanup {
            primary: Box::new(primary),
            cleanup: Box::new(cleanup),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::BlErrorKind;
    use crate::utils::{test_child, test_tracing};
    use std::cell::RefCell;
    use std::fmt::Debug;
    use std::rc::Rc;
    use std::{env, panic};
    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id, Record};
    use tracing::subscriber::Interest;
    use tracing::{Event, Metadata, Subscriber, subscriber};

    #[test]
    fn blocked_dispatch_is_not_partial_without_prior_mutation() {
        let result = run("blocked first dispatch", |runner| {
            runner.non_restorable_dispatch(|| {
                DispatchOutcome::<()>::Blocked(BlError::DependencyError(
                    "leading fence failed".to_owned(),
                ))
            })
        });
        assert!(
            matches!(
                result,
                Err(BlError::DependencyError(message)) if message == "leading fence failed"
            ),
            "blocked dispatch returns its leading fence error"
        );
    }

    #[test]
    fn blocked_dispatch_discards_its_unused_pre_registered_inverse() {
        let inverse_calls = Cell::new(0);
        let result = run("blocked with inverse", |runner| {
            let inverse_calls = &inverse_calls;
            runner.non_restorable_dispatch_with_rollback(
                || {
                    DispatchOutcome::<()>::Blocked(BlError::DependencyError(
                        "leading fence failed".to_owned(),
                    ))
                },
                move || {
                    inverse_calls.set(inverse_calls.get() + 1);
                    Ok(())
                },
            )
        });
        assert!(
            matches!(result, Err(BlError::DependencyError(_))),
            "blocked dispatch preserves the dependency error"
        );
        assert_eq!(inverse_calls.get(), 0);
    }

    #[test]
    fn attempted_dispatch_error_is_partial() {
        let result = run("attempted dispatch", |runner| {
            runner.non_restorable_dispatch(|| {
                DispatchOutcome::<()>::Attempted(Err(BlError::ValueError(
                    "setter failed".to_owned(),
                )))
            })
        });
        assert!(
            matches!(
                result,
                Err(BlError::PartialMutation {
                    operation: "attempted dispatch",
                    completed_steps: 0,
                    source,
                }) if matches!(&*source, BlError::ValueError(message) if message == "setter failed")
            ),
            "attempted dispatch reports uncertain mutation"
        );
    }

    #[test]
    fn prior_irreversible_step_keeps_later_blocked_dispatch_partial() {
        let result = run("prior irreversible dispatch", |runner| {
            runner.irreversible_dispatch(|| DispatchOutcome::<()>::Attempted(Ok(())))?;
            runner.non_restorable_dispatch(|| {
                DispatchOutcome::<()>::Blocked(BlError::DependencyError(
                    "later leading fence failed".to_owned(),
                ))
            })
        });
        assert!(
            matches!(
                result,
                Err(BlError::PartialMutation {
                    operation: "prior irreversible dispatch",
                    completed_steps: 1,
                    source,
                }) if matches!(&*source, BlError::DependencyError(message) if message == "later leading fence failed")
            ),
            "failed dispatch after irreversible work reports partial mutation"
        );
    }

    #[derive(Debug, Default, PartialEq, Eq)]
    struct RecordingGraph {
        nodes: Vec<&'static str>,
        sockets: Vec<&'static str>,
        links: Vec<(&'static str, &'static str)>,
        attempts: Vec<&'static str>,
        rollback_order: Vec<&'static str>,
        fail_step: Option<usize>,
        step_attempts: usize,
        fail_rollbacks: Vec<&'static str>,
    }

    impl RecordingGraph {
        fn apply_node(&mut self, node: &'static str) -> Result<()> {
            self.attempts.push(node);
            let attempt = self.step_attempts;
            self.step_attempts += 1;
            if self.fail_step == Some(attempt) {
                return Err(BlError::ValueError(format!("step {node} failed")));
            }
            self.nodes.push(node);
            Ok(())
        }

        fn apply_socket(&mut self, socket: &'static str) -> Result<()> {
            self.attempts.push(socket);
            let attempt = self.step_attempts;
            self.step_attempts += 1;
            if self.fail_step == Some(attempt) {
                return Err(BlError::ValueError(format!("step {socket} failed")));
            }
            self.sockets.push(socket);
            Ok(())
        }

        fn apply_pair(&mut self) -> Result<()> {
            self.attempts.push("pair");
            let attempt = self.step_attempts;
            self.step_attempts += 1;
            if self.fail_step == Some(attempt) {
                return Err(BlError::ValueError("step pair failed".to_owned()));
            }
            self.links.push(("input", "output"));
            Ok(())
        }

        fn rollback_node(&mut self, node: &'static str) -> Result<()> {
            self.rollback_order.push(node);
            if self.fail_rollbacks.contains(&node) {
                return Err(BlError::ValueError(format!("rollback {node} failed")));
            }
            self.nodes.retain(|current| *current != node);
            self.links
                .retain(|(input, output)| *input != node && *output != node);
            Ok(())
        }

        fn rollback_socket(&mut self, socket: &'static str) -> Result<()> {
            self.rollback_order.push(socket);
            if self.fail_rollbacks.contains(&socket) {
                return Err(BlError::ValueError(format!("rollback {socket} failed")));
            }
            self.sockets.retain(|current| *current != socket);
            Ok(())
        }
    }

    fn recording_interface(
        fail_step: Option<usize>,
        fail_rollbacks: &[&'static str],
    ) -> Result<()> {
        let graph = Rc::new(RefCell::new(RecordingGraph {
            fail_step,
            fail_rollbacks: fail_rollbacks.to_vec(),
            ..RecordingGraph::default()
        }));

        run("recording interface", |runner| {
            runner.non_restorable_step(|| graph.borrow_mut().apply_socket("input"))?;
            let graph_for_rollback = Rc::clone(&graph);
            runner.register_rollback(move || {
                graph_for_rollback.borrow_mut().rollback_socket("input")
            });

            runner.non_restorable_step(|| graph.borrow_mut().apply_socket("output"))?;
            let graph_for_rollback = Rc::clone(&graph);
            runner.register_rollback(move || {
                graph_for_rollback.borrow_mut().rollback_socket("output")
            });
            Ok(())
        })?;

        assert_eq!(graph.borrow().sockets, ["input", "output"]);
        assert_eq!(graph.borrow().rollback_order, [] as [&str; 0]);
        Ok(())
    }

    fn recording_zone(fail_step: Option<usize>, fail_rollbacks: &[&'static str]) -> Result<()> {
        let graph = Rc::new(RefCell::new(RecordingGraph {
            fail_step,
            fail_rollbacks: fail_rollbacks.to_vec(),
            ..RecordingGraph::default()
        }));

        run("recording zone", |runner| {
            runner.non_restorable_step(|| graph.borrow_mut().apply_node("input"))?;
            let graph_for_rollback = Rc::clone(&graph);
            runner
                .register_rollback(move || graph_for_rollback.borrow_mut().rollback_node("input"));

            runner.non_restorable_step(|| graph.borrow_mut().apply_node("output"))?;
            let graph_for_rollback = Rc::clone(&graph);
            runner
                .register_rollback(move || graph_for_rollback.borrow_mut().rollback_node("output"));

            runner.non_restorable_step(|| graph.borrow_mut().apply_pair())?;
            Ok(())
        })?;

        assert_eq!(graph.borrow().nodes, ["input", "output"]);
        assert_eq!(graph.borrow().links, [("input", "output")]);
        assert_eq!(graph.borrow().rollback_order, [] as [&str; 0]);
        Ok(())
    }

    fn diagnostic_messages(error: &BlError, messages: &mut Vec<String>) {
        match error {
            BlError::PrimaryAndCleanup { primary, cleanup } => {
                diagnostic_messages(primary, messages);
                diagnostic_messages(cleanup, messages);
            }
            other @ (BlError::BuilderUninitializedFieldError(_)
            | BlError::DependencyError(_)
            | BlError::IoError(_)
            | BlError::PyError(_)
            | BlError::TypeError(_)
            | BlError::ResourceClosed { .. }
            | BlError::WrongOwner { .. }
            | BlError::StaleDocument { .. }
            | BlError::PrimaryAndValidation { .. }
            | BlError::PartialMutation { .. }
            | BlError::OperatorOutcome(_)
            | BlError::OperatorAdapter(_)
            | BlError::ValueError(_)) => messages.push(other.to_string()),
        }
    }

    #[test]
    fn recording_interface_rolls_back_each_step_and_reverses_order() {
        for fail_step in 0..2 {
            let graph = Rc::new(RefCell::new(RecordingGraph {
                fail_step: Some(fail_step),
                ..RecordingGraph::default()
            }));
            let result = run("recording interface", |runner| {
                runner.non_restorable_step(|| graph.borrow_mut().apply_socket("input"))?;
                let graph_for_rollback = Rc::clone(&graph);
                runner.register_rollback(move || {
                    graph_for_rollback.borrow_mut().rollback_socket("input")
                });
                runner.non_restorable_step(|| graph.borrow_mut().apply_socket("output"))?;
                let graph_for_rollback = Rc::clone(&graph);
                runner.register_rollback(move || {
                    graph_for_rollback.borrow_mut().rollback_socket("output")
                });
                Ok(())
            });

            assert!(result.is_err(), "failure at step {fail_step} must fail");
            let graph = graph.borrow();
            assert!(graph.sockets.is_empty(), "step {fail_step} left sockets");
            let expected = match fail_step {
                0 => vec![],
                1 => vec!["input"],
                _ => vec!["output", "input"],
            };
            assert_eq!(
                graph.rollback_order, expected,
                "failure at step {fail_step}"
            );
        }
    }

    #[test]
    fn recording_zone_rolls_back_each_step_and_reverses_order() {
        for fail_step in 0..=3 {
            let graph = Rc::new(RefCell::new(RecordingGraph {
                fail_step: Some(fail_step),
                ..RecordingGraph::default()
            }));
            let result = run("recording zone", |runner| {
                runner.non_restorable_step(|| graph.borrow_mut().apply_node("input"))?;
                let graph_for_rollback = Rc::clone(&graph);
                runner.register_rollback(move || {
                    graph_for_rollback.borrow_mut().rollback_node("input")
                });
                runner.non_restorable_step(|| graph.borrow_mut().apply_node("output"))?;
                let graph_for_rollback = Rc::clone(&graph);
                runner.register_rollback(move || {
                    graph_for_rollback.borrow_mut().rollback_node("output")
                });
                runner.non_restorable_step(|| graph.borrow_mut().apply_pair())?;
                Ok(())
            });

            if fail_step < 3 {
                assert!(result.is_err(), "failure at step {fail_step} must fail");
            } else {
                assert!(result.is_ok(), "the success path must commit every step");
            }
            let graph = graph.borrow();
            if fail_step < 3 {
                assert!(graph.nodes.is_empty(), "step {fail_step} left nodes");
                assert!(graph.links.is_empty(), "step {fail_step} left links");
            } else {
                assert_eq!(graph.nodes, ["input", "output"]);
                assert_eq!(graph.links, [("input", "output")]);
            }
            let expected_order = match fail_step {
                1 => vec!["input"],
                2 => vec!["output", "input"],
                _ => vec![],
            };
            assert_eq!(
                graph.rollback_order, expected_order,
                "failure at step {fail_step}"
            );
        }
    }

    #[test]
    fn rollback_preserves_primary_and_every_cleanup_error() {
        let graph = Rc::new(RefCell::new(RecordingGraph {
            fail_step: Some(2),
            fail_rollbacks: vec!["input", "output"],
            ..RecordingGraph::default()
        }));
        let error = run("recording zone", |runner| {
            runner.non_restorable_step(|| graph.borrow_mut().apply_node("input"))?;
            let graph_for_rollback = Rc::clone(&graph);
            runner
                .register_rollback(move || graph_for_rollback.borrow_mut().rollback_node("input"));
            runner.non_restorable_step(|| graph.borrow_mut().apply_node("output"))?;
            let graph_for_rollback = Rc::clone(&graph);
            runner
                .register_rollback(move || graph_for_rollback.borrow_mut().rollback_node("output"));
            runner.non_restorable_step(|| graph.borrow_mut().apply_pair())?;
            Ok(())
        })
        .expect_err("pair failure must be returned");

        let mut messages = Vec::new();
        diagnostic_messages(&error, &mut messages);
        assert_eq!(messages.len(), 3);
        assert!(
            messages[0].contains("step pair failed"),
            "diagnostics retain the primary error"
        );
        assert!(
            messages[1].contains("rollback output failed"),
            "diagnostics retain the output rollback error"
        );
        assert!(
            messages[2].contains("rollback input failed"),
            "diagnostics retain the input rollback error"
        );
        assert_eq!(
            graph.borrow().rollback_order,
            ["output", "input"],
            "all rollback attempts run in reverse order"
        );
        assert_eq!(graph.borrow().nodes, ["input", "output"]);
    }

    #[test]
    fn non_restorable_failure_is_explicitly_partial() {
        let error = run("recording zone", |runner| {
            runner.non_restorable_step(|| {
                Err::<(), _>(BlError::ValueError(
                    "unknown Blender mutation state".to_owned(),
                ))
            })
        })
        .expect_err("non-restorable failure must fail");

        assert!(
            matches!(
                error,
                BlError::PartialMutation {
                    operation: "recording zone",
                    completed_steps: 0,
                    ..
                }
            ),
            "failed rollback reports partial mutation"
        );
    }

    #[test]
    fn successful_recording_plans_have_no_rollback_activity() {
        recording_interface(None, &[]).expect("recording interface fixture succeeds");
        recording_zone(None, &[]).expect("recording zone fixture succeeds");
    }

    #[test]
    fn later_failure_after_irreversible_step_is_partial() {
        let error = run("irreversible plan", |runner| {
            runner.irreversible_step(|| Ok(()))?;
            Err::<(), _>(BlError::ValueError("later read failed".to_owned()))
        })
        .expect_err("later failure must fail");

        assert!(
            matches!(
                error,
                BlError::PartialMutation {
                    operation: "irreversible plan",
                    completed_steps: 1,
                    ..
                }
            ),
            "failed irreversible plan reports partial mutation"
        );
    }

    #[test]
    fn rollback_emits_structured_primary_and_rollback_diagnostics() {
        use tracing::Level;

        let graph = Rc::new(RefCell::new(RecordingGraph {
            fail_step: Some(2),
            fail_rollbacks: vec!["input", "output"],
            ..RecordingGraph::default()
        }));
        let (result, log) = test_tracing::with_capture(|| {
            run("recording zone", |runner| {
                runner.non_restorable_step(|| graph.borrow_mut().apply_node("input"))?;
                let graph_for_rollback = Rc::clone(&graph);
                runner.register_rollback(move || {
                    graph_for_rollback.borrow_mut().rollback_node("input")
                });
                runner.non_restorable_step(|| graph.borrow_mut().apply_node("output"))?;
                let graph_for_rollback = Rc::clone(&graph);
                runner.register_rollback(move || {
                    graph_for_rollback.borrow_mut().rollback_node("output")
                });
                runner.non_restorable_step(|| graph.borrow_mut().apply_pair())?;
                Ok(())
            })
        });
        drop(result.expect_err("pair failure must be returned"));

        assert_eq!(
            log.event_messages(),
            [
                "mutation rollback started",
                "rollback action failed",
                "rollback action failed",
                "mutation rollback completed",
            ]
        );

        let started = log.events_named("mutation rollback started")[0];
        assert_eq!(started.level, Level::DEBUG);
        assert_eq!(
            started.field_keys(),
            [
                "operation",
                "completed_steps",
                "irreversible_steps",
                "rollback_action_count",
                "primary_category",
            ]
        );
        assert_eq!(started.field("operation"), Some("recording zone"));
        assert_eq!(started.field("completed_steps"), Some("2"));
        assert_eq!(started.field("irreversible_steps"), Some("0"));
        assert_eq!(started.field("rollback_action_count"), Some("2"));
        assert_eq!(started.field("primary_category"), Some("partial_mutation"));

        let failures = log.events_named("rollback action failed");
        assert_eq!(failures.len(), 2, "one warning per failed rollback action");
        for (index, (event, expected)) in failures
            .iter()
            .zip(["rollback output failed", "rollback input failed"])
            .enumerate()
        {
            assert_eq!(event.level, Level::WARN);
            assert_eq!(
                event.field_keys(),
                ["operation", "rollback_action_index", "cleanup_category"]
            );
            assert_eq!(event.field("operation"), Some("recording zone"));
            assert_eq!(
                event.field("rollback_action_index"),
                Some(index.to_string().as_str()),
                "rollback actions are indexed in execution (reverse registration) order"
            );
            assert_eq!(event.field("cleanup_category"), Some("value"));
            assert!(
                !format!("{event:?}").contains(expected),
                "panic payload is excluded from rollback diagnostics"
            );
        }

        let completed = log.events_named("mutation rollback completed")[0];
        assert_eq!(completed.level, Level::DEBUG);
        assert_eq!(
            completed.field_keys(),
            ["operation", "failed_rollback_count"]
        );
        assert_eq!(completed.field("failed_rollback_count"), Some("2"));
    }

    #[test]
    fn rollback_trace_omits_private_paths_and_returned_pair_keeps_both_errors() {
        let primary_path = "/private/users/alice/primary.blend";
        let cleanup_path = "/private/users/alice/cleanup.blend";
        let (result, capture) = test_tracing::with_capture(|| {
            run("private operation", |runner| {
                runner.register_rollback(|| {
                    Err(BlError::ValueError(format!(
                        "rollback failed at {cleanup_path}"
                    )))
                });
                runner.non_restorable_step(|| {
                    Err(BlError::ValueError(format!(
                        "primary failed at {primary_path}"
                    )))
                })?;
                Ok(())
            })
        });

        let Err(BlError::PrimaryAndCleanup { primary, cleanup }) = result else {
            panic!("both errors must remain returned: {result:?}");
        };
        assert!(
            primary.to_string().contains(primary_path),
            "primary error retains its path"
        );
        assert!(
            cleanup.to_string().contains(cleanup_path),
            "cleanup error retains its path"
        );
        assert_eq!(
            capture.events_named("mutation rollback started")[0].field("primary_category"),
            Some("partial_mutation")
        );
        assert_eq!(
            capture.events_named("rollback action failed")[0].field("cleanup_category"),
            Some("value")
        );
        assert!(
            !format!("{capture:?}").contains(primary_path),
            "tracing omits the primary path"
        );
        assert!(
            !format!("{capture:?}").contains(cleanup_path),
            "tracing omits the cleanup path"
        );
    }

    #[test]
    fn successful_plan_emits_no_rollback_events() {
        let (result, log) = test_tracing::with_capture(|| {
            run("quiet plan", |runner| {
                runner.step(|| Ok(()))?;
                runner.register_rollback(|| Ok(()));
                Ok(())
            })
        });
        result.expect("successful plan must succeed");
        assert!(
            log.events.is_empty() && log.spans.is_empty(),
            "a committed plan must not emit rollback diagnostics: {log:?}"
        );
    }

    /// Unwind tests observe the process-wide runtime registry, so each runs alone in a child.
    fn in_unwind_child(test: &str) -> bool {
        const CHILD: &str = "BLR_TRANSACTION_UNWIND_CHILD";
        if env::var_os(CHILD).is_some() {
            return true;
        }
        test_child::run_exact_child(&format!("utils::transaction::tests::{test}"), CHILD, "1");
        false
    }

    type Order = Rc<RefCell<Vec<&'static str>>>;

    fn record(order: &Order, name: &'static str) -> impl FnOnce() -> Result<()> + 'static {
        let order = Rc::clone(order);
        move || {
            order.borrow_mut().push(name);
            Ok(())
        }
    }

    /// Panics on the one event whose message matches, leaving every other emission alone.
    struct PanicOnMessage(&'static str);

    impl Subscriber for PanicOnMessage {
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

        fn event(&self, event: &Event<'_>) {
            struct Message(Option<String>);
            impl Visit for Message {
                fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
                    if field.name() == "message" {
                        self.0 = Some(format!("{value:?}"));
                    }
                }
            }
            let mut message = Message(None);
            event.record(&mut message);
            assert!(
                message.0.as_deref() != Some(self.0),
                "injected tracing subscriber panic"
            );
        }

        fn enter(&self, _span: &Id) {}

        fn exit(&self, _span: &Id) {}
    }

    #[test]
    fn plan_panic_rolls_back_lifo_then_invalidates_and_resumes() {
        if !in_unwind_child("plan_panic_rolls_back_lifo_then_invalidates_and_resumes") {
            return;
        }
        let invalidated = BlenderSession::install_process_runtime_for_test();
        let order = Order::default();
        let (unwind, log) = test_tracing::with_capture(|| {
            panic::catch_unwind(AssertUnwindSafe(|| {
                run("panicking plan", |runner| -> Result<()> {
                    runner.step(|| Ok(()))?;
                    runner.register_rollback(record(&order, "first"));
                    runner.step(|| Ok(()))?;
                    runner.register_rollback(record(&order, "second"));
                    panic!("plan panicked after two steps");
                })
            }))
        });

        let payload = unwind.expect_err("the plan panic must propagate");
        assert_eq!(*order.borrow(), ["second", "first"]);
        assert_eq!(
            panic_message(payload.as_ref()),
            "plan panicked after two steps"
        );
        assert!(
            invalidated(),
            "an unwound plan must terminally invalidate the runtime"
        );
        assert_eq!(
            log.event_messages(),
            [
                "mutation rollback started",
                "mutation rollback completed",
                "blender session invalidated",
            ]
        );
        let started = log.events_named("mutation rollback started")[0];
        assert_eq!(started.field("primary_category"), Some("panic"));
        assert_eq!(started.field("rollback_action_count"), Some("2"));
    }

    #[test]
    fn inverse_panic_still_runs_the_next_inverse_then_resumes() {
        if !in_unwind_child("inverse_panic_still_runs_the_next_inverse_then_resumes") {
            return;
        }
        let invalidated = BlenderSession::install_process_runtime_for_test();
        let returned = run("failing inverse", |runner| -> Result<()> {
            runner.register_rollback(|| Err(BlError::ValueError("inverse failed".to_owned())));
            Err(BlError::ValueError("plan failed".to_owned()))
        });
        assert!(
            matches!(returned, Err(BlError::PrimaryAndCleanup { .. })),
            "rollback failure returns both errors"
        );
        assert!(
            !invalidated(),
            "a returned rollback failure keeps its paired error and the runtime"
        );

        let order = Order::default();
        let (unwind, log) = test_tracing::with_capture(|| {
            panic::catch_unwind(AssertUnwindSafe(|| {
                run("panicking inverse", |runner| -> Result<()> {
                    runner.register_rollback(record(&order, "first"));
                    let panicking = Rc::clone(&order);
                    runner.register_rollback(move || -> Result<()> {
                        panicking.borrow_mut().push("second");
                        panic!("inverse panicked");
                    });
                    Err(BlError::ValueError("plan failed".to_owned()))
                })
            }))
        });

        let payload = unwind.expect_err("the inverse panic must propagate");
        assert_eq!(*order.borrow(), ["second", "first"]);
        assert_eq!(panic_message(payload.as_ref()), "inverse panicked");
        assert!(
            invalidated(),
            "a panicking inverse must terminally invalidate the runtime"
        );
        // The panic is an uncertain cleanup: reported like a failed inverse, and the runtime is
        // invalidated only after every remaining inverse ran.
        assert_eq!(
            log.event_messages(),
            [
                "mutation rollback started",
                "rollback action failed",
                "mutation rollback completed",
                "blender session invalidated",
            ]
        );
        let failure = log.events_named("rollback action failed")[0];
        assert_eq!(failure.field("rollback_action_index"), Some("0"));
        assert_eq!(failure.field("cleanup_category"), Some("dependency"));
        assert_eq!(
            log.events_named("mutation rollback completed")[0].field("failed_rollback_count"),
            Some("1")
        );
    }

    #[test]
    fn panicking_rollback_subscriber_still_runs_every_inverse() {
        if !in_unwind_child("panicking_rollback_subscriber_still_runs_every_inverse") {
            return;
        }
        let invalidated = BlenderSession::install_process_runtime_for_test();
        let order = Order::default();
        let unwind = subscriber::with_default(PanicOnMessage("mutation rollback started"), || {
            panic::catch_unwind(AssertUnwindSafe(|| {
                run("traced rollback", |runner| -> Result<()> {
                    runner.register_rollback(record(&order, "first"));
                    runner.register_rollback(record(&order, "second"));
                    Err(BlError::ValueError("plan failed".to_owned()))
                })
            }))
        });

        let payload = unwind.expect_err("the subscriber panic must propagate");
        assert_eq!(*order.borrow(), ["second", "first"]);
        assert_eq!(
            panic_message(payload.as_ref()),
            "injected tracing subscriber panic"
        );
        assert!(
            invalidated(),
            "an unwind out of rollback must terminally invalidate the runtime"
        );
    }

    type Observed = Rc<RefCell<Vec<(&'static str, bool)>>>;

    /// Records an inverse together with whether the runtime was already invalidated when it ran.
    fn observe(
        observed: &Observed,
        invalidated: &Rc<dyn Fn() -> bool>,
        name: &'static str,
    ) -> impl FnOnce() -> Result<()> + 'static {
        let observed = Rc::clone(observed);
        let invalidated = Rc::clone(invalidated);
        move || {
            observed.borrow_mut().push((name, invalidated()));
            Ok(())
        }
    }

    #[test]
    fn nested_plan_panic_invalidates_only_after_the_outer_rollback() {
        if !in_unwind_child("nested_plan_panic_invalidates_only_after_the_outer_rollback") {
            return;
        }
        let invalidated: Rc<dyn Fn() -> bool> =
            Rc::new(BlenderSession::install_process_runtime_for_test());
        let observed = Observed::default();
        let unwind = panic::catch_unwind(AssertUnwindSafe(|| {
            run("outer plan", |outer| -> Result<()> {
                outer.register_rollback(observe(&observed, &invalidated, "outer"));
                run("inner plan", |inner| -> Result<()> {
                    inner.register_rollback(observe(&observed, &invalidated, "inner"));
                    panic!("inner plan panicked");
                })
            })
        }));

        let payload = unwind.expect_err("the nested plan panic must propagate");
        assert_eq!(panic_message(payload.as_ref()), "inner plan panicked");
        assert_eq!(
            *observed.borrow(),
            [("inner", false), ("outer", false)],
            "every inverse, including the enclosing plan's, runs before invalidation"
        );
        assert!(invalidated(), "the outermost run must invalidate on exit");
    }

    #[test]
    fn panic_in_a_nested_inverse_plan_keeps_the_outer_loop_live() {
        if !in_unwind_child("panic_in_a_nested_inverse_plan_keeps_the_outer_loop_live") {
            return;
        }
        let invalidated: Rc<dyn Fn() -> bool> =
            Rc::new(BlenderSession::install_process_runtime_for_test());
        let observed = Observed::default();
        let unwind = panic::catch_unwind(AssertUnwindSafe(|| {
            run("outer plan", |outer| -> Result<()> {
                outer.register_rollback(observe(&observed, &invalidated, "first"));
                let inner_inverse = observe(&observed, &invalidated, "inner");
                outer.register_rollback(move || {
                    run("inverse plan", move |inner| -> Result<()> {
                        inner.register_rollback(inner_inverse);
                        panic!("inverse plan panicked");
                    })
                });
                Err(BlError::ValueError("outer plan failed".to_owned()))
            })
        }));

        let payload = unwind.expect_err("the nested inverse panic must propagate");
        assert_eq!(panic_message(payload.as_ref()), "inverse plan panicked");
        assert_eq!(
            *observed.borrow(),
            [("inner", false), ("first", false)],
            "a nested inverse plan must not invalidate in the middle of the outer loop"
        );
        assert!(invalidated(), "the outermost run must invalidate on exit");
    }

    #[test]
    fn invalidated_runtime_stops_later_rollback_actions_and_reports_partial_state() {
        const CHILD: &str = "BLR_TRANSACTION_POISON_ROLLBACK_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "utils::transaction::tests::invalidated_runtime_stops_later_rollback_actions_and_reports_partial_state",
                CHILD,
                "1",
            );
            return;
        }

        let invalidated = BlenderSession::install_process_runtime_for_test();
        let later_inverse_calls = Cell::new(0);
        let result = run("poisoned rollback", |runner| {
            runner.step(|| Ok(()))?;
            let later_inverse_calls = &later_inverse_calls;
            runner.register_rollback(move || {
                later_inverse_calls.set(later_inverse_calls.get() + 1);
                Ok(())
            });
            runner.register_rollback(|| {
                BlenderSession::invalidate_after_unwind();
                Ok(())
            });
            Err::<(), _>(BlError::ValueError("primary plan failure".to_owned()))
        });

        assert_eq!(later_inverse_calls.get(), 0);
        assert!(invalidated(), "poisoned rollback invalidates the runtime");
        let Err(BlError::PrimaryAndCleanup { primary, cleanup }) = result else {
            panic!("skipped rollback must retain primary and cleanup errors: {result:?}");
        };
        let BlError::PartialMutation {
            operation,
            completed_steps,
            source,
        } = *primary
        else {
            panic!("an incomplete rollback must report partial mutation");
        };
        assert_eq!(operation, "poisoned rollback");
        assert_eq!(completed_steps, 1);
        assert!(
            matches!(
                *source,
                BlError::ValueError(message) if message == "primary plan failure"
            ),
            "partial mutation retains the primary plan error"
        );
        assert!(
            cleanup
                .to_string()
                .contains("rollback skipped 1 remaining action"),
            "cleanup reports the skipped rollback action"
        );
    }

    /// Builds the recording zone with reversible steps: the pairing fails, so both registered
    /// inverses run in LIFO order and `fail_rollbacks` decides which of them fail.
    fn reversible_recording_zone(fail_rollbacks: &[&'static str]) -> (Result<()>, RecordingGraph) {
        let graph = Rc::new(RefCell::new(RecordingGraph {
            fail_step: Some(2),
            fail_rollbacks: fail_rollbacks.to_vec(),
            ..RecordingGraph::default()
        }));
        let result = run("reversible zone", |runner| {
            runner.step(|| graph.borrow_mut().apply_node("input"))?;
            let graph_for_rollback = Rc::clone(&graph);
            runner
                .register_rollback(move || graph_for_rollback.borrow_mut().rollback_node("input"));
            runner.step(|| graph.borrow_mut().apply_node("output"))?;
            let graph_for_rollback = Rc::clone(&graph);
            runner
                .register_rollback(move || graph_for_rollback.borrow_mut().rollback_node("output"));
            runner.step(|| graph.borrow_mut().apply_pair())?;
            Ok(())
        });
        let graph = Rc::try_unwrap(graph)
            .expect("the plan released every graph handle")
            .into_inner();
        (result, graph)
    }

    #[test]
    fn failed_reversible_inverse_wraps_the_primary_as_partial_mutation() {
        let (result, graph) = reversible_recording_zone(&["input"]);

        assert_eq!(graph.rollback_order, ["output", "input"]);
        assert_eq!(graph.nodes, ["input"], "the failed inverse left its node");
        let Err(BlError::PrimaryAndCleanup { primary, cleanup }) = result else {
            panic!("a failed inverse must keep both errors: {result:?}");
        };
        assert!(
            matches!(
                &*primary,
                BlError::PartialMutation {
                    operation: "reversible zone",
                    completed_steps: 2,
                    source,
                } if matches!(&**source, BlError::ValueError(message) if message == "step pair failed")
            ),
            "half-restored state must be reported as a partial mutation: {primary:?}"
        );
        assert_eq!(primary.kind(), BlErrorKind::PartialMutation);
        assert!(
            matches!(&*cleanup, BlError::ValueError(message) if message == "rollback input failed"),
            "cleanup retains the failed inverse error"
        );
    }

    #[test]
    fn every_failed_reversible_inverse_is_retained_behind_one_partial_primary() {
        let (result, graph) = reversible_recording_zone(&["input", "output"]);

        assert_eq!(graph.rollback_order, ["output", "input"]);
        assert_eq!(graph.nodes, ["input", "output"]);
        let error = result.expect_err("the pairing failure must be returned");
        let mut messages = Vec::new();
        diagnostic_messages(&error, &mut messages);
        assert_eq!(messages.len(), 3, "{messages:?}");
        assert!(
            messages[0].starts_with("reversible zone failed after 2 completed mutation step(s)"),
            "partial mutation diagnostic reports completed steps"
        );
        assert!(
            messages[1].contains("rollback output failed"),
            "diagnostics retain the output rollback error"
        );
        assert!(
            messages[2].contains("rollback input failed"),
            "diagnostics retain the input rollback error"
        );
    }

    #[test]
    fn fully_restored_reversible_plan_keeps_its_primary_error() {
        let (result, graph) = reversible_recording_zone(&[]);

        assert_eq!(graph.rollback_order, ["output", "input"]);
        assert_eq!(graph.nodes, [] as [&str; 0]);
        assert!(
            matches!(&result, Err(BlError::ValueError(message)) if message == "step pair failed"),
            "an exact rollback is not a partial mutation: {result:?}"
        );
    }

    #[test]
    fn document_change_in_a_plan_step_skips_every_inverse_and_invalidates() {
        if !in_unwind_child("document_change_in_a_plan_step_skips_every_inverse_and_invalidates") {
            return;
        }
        let invalidated = BlenderSession::install_process_runtime_for_test();
        let epoch_before = runtime::current_document_epoch().expect("a ready document");
        let calls = Cell::new(0);
        let (result, log) = test_tracing::with_capture(|| {
            run("replaced document", |runner| {
                runner.step(|| Ok(()))?;
                let calls = &calls;
                runner.register_rollback(move || {
                    calls.set(calls.get() + 1);
                    Ok(())
                });
                // A user handler loads a file while the step's operator runs.
                runner.step(|| {
                    BlenderSession::load_external_document_for_test();
                    Ok(())
                })?;
                Err::<(), _>(BlError::ValueError("plan failed after a load".to_owned()))
            })
        });

        assert_ne!(
            runtime::current_document_epoch().ok(),
            Some(epoch_before),
            "the fake load must move the document epoch"
        );
        assert_eq!(
            calls.get(),
            0,
            "no inverse may write through handles from the replaced document"
        );
        let Err(BlError::PrimaryAndCleanup { primary, cleanup }) = result else {
            panic!("a skipped rollback must retain primary and cleanup errors: {result:?}");
        };
        assert!(
            matches!(
                &*primary,
                BlError::PartialMutation {
                    operation: "replaced document",
                    completed_steps: 2,
                    source,
                } if matches!(&**source, BlError::ValueError(message) if message == "plan failed after a load")
            ),
            "{primary:?}"
        );
        assert!(
            cleanup.to_string().contains(
                "rollback skipped 1 remaining action(s) because the Blender document changed"
            ),
            "{cleanup}"
        );
        assert!(
            invalidated(),
            "a skipped rollback leaves uncertain state, so the runtime must be invalidated"
        );
        assert_eq!(
            log.event_messages(),
            [
                "mutation rollback started",
                "rollback actions skipped because the Blender document changed",
                "mutation rollback completed",
                "blender session invalidated",
            ]
        );
        let skipped =
            log.events_named("rollback actions skipped because the Blender document changed")[0];
        assert_eq!(skipped.level, tracing::Level::WARN);
        assert_eq!(
            skipped.field_keys(),
            [
                "operation",
                "rollback_action_index",
                "skipped_rollback_action_count",
                "cleanup_category",
            ]
        );
        assert_eq!(skipped.field("rollback_action_index"), Some("0"));
        assert_eq!(skipped.field("skipped_rollback_action_count"), Some("1"));
    }

    #[test]
    fn document_change_in_an_inverse_skips_the_remaining_inverses() {
        if !in_unwind_child("document_change_in_an_inverse_skips_the_remaining_inverses") {
            return;
        }
        let invalidated: Rc<dyn Fn() -> bool> =
            Rc::new(BlenderSession::install_process_runtime_for_test());
        let observed = Observed::default();
        let result = run("reloading inverse", |runner| {
            runner.register_rollback(observe(&observed, &invalidated, "first"));
            runner.register_rollback(observe(&observed, &invalidated, "second"));
            let loading = observe(&observed, &invalidated, "loading");
            runner.register_rollback(move || {
                BlenderSession::load_external_document_for_test();
                loading()
            });
            Err::<(), _>(BlError::ValueError("plan failed".to_owned()))
        });

        assert_eq!(
            *observed.borrow(),
            [("loading", false)],
            "only the inverse that ran before the load may run"
        );
        let Err(BlError::PrimaryAndCleanup { primary, cleanup }) = result else {
            panic!("a skipped rollback must retain primary and cleanup errors: {result:?}");
        };
        assert!(
            matches!(
                *primary,
                BlError::PartialMutation {
                    operation: "reloading inverse",
                    completed_steps: 0,
                    ..
                }
            ),
            "document change makes rollback a partial mutation"
        );
        assert!(
            cleanup.to_string().contains(
                "rollback skipped 2 remaining action(s) because the Blender document changed"
            ),
            "{cleanup}"
        );
        assert!(invalidated(), "the outermost run must invalidate on exit");
    }

    #[test]
    fn unchanged_document_runs_every_inverse_and_keeps_the_runtime() {
        if !in_unwind_child("unchanged_document_runs_every_inverse_and_keeps_the_runtime") {
            return;
        }
        let invalidated = BlenderSession::install_process_runtime_for_test();
        let order = Order::default();
        let result = run("same document", |runner| {
            runner.register_rollback(record(&order, "first"));
            runner.register_rollback(record(&order, "second"));
            Err::<(), _>(BlError::ValueError("plan failed".to_owned()))
        });

        assert_eq!(*order.borrow(), ["second", "first"]);
        assert!(
            matches!(result, Err(BlError::ValueError(_))),
            "exact rollback preserves the primary error"
        );
        assert!(!invalidated(), "an exact rollback keeps the runtime live");
    }

    #[test]
    fn rollback_without_initialized_runtime_still_runs_inverses() {
        const CHILD: &str = "BLR_TRANSACTION_NO_RUNTIME_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "utils::transaction::tests::rollback_without_initialized_runtime_still_runs_inverses",
                CHILD,
                "1",
            );
            return;
        }

        runtime::ensure_live_if_initialized().expect("no runtime permits Rust rollback");
        let calls = Cell::new(0);
        let result = run("runtime-free rollback", |runner| {
            let calls = &calls;
            runner.register_rollback(move || {
                calls.set(calls.get() + 1);
                Ok(())
            });
            Err::<(), _>(BlError::ValueError("plan failed".to_owned()))
        });

        assert!(
            matches!(result, Err(BlError::ValueError(_))),
            "runtime-free rollback preserves the primary error"
        );
        assert_eq!(calls.get(), 1);
    }
}
