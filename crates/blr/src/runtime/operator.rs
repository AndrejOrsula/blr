//! Dynamic `bpy.ops` dispatch behind [`crate::runtime::BlenderOperatorExecutor`] and the crate's
//! typed operator wrappers.
//!
//! # Security
//!
//! This dispatch layer is not a policy filter. It resolves and calls any `bpy.ops.<module>.<op>`
//! named by the caller with arbitrary keyword arguments, including operators that read or write
//! files, run scripts, change preferences, install add-ons or quit Blender. Its checks cover
//! runtime liveness, cache health and status parsing only. Code that builds requests from untrusted
//! input (a wire protocol, a browser page, a recipe file) must validate them against its own
//! allowlist of operators and argument values before they reach this module.
use crate::domain::execution::{OperatorExecutionError, OperatorResult};
use crate::domain::{OperatorOutcome, OperatorOutcomeError, OperatorOutcomePolicy, OperatorStatus};
use crate::foundation::error::BlError;
use crate::foundation::result::Result;
use crate::runtime;
use pyo3::intern;
use pyo3::prelude::{Bound, PyAny, Python};
use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods, PySet};
use std::fmt::{Debug, Formatter};
use std::path::Path;
use std::{fmt, result};

struct TracingStatuses<'statuses>(&'statuses [OperatorStatus]);

impl Debug for TracingStatuses<'_> {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter
            .debug_list()
            .entries(self.0.iter().map(|status| match status {
                OperatorStatus::Unknown(_) => "<unknown>",
                known => known.as_str(),
            }))
            .finish()
    }
}

fn log_operator_adapter_failure(error: &OperatorExecutionError) {
    tracing::warn!(
        status = "error",
        category = error.tracing_category(),
        "bpy operator failed"
    );
}

fn log_malformed_operator_status(_error: &OperatorOutcomeError) {
    tracing::warn!(
        status = "error",
        category = "outcome",
        "bpy operator returned malformed status"
    );
}

fn log_rejected_operator_status(statuses: &[OperatorStatus]) {
    tracing::warn!(
        statuses = ?TracingStatuses(statuses),
        status = "error",
        category = "outcome",
        "bpy operator status rejected"
    );
}

/// Converts a filesystem path into the `str` a Blender operator's `filepath` argument requires.
///
/// Blender operator properties reject Python path-like objects — passing a `Path` straight
/// through pyo3 yields a `PosixPath`, which the operator rejects with
/// `"filepath expected a string type, not PosixPath"` — so the path must be handed over as a
/// plain `str`. Errors if the path is not valid UTF-8 (consistent with this crate's other
/// path handling).
pub(crate) fn filepath_arg(path: &Path) -> Result<&str> {
    path.to_str().ok_or_else(|| {
        BlError::ValueError(format!("Filepath is not valid UTF-8: '{}'", path.display()))
    })
}

/// Calls a Blender operator `bpy.ops.<module>.<op>(**kwargs)` via dynamic attribute access.
///
/// The generated surface omits operators. Going through `getattr` and a keyword dictionary keeps
/// sparse/builder-style calls possible and lets Python fill defaults for omitted fields.
pub(crate) fn ops_call<'py>(
    py: Python<'py>,
    module: &str,
    op: &str,
    kwargs: &Bound<'py, PyDict>,
) -> Result<OperatorOutcome> {
    ops_call_neutral(py, module, op, kwargs).map_err(BlError::from)
}

/// Calls a Blender operator while keeping adapter and typed outcome failures wire-neutral.
///
/// Any `module`/`op` pair and any `kwargs` are dispatched; see the module-level security note.
pub(crate) fn ops_call_neutral<'py>(
    py: Python<'py>,
    module: &str,
    op: &str,
    kwargs: &Bound<'py, PyDict>,
) -> OperatorResult<OperatorOutcome> {
    let span = tracing::debug_span!(
        "blr.bpy.operator",
        bpy_module = module,
        bpy_operator = op,
        keyword_count = kwargs.len(),
    );
    let _entered = span.enter();

    // Check terminal state and cache health without invalidating reservations. A missing operator
    // is a proven preflight rejection and must leave those reservations untouched.
    runtime::ensure_live_if_initialized().map_err(OperatorExecutionError::preflight_adapter)?;
    runtime::ensure_evaluated_mesh_registry_healthy()
        .map_err(OperatorExecutionError::preflight_adapter)?;

    // Resolve before announcing dispatch. Attribute lookup does not enter the operator body, so
    // its failures are safe to return as ordinary preflight errors.
    let function = match resolve_operator(py, module, op) {
        Ok(function) => function,
        Err(error) => {
            log_operator_adapter_failure(&error);
            return Err(error);
        }
    };

    tracing::debug!("dispatching bpy operator");
    let result = match call_resolved_operator(&function, kwargs) {
        Ok(result) => result,
        Err(error) => {
            log_operator_adapter_failure(&error);
            return Err(error);
        }
    };

    let outcome = match parse_operator_outcome(&result) {
        Ok(outcome) => outcome,
        Err(error) => {
            log_malformed_operator_status(&error);
            return Err(OperatorExecutionError::Outcome(error));
        }
    };
    tracing::debug!(
        statuses = ?TracingStatuses(outcome.statuses()),
        "bpy operator returned parsed status"
    );

    if let Err(error) = outcome.enforce(OperatorOutcomePolicy::FinishedOnly) {
        log_rejected_operator_status(outcome.statuses());
        return Err(OperatorExecutionError::Outcome(error));
    }

    tracing::debug!(
        statuses = ?TracingStatuses(outcome.statuses()),
        "bpy operator completed"
    );
    Ok(outcome)
}

pub(crate) fn call_resolved_operator<'py>(
    function: &Bound<'py, PyAny>,
    kwargs: &Bound<'py, PyDict>,
) -> OperatorResult<Bound<'py, PyAny>> {
    // A resolved call is about to cross the invocation boundary. Fence it so reentrant operator
    // callbacks cannot observe evaluated-mesh reservations whose dependency-graph stability is no
    // longer guaranteed, and so a reservation such a callback creates is poisoned on return. This
    // also covers calls that raise before returning a status.
    runtime::fenced(|| function.call((), Some(kwargs)))
        .map_err(OperatorExecutionError::dispatched_adapter)
}

pub(crate) fn resolve_operator<'py>(
    py: Python<'py>,
    module: &str,
    op: &str,
) -> OperatorResult<Bound<'py, PyAny>> {
    py.import(intern!(py, "bpy"))
        .map_err(OperatorExecutionError::preflight_adapter)?
        .getattr(intern!(py, "ops"))
        .map_err(OperatorExecutionError::preflight_adapter)?
        .getattr(module)
        .map_err(OperatorExecutionError::preflight_adapter)?
        .getattr(op)
        .map_err(OperatorExecutionError::preflight_adapter)
}

pub(crate) fn parse_operator_outcome(
    value: &Bound<'_, PyAny>,
) -> result::Result<OperatorOutcome, OperatorOutcomeError> {
    use pyo3::types::PySetMethods;

    let status_set =
        value
            .cast::<PySet>()
            .map_err(|_| OperatorOutcomeError::MalformedStatusSet {
                reason: "expected a Python set of string statuses".to_owned(),
            })?;
    let statuses = status_set
        .iter()
        .map(|status| {
            status
                .extract::<String>()
                .map_err(|_| OperatorOutcomeError::MalformedStatusSet {
                    reason: "every status must be a string".to_owned(),
                })
        })
        .collect::<result::Result<Vec<_>, _>>()?;

    OperatorOutcome::from_statuses(statuses)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(blr_perf_probe)]
    use crate::bpy::perf_probe;
    use crate::types::objects::mesh_geometry::EvaluatedMeshReservation;
    use crate::utils::{test_child, test_tracing};
    use pyo3::prelude::{PyModule, PyResult};
    use std::ffi::CString;
    use std::{env, thread};

    /// Restores this process's `sys.modules['bpy']` binding when dropped.
    ///
    /// Same-process fixtures install a fake `bpy` and then do fallible work; restoring through
    /// this guard keeps an early `?` return or a failed assertion from leaking the fake into later
    /// tests in the same binary. Callers hold `python_test_lock` for the guard's whole lifetime.
    struct FakeBpyGuard<'py> {
        modules: Bound<'py, PyDict>,
        previous: Option<Bound<'py, PyAny>>,
    }

    impl<'py> FakeBpyGuard<'py> {
        fn install(py: Python<'py>, fake_bpy: &Bound<'py, PyAny>) -> Result<Self> {
            let modules = py
                .import("sys")?
                .getattr("modules")?
                .cast_into::<PyDict>()
                .map_err(|_| BlError::TypeError("sys.modules was not a dict".to_owned()))?;
            let previous = modules.get_item("bpy")?;
            // Arm the guard before installing, so a failed installation still restores.
            let guard = Self { modules, previous };
            guard.modules.set_item("bpy", fake_bpy)?;
            Ok(guard)
        }

        fn restore(&mut self) -> PyResult<()> {
            match self.previous.take() {
                Some(previous) => self.modules.set_item("bpy", previous),
                None if self.modules.contains("bpy")? => self.modules.del_item("bpy"),
                None => Ok(()),
            }
        }
    }

    impl Drop for FakeBpyGuard<'_> {
        fn drop(&mut self) {
            // A second panic while unwinding would abort the binary and hide the first failure.
            if let Err(error) = self.restore()
                && !thread::panicking()
            {
                panic!("failed to restore sys.modules['bpy']: {error}");
            }
        }
    }

    #[test]
    fn fake_bpy_guard_restores_the_previous_binding_after_early_errors_and_unwinds() {
        // Serialize with every other host test that swaps interpreter-global fakes.
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let modules = py
                .import("sys")?
                .getattr("modules")?
                .cast_into::<PyDict>()
                .map_err(|_| BlError::TypeError("sys.modules was not a dict".to_owned()))?;
            let original = modules.get_item("bpy")?;
            let previous = PyModule::new(py, "previous_bpy")?.into_any();
            let fake = PyModule::new(py, "fake_bpy")?.into_any();
            let bound_to = |expected: &Bound<'_, PyAny>| -> Result<bool> {
                Ok(modules
                    .get_item("bpy")?
                    .is_some_and(|module| module.is(expected)))
            };
            let fails_after_install = || -> Result<()> {
                let _fake_bpy = FakeBpyGuard::install(py, &fake)?;
                assert!(bound_to(&fake)?, "the fake must be installed");
                py.run(c"raise RuntimeError('fixture step failed')", None, None)?;
                Ok(())
            };

            let outer = FakeBpyGuard::install(py, &previous)?;
            assert!(
                fails_after_install().is_err(),
                "fake installation failure must propagate"
            );
            assert!(
                bound_to(&previous)?,
                "an early error must restore the binding"
            );
            let worker_fake = fake.clone().unbind();
            let panic = py.detach(move || {
                thread::spawn(move || {
                    Python::attach(|worker_py| {
                        let fake = worker_fake.bind(worker_py);
                        let _fake_bpy =
                            FakeBpyGuard::install(worker_py, fake).expect("install the fake");
                        panic!("fixture assertion failed");
                    });
                })
                .join()
                .expect_err("the worker must report the injected fixture panic")
            });
            let panic_message = panic
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| panic.downcast_ref::<String>().map(String::as_str));
            assert_eq!(panic_message, Some("fixture assertion failed"));

            assert!(
                bound_to(&previous)?,
                "worker unwind must restore the exact prior bpy object"
            );

            modules.del_item("bpy")?;
            assert!(
                fails_after_install().is_err(),
                "fake installation failure must propagate after removal"
            );
            assert!(
                modules.get_item("bpy")?.is_none(),
                "an absent binding must stay absent"
            );

            drop(outer);
            match &original {
                Some(original) => {
                    assert!(bound_to(original)?, "outer guard must restore original bpy");
                }
                None => assert!(
                    modules.get_item("bpy")?.is_none(),
                    "outer guard must preserve absent bpy binding"
                ),
            }
            Ok(())
        })
        .expect("fake bpy guard test must initialize Python");
    }

    #[test]
    fn ops_call_enforces_fake_bpy_status_sets() {
        // Serialize with every other host test that swaps interpreter-global fakes.
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        let (finished, cancelled, malformed) = Python::attach(|py| -> Result<_> {
            let globals = PyDict::new(py);
            let code = CString::new(
                "import types\n\
fake_bpy = types.SimpleNamespace()\n\
fake_bpy.ops = types.SimpleNamespace()\n\
fake_bpy.ops.test = types.SimpleNamespace()\n\
fake_bpy.ops.test.finished = lambda **kwargs: {'FINISHED'}\n\
fake_bpy.ops.test.cancelled = lambda **kwargs: {'CANCELLED'}\n\
fake_bpy.ops.test.malformed = lambda **kwargs: []\n\
fake_bpy.ops.test.unknown = lambda **kwargs: {'/private/users/alice/unknown-status.blend'}\n\
def failed(**kwargs): raise RuntimeError('/private/users/alice/operator.blend')\n\
fake_bpy.ops.test.failed = failed\n",
            )
            .expect("test Python source has no interior NUL");
            py.run(code.as_c_str(), Some(&globals), None)?;
            let fake_bpy = globals
                .get_item("fake_bpy")?
                .ok_or_else(|| BlError::ValueError("fake bpy module was not created".to_owned()))?;
            let _fake_bpy = FakeBpyGuard::install(py, &fake_bpy)?;

            let kwargs = PyDict::new(py);
            let finished = ops_call(py, "test", "finished", &kwargs)
                .map(|outcome| outcome.is_finished())
                .map_err(|error| error.to_string());
            let cancelled = ops_call(py, "test", "cancelled", &kwargs)
                .map(|_| ())
                .map_err(|error| error.to_string());
            let malformed = ops_call(py, "test", "malformed", &kwargs)
                .map(|_| ())
                .map_err(|error| error.to_string());

            Ok((finished, cancelled, malformed))
        })
        .expect("fake bpy status test must initialize Python");

        assert_eq!(finished, Ok(true));
        assert!(
            cancelled
                .expect_err("CANCELLED must be rejected")
                .contains("CANCELLED"),
            "cancelled status must be rejected"
        );
        assert!(
            malformed
                .expect_err("a non-set return must be rejected")
                .contains("expected a Python set"),
            "malformed status must be rejected"
        );
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one fake-bpy fixture drives every preflight and invoked failure phase in sequence"
    )]
    fn ops_call_distinguishes_preflight_from_invoked_failures() {
        const CHILD: &str = "BLR_BPY_OPERATOR_PHASE_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "runtime::operator::tests::ops_call_distinguishes_preflight_from_invoked_failures",
                CHILD,
                "1",
            );
            return;
        }

        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let globals = PyDict::new(py);
            let code = CString::new(concat!(
                "import types\n",
                "fake_bpy = types.SimpleNamespace()\n",
                "fake_bpy.ops = types.SimpleNamespace()\n",
                "fake_bpy.ops.test = types.SimpleNamespace()\n",
                "calls = {'raises': 0, 'malformed': 0, 'cancelled': 0}\n",
                "def raises(**kwargs):\n",
                "    calls['raises'] += 1\n",
                "    raise RuntimeError('dispatch failure')\n",
                "fake_bpy.ops.test.raises = raises\n",
                "def malformed(**kwargs):\n",
                "    calls['malformed'] += 1\n",
                "    return []\n",
                "fake_bpy.ops.test.malformed = malformed\n",
                "def cancelled(**kwargs):\n",
                "    calls['cancelled'] += 1\n",
                "    return {'CANCELLED'}\n",
                "fake_bpy.ops.test.cancelled = cancelled\n",
            ))
            .expect("test Python source has no interior NUL");
            py.run(code.as_c_str(), Some(&globals), None)?;
            let fake_bpy = globals
                .get_item("fake_bpy")?
                .ok_or_else(|| BlError::ValueError("fake bpy module was not created".to_owned()))?;
            let _fake_bpy = FakeBpyGuard::install(py, &fake_bpy)?;
            let kwargs = PyDict::new(py);
            let reservation =
                EvaluatedMeshReservation::reserve(
                    0x5107_0000_0000_0001,
                    0x5107_0001,
                    0x5107_0002,
                )?;

            // Missing operator lookup is proven preflight and cannot be a partial mutation.
            let lookup = ops_call(py, "test", "missing", &kwargs)
                .expect_err("missing operator must fail before dispatch");
            assert!(matches!(lookup, BlError::PyError(_)), "missing operator must fail during preflight");
            let still_reserved =
                EvaluatedMeshReservation::reserve(
                    0x5107_0000_0000_0001,
                    0x5107_0001,
                    0x5107_0002,
                );
            assert!(matches!(
                still_reserved,
                Err(BlError::ValueError(message))
                    if message.contains("outstanding mesh temporary")
            ), "preflight rejection must preserve the outstanding reservation");

            let calls = globals
                .get_item("calls")?
                .ok_or_else(|| BlError::ValueError("fake call stats were not created".to_owned()))?;
            // Once invocation is attempted, both an exception and an unparseable status are
            // uncertain and remain partial, with the native Python error preserved as a source.
            let dispatch = ops_call(py, "test", "raises", &kwargs)
                .expect_err("dispatch exception must fail");
            assert!(matches!(
                dispatch,
                BlError::PartialMutation {
                    operation: "Blender operator",
                    completed_steps: 0,
                    source,
                } if matches!(*source, BlError::PyError(_))
            ), "dispatch exception must report uncertain partial mutation");
            let poisoned =
                EvaluatedMeshReservation::reserve(
                    0x5107_0000_0000_0001,
                    0x5107_0001,
                    0x5107_0002,
                );
            assert!(matches!(
                poisoned,
                Err(BlError::ValueError(message))
                    if message.contains("invalidated by a dependency-graph change")
            ), "dependency graph change must poison the reservation");
            let malformed = ops_call(py, "test", "malformed", &kwargs)
                .expect_err("malformed status must fail");
            assert!(matches!(
                malformed,
                BlError::PartialMutation {
                    operation: "Blender operator",
                    completed_steps: 0,
                    source,
                } if matches!(source.as_ref(), BlError::OperatorOutcome(OperatorOutcomeError::MalformedStatusSet { .. }))
            ), "malformed status must report uncertain partial mutation");
            let cancelled = ops_call(py, "test", "cancelled", &kwargs)
                .expect_err("cancelled status must fail");
            assert!(matches!(
                cancelled,
                BlError::PartialMutation {
                    operation: "Blender operator",
                    completed_steps: 0,
                    source,
                } if matches!(source.as_ref(), BlError::OperatorOutcome(OperatorOutcomeError::Cancelled { statuses }) if statuses == &[OperatorStatus::Cancelled])
            ), "cancelled status must report uncertain partial mutation");

            assert_eq!(
                calls.get_item("raises")?.extract::<i32>()?,
                1
            );
            assert_eq!(
                calls.get_item("malformed")?.extract::<i32>()?,
                1
            );
            assert_eq!(
                calls.get_item("cancelled")?.extract::<i32>()?,
                1
            );

            drop(reservation);
            Ok(())
        })
        .expect("operator phase test must initialize Python");
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one tracing fixture checks each operator outcome's spans and events in turn"
    )]
    fn ops_call_emits_contract_spans_and_single_failure_events() {
        use tracing::Level;

        // Serialize with every other host test that swaps interpreter-global fakes.
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let globals = PyDict::new(py);
            let code = CString::new(
                "import types\n\
fake_bpy = types.SimpleNamespace()\n\
fake_bpy.ops = types.SimpleNamespace()\n\
fake_bpy.ops.test = types.SimpleNamespace()\n\
fake_bpy.ops.test.finished = lambda **kwargs: {'FINISHED'}\n\
fake_bpy.ops.test.cancelled = lambda **kwargs: {'CANCELLED'}\n\
fake_bpy.ops.test.malformed = lambda **kwargs: []\n\
fake_bpy.ops.test.unknown = lambda **kwargs: {'/private/users/alice/unknown-status.blend'}\n\
def failed(**kwargs): raise RuntimeError('/private/users/alice/operator.blend')\n\
fake_bpy.ops.test.failed = failed\n",
            )
            .expect("test Python source has no interior NUL");
            py.run(code.as_c_str(), Some(&globals), None)?;
            let fake_bpy = globals
                .get_item("fake_bpy")?
                .ok_or_else(|| BlError::ValueError("fake bpy module was not created".to_owned()))?;
            let _fake_bpy = FakeBpyGuard::install(py, &fake_bpy)?;

            let kwargs = PyDict::new(py);

            // Success: the dispatch span carries the pinned fields and no warning is emitted.
            let (result, log) =
                test_tracing::with_capture(|| ops_call(py, "test", "finished", &kwargs));
            result.expect("FINISHED must succeed");
            assert_eq!(log.spans.len(), 1);
            let span = &log.spans[0];
            assert_eq!(span.name, "blr.bpy.operator");
            assert_eq!(span.level, Level::DEBUG);
            assert_eq!(
                span.field_keys(),
                ["bpy_module", "bpy_operator", "keyword_count"]
            );
            assert_eq!(span.field("bpy_module"), Some("test"));
            assert_eq!(span.field("bpy_operator"), Some("finished"));
            assert_eq!(span.field("keyword_count"), Some("0"));
            assert_eq!(
                log.event_messages(),
                [
                    "dispatching bpy operator",
                    "bpy operator returned parsed status",
                    "bpy operator completed",
                ]
            );
            assert!(
                log.warn_events().is_empty(),
                "successful dispatch must not emit warnings"
            );
            for event in &log.events {
                assert_eq!(
                    event.span.as_deref(),
                    Some("blr.bpy.operator"),
                    "operator events must be emitted inside the operator span"
                );
            }

            // Adapter failure (missing operator): exactly one warning at this owning seam.
            let (result, log) =
                test_tracing::with_capture(|| ops_call(py, "test", "does_not_exist", &kwargs));
            drop(result.expect_err("a missing operator must fail"));
            let warns = log.warn_events();
            assert_eq!(warns.len(), 1, "one failure event at the owning seam");
            assert_eq!(warns[0].message, "bpy operator failed");
            assert_eq!(warns[0].field_keys(), ["status", "category"]);
            assert_eq!(warns[0].field("status"), Some("error"));
            assert_eq!(warns[0].field("category"), Some("adapter"));

            // A Python exception may include a private path; the caller keeps it while tracing
            // records only the adapter category.
            let secret_path = "/private/users/alice/operator.blend";
            let (result, log) =
                test_tracing::with_capture(|| ops_call(py, "test", "failed", &kwargs));
            let error = result.expect_err("the fake operator must fail");
            let rendered = error.to_string();
            assert!(rendered.contains(secret_path), "returned {error:?}");
            let warns = log.warn_events();
            assert_eq!(warns.len(), 1);
            assert_eq!(warns[0].field("category"), Some("adapter"));
            assert!(
                !format!("{log:?}").contains(secret_path),
                "trace output must redact private paths"
            );

            // Malformed status set: the parse failure owns its single warning.
            let (result, log) =
                test_tracing::with_capture(|| ops_call(py, "test", "malformed", &kwargs));
            let error = result.expect_err("a malformed status set must fail");
            let warns = log.warn_events();
            assert_eq!(warns.len(), 1);
            assert_eq!(warns[0].message, "bpy operator returned malformed status");
            assert_eq!(warns[0].field_keys(), ["status", "category"]);
            assert_eq!(warns[0].field("category"), Some("outcome"));
            assert!(
                error
                    .to_string()
                    .contains("expected a Python set of string statuses"),
                "malformed status error must retain its reason"
            );

            // Unknown operator statuses are preserved in the returned error and represented by
            // a bounded marker in both trace events.
            let secret_status = "/private/users/alice/unknown-status.blend";
            let (result, log) =
                test_tracing::with_capture(|| ops_call(py, "test", "unknown", &kwargs));
            let error = result.expect_err("unknown status must be rejected");
            assert!(
                error.to_string().contains(secret_status),
                "returned error must preserve unknown status"
            );
            assert!(
                !format!("{log:?}").contains(secret_status),
                "trace output must redact unknown status values"
            );
            assert_eq!(
                log.events_named("bpy operator returned parsed status")[0].field("statuses"),
                Some("[\"<unknown>\"]")
            );
            assert_eq!(
                log.events_named("bpy operator status rejected")[0].field("statuses"),
                Some("[\"<unknown>\"]")
            );

            // Policy rejection: statuses and error are reported together, once.
            let (result, log) =
                test_tracing::with_capture(|| ops_call(py, "test", "cancelled", &kwargs));
            drop(result.expect_err("CANCELLED must be rejected"));
            let warns = log.warn_events();
            assert_eq!(warns.len(), 1);
            assert_eq!(warns[0].message, "bpy operator status rejected");
            assert_eq!(warns[0].field_keys(), ["statuses", "status", "category"]);
            assert_eq!(warns[0].field("category"), Some("outcome"));
            assert_eq!(warns[0].field("statuses"), Some("[\"CANCELLED\"]"));
            Ok(())
        })
        .expect("ops_call tracing capture test must initialize Python");
    }

    #[cfg(blr_perf_probe)]
    fn install_perf05_fake_bpy(py: Python<'_>) -> Result<()> {
        let code = CString::new(concat!(
            "import sys, types\n",
            "fake_bpy = types.ModuleType('bpy')\n",
            "fake_bpy.app = types.SimpleNamespace()\n",
            "fake_bpy.app.version = (5, 3, 0)\n",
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
            "fake_bpy.ops.test = types.SimpleNamespace()\n",
            "fake_bpy.call_count = 0\n",
            "fake_bpy.last_kwargs = None\n",
            "def capture(**kwargs):\n",
            "    fake_bpy.call_count += 1\n",
            "    fake_bpy.last_kwargs = dict(kwargs)\n",
            "    return {'FINISHED'}\n",
            "def cancelled(**kwargs):\n",
            "    fake_bpy.last_kwargs = dict(kwargs)\n",
            "    return {'CANCELLED'}\n",
            "fake_bpy.ops.test.capture = capture\n",
            "fake_bpy.ops.test.cancelled = cancelled\n",
            "sys.modules['bpy'] = fake_bpy\n",
        ))
        .expect("PERF-05 fake bpy source has no interior NUL");
        py.run(code.as_c_str(), None, None)?;
        Ok(())
    }

    #[cfg(blr_perf_probe)]
    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one isolated child compares every decomposed seam against the executor"
    )]
    #[allow(
        clippy::float_cmp,
        reason = "the float argument round-trips unchanged through the kwargs adapter"
    )]
    fn perf05_decomposition_and_executor_preserve_domain_arguments() {
        use pyo3::types::PySetMethods;

        use crate::domain::{OperatorArguments, OperatorId, OperatorRequest, OperatorValue};
        use crate::runtime::{BlenderOperatorExecutor, BlenderSession, OperatorExecutor};
        use std::collections::HashSet;
        use std::path::PathBuf;

        const CHILD: &str = "BLR_BPY_PERF05_DECOMPOSITION_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "runtime::operator::tests::perf05_decomposition_and_executor_preserve_domain_arguments",
                CHILD,
                "1",
            );
            return;
        }

        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_perf05_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;

            let tokens = HashSet::from(["ALPHA".to_owned(), "BETA".to_owned()]);
            let arguments = OperatorArguments::new()
                .with("boolean", OperatorValue::Bool(true))
                .with("signed", OperatorValue::Signed(-7))
                .with("unsigned", OperatorValue::Unsigned(11))
                .with("float", OperatorValue::Float(2.5))
                .with("string", OperatorValue::String("value".to_owned()))
                .with("tokens", OperatorValue::StringSet(tokens))
                .with(
                    "filepath",
                    OperatorValue::Path(PathBuf::from("fixtures/é/perf05.blend")),
                );

            let kwargs = perf_probe::kwargs_only(access, &arguments)?;
            assert_eq!(kwargs.len(), arguments.len());
            assert!(
                kwargs
                    .get_item("boolean")?
                    .expect("kwargs must preserve the boolean argument")
                    .extract::<bool>()?,
                "kwargs must preserve the boolean argument"
            );
            assert_eq!(
                kwargs
                    .get_item("signed")?
                    .expect("kwargs must preserve the signed argument")
                    .extract::<i64>()?,
                -7
            );
            assert_eq!(
                kwargs
                    .get_item("unsigned")?
                    .expect("kwargs must preserve the unsigned argument")
                    .extract::<u64>()?,
                11
            );
            assert_eq!(
                kwargs
                    .get_item("float")?
                    .expect("kwargs must preserve the float argument")
                    .extract::<f64>()?,
                2.5
            );
            assert_eq!(
                kwargs
                    .get_item("string")?
                    .expect("kwargs must preserve the string argument")
                    .extract::<String>()?,
                "value"
            );
            let token_value = kwargs
                .get_item("tokens")?
                .expect("kwargs must preserve the token set argument");
            let tokens = token_value
                .cast::<PySet>()
                .map_err(|error| BlError::TypeError(error.to_string()))?;
            assert!(
                tokens.contains("ALPHA")?,
                "kwargs must preserve the ALPHA token"
            );
            assert!(
                tokens.contains("BETA")?,
                "kwargs must preserve the BETA token"
            );
            assert_eq!(
                kwargs
                    .get_item("filepath")?
                    .expect("kwargs must preserve the filepath argument")
                    .extract::<String>()?,
                "fixtures/é/perf05.blend"
            );

            let resolved = perf_probe::resolve_only(access, "test", "capture")?;
            assert_eq!(
                resolved.getattr("__name__")?.extract::<String>()?,
                "capture"
            );
            let returned = perf_probe::call_resolved(access, &resolved, &kwargs)?;
            let outcome = perf_probe::outcome_only(access, &returned)?;
            assert!(
                outcome.is_finished(),
                "decomposed operator outcome must finish"
            );

            let request =
                OperatorRequest::new(OperatorId::new("test", "capture"), arguments.clone());
            let executor_outcome = BlenderOperatorExecutor::new(access).execute(&request)?;
            assert!(
                executor_outcome.is_finished(),
                "executor operator outcome must finish"
            );

            let bpy = py.import("bpy")?;
            assert_eq!(bpy.getattr("call_count")?.extract::<u32>()?, 2);
            let last_kwargs_value = bpy.getattr("last_kwargs")?;
            let last_kwargs = last_kwargs_value
                .cast::<PyDict>()
                .map_err(|error| BlError::TypeError(error.to_string()))?;
            assert_eq!(last_kwargs.len(), arguments.len());
            assert!(
                last_kwargs
                    .get_item("boolean")?
                    .expect("executor kwargs must preserve the boolean argument")
                    .extract::<bool>()?,
                "executor kwargs must preserve the boolean argument"
            );
            assert_eq!(
                last_kwargs
                    .get_item("signed")?
                    .expect("executor kwargs must preserve the signed argument")
                    .extract::<i64>()?,
                -7
            );
            assert_eq!(
                last_kwargs
                    .get_item("unsigned")?
                    .expect("executor kwargs must preserve the unsigned argument")
                    .extract::<u64>()?,
                11
            );
            assert_eq!(
                last_kwargs
                    .get_item("float")?
                    .expect("executor kwargs must preserve the float argument")
                    .extract::<f64>()?,
                2.5
            );
            assert_eq!(
                last_kwargs
                    .get_item("string")?
                    .expect("executor kwargs must preserve the string argument")
                    .extract::<String>()?,
                "value"
            );
            let last_tokens_value = last_kwargs
                .get_item("tokens")?
                .expect("executor kwargs must preserve the token set argument");
            let last_tokens = last_tokens_value
                .cast::<PySet>()
                .map_err(|error| BlError::TypeError(error.to_string()))?;
            assert!(
                last_tokens.contains("ALPHA")?,
                "executor kwargs must preserve the ALPHA token"
            );
            assert!(
                last_tokens.contains("BETA")?,
                "executor kwargs must preserve the BETA token"
            );
            assert_eq!(
                last_kwargs
                    .get_item("filepath")?
                    .expect("executor kwargs must preserve the filepath argument")
                    .extract::<String>()?,
                "fixtures/é/perf05.blend"
            );

            let cancelled = perf_probe::resolve_only(access, "test", "cancelled")?;
            let cancelled_result = perf_probe::call_resolved(access, &cancelled, &kwargs)?;
            let cancelled_outcome = perf_probe::outcome_only(access, &cancelled_result);
            assert!(
                matches!(
                    cancelled_outcome,
                    Err(OperatorExecutionError::Outcome(
                        OperatorOutcomeError::Cancelled { .. }
                    ))
                ),
                "cancelled executor outcome must remain a cancellation error"
            );
            Ok(())
        })
        .expect("PERF-05 fake bpy decomposition test must complete");
    }

    #[test]
    #[ignore = "requires a live Blender bpy runtime; run one test per process"]
    fn live_bpy_cancelled_operator_is_not_completion() {
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let bpy = py.import("bpy")?;
            let globals = PyDict::new(py);
            globals.set_item("bpy", &bpy)?;
            let code = CString::new(
                r"for obj in list(bpy.context.selected_objects):
    obj.select_set(False)
bpy.context.view_layer.objects.active = None
",
            )
            .expect("test Python source has no interior NUL");
            py.run(code.as_c_str(), Some(&globals), None)?;

            let kwargs = PyDict::new(py);
            let error = ops_call(py, "object", "delete", &kwargs)
                .expect_err("deleting with no selected objects must not complete");
            assert!(
                error.to_string().contains("CANCELLED"),
                "live cancelled operator must report its status"
            );
            Ok(())
        })
        .expect("live cancellation probe failed");
    }
}
