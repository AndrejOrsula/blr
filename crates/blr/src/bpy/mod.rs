//! Low-level bindings for the Python module of Blender ([`bpy`](https://docs.blender.org/api/latest/)).
//!
//! `bpy.data` and the retained `bpy.types` closure are provided by the generated [`blr_sys`]
//! crate. Operators are intentionally not generated; this module calls `bpy.ops` dynamically
//! with keyword dictionaries. `app`, `context`, and `utils` remain hand-written, and `context`
//! additionally carries a Blender-specific dynamic-member manifest ([`context_manifest`]) for
//! members absent from the RNA `Context` type.
#![allow(clippy::too_many_arguments)]

pub mod app;
pub mod context;
pub mod context_manifest;
pub mod utils;

// Generated entry point + newtypes from `blr_sys`.
/// Re-export of `blr_sys::bpy::data` — `bpy.data` access (data-blocks, collections, etc.).
pub use blr_sys::bpy::data;
pub use blr_sys::bpy::types::*;
// Convenience re-export so `blr::bpy::evaluated_depsgraph_get` is the stable public path.
pub use context::evaluated_depsgraph_get;

use crate::{
    domain::{OperatorOutcome, OperatorOutcomeError, OperatorOutcomePolicy},
    error::BlError,
    result::Result,
    runtime::{OperatorExecutionError, OperatorResult},
};
use pyo3::{intern, prelude::*, types::PyDict};
use std::path::Path;

/// Converts a filesystem path into the `str` a Blender operator's `filepath` argument requires.
///
/// Blender operator properties reject Python path-like objects — passing a `Path` straight
/// through pyo3 yields a `PosixPath`, which the operator rejects with
/// `"filepath expected a string type, not PosixPath"` — so the path must be handed over as a
/// plain `str`. Errors if the path is not valid UTF-8 (consistent with this crate's other
/// path handling).
pub(crate) fn filepath_arg(path: &Path) -> crate::result::Result<&str> {
    path.to_str().ok_or_else(|| {
        crate::error::BlError::ValueError(format!(
            "Filepath is not valid UTF-8: '{}'",
            path.display()
        ))
    })
}

/// Calls a Blender operator `bpy.ops.<module>.<op>(**kwargs)` via dynamic attribute access.
///
/// The generated surface omits operators. Going through `getattr` and a keyword dictionary keeps
/// sparse/builder-style calls possible and lets Python fill defaults for omitted fields.
/// Measurement seam for `BLR-PERF-05`.
///
/// Compiled only under `--cfg blr_perf_probe`. The row asks whether repeated dynamic resolution is
/// worth caching; answering that needs the resolve cost separated from the operator body, because
/// only their ratio decides whether a cache could matter.
#[cfg(blr_perf_probe)]
#[doc(hidden)]
pub mod perf_probe {
    use super::{ops_call, OperatorOutcome, Result};
    use pyo3::prelude::*;
    use pyo3::{intern, types::PyDict, Bound, Python};

    /// Only the dynamic lookup a call performs: `bpy` -> `ops` -> module -> operator.
    pub fn resolve_only<'py>(py: Python<'py>, module: &str, op: &str) -> Result<Bound<'py, PyAny>> {
        Ok(py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "ops"))?
            .getattr(module)?
            .getattr(op)?)
    }

    /// The whole production dispatch: resolve, call, and parse the status set.
    pub fn full_call<'py>(
        py: Python<'py>,
        module: &str,
        op: &str,
        kwargs: &Bound<'py, PyDict>,
    ) -> Result<OperatorOutcome> {
        ops_call(py, module, op, kwargs)
    }
}

pub(crate) fn ops_call<'py>(
    py: Python<'py>,
    module: &str,
    op: &str,
    kwargs: &Bound<'py, PyDict>,
) -> Result<OperatorOutcome> {
    ops_call_neutral(py, module, op, kwargs).map_err(BlError::from)
}

/// Calls a Blender operator while keeping adapter and typed outcome failures wire-neutral.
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

    // Resolve before announcing dispatch. Attribute lookup does not enter the operator body, so
    // its failures are safe to return as ordinary preflight errors.
    let function = match resolve_operator(py, module, op) {
        Ok(function) => function,
        Err(error) => {
            tracing::warn!(error = %error, "bpy operator failed");
            return Err(error);
        }
    };

    tracing::debug!("dispatching bpy operator");
    // A resolved call is about to cross the invocation boundary. Invalidate evaluated-mesh
    // reservations before entering Python so reentrant operator callbacks cannot observe handles
    // whose dependency-graph stability is no longer guaranteed. This also covers calls that
    // raise before returning a status.
    crate::types::objects::mesh_geometry::invalidate_all_evaluated_mesh_slots();
    let result = function.call((), Some(kwargs));
    let result = match result {
        Ok(result) => result,
        Err(error) => {
            tracing::warn!(error = %error, "bpy operator failed");
            return Err(OperatorExecutionError::dispatched_adapter(error));
        }
    };

    let outcome = match parse_operator_outcome(&result) {
        Ok(outcome) => outcome,
        Err(error) => {
            tracing::warn!(error = %error, "bpy operator returned malformed status");
            return Err(OperatorExecutionError::Outcome(error));
        }
    };
    tracing::debug!(statuses = ?outcome.statuses(), "bpy operator returned parsed status");

    if let Err(error) = outcome.enforce(OperatorOutcomePolicy::FinishedOnly) {
        tracing::warn!(
            statuses = ?outcome.statuses(),
            error = %error,
            "bpy operator status rejected"
        );
        return Err(OperatorExecutionError::Outcome(error));
    }

    tracing::debug!(statuses = ?outcome.statuses(), "bpy operator completed");
    Ok(outcome)
}

fn resolve_operator<'py>(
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

fn parse_operator_outcome(
    value: &Bound<'_, PyAny>,
) -> std::result::Result<OperatorOutcome, OperatorOutcomeError> {
    let status_set = value.cast::<pyo3::types::PySet>().map_err(|_| {
        OperatorOutcomeError::MalformedStatusSet {
            reason: "expected a Python set of string statuses".to_owned(),
        }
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
        .collect::<std::result::Result<Vec<_>, _>>()?;

    OperatorOutcome::from_statuses(statuses)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{ffi::CString, process::Command};

    fn run_child(test_name: &str, variable: &str) {
        let status = Command::new(std::env::current_exe().expect("test binary path"))
            .arg(test_name)
            .arg("--exact")
            .arg("--nocapture")
            .env(variable, "1")
            .status()
            .expect("child test process should start");
        assert!(status.success(), "child test process failed: {status}");
    }

    #[test]
    fn ops_call_enforces_fake_bpy_status_sets() {
        // Serialize with every other host test that swaps interpreter-global fakes.
        let _python = crate::utils::test_tracing::python_test_lock();
        Python::initialize();
        let (finished, cancelled, malformed) = Python::attach(|py| -> Result<_> {
            let sys = py.import("sys")?;
            let modules_object = sys.getattr("modules")?;
            let modules = modules_object
                .cast::<pyo3::types::PyDict>()
                .map_err(|_| BlError::TypeError("sys.modules was not a dict".to_owned()))?;
            let previous = modules.get_item("bpy")?;
            let globals = pyo3::types::PyDict::new(py);
            let code = CString::new(
                "import types\n\
fake_bpy = types.SimpleNamespace()\n\
fake_bpy.ops = types.SimpleNamespace()\n\
fake_bpy.ops.test = types.SimpleNamespace()\n\
fake_bpy.ops.test.finished = lambda **kwargs: {'FINISHED'}\n\
fake_bpy.ops.test.cancelled = lambda **kwargs: {'CANCELLED'}\n\
fake_bpy.ops.test.malformed = lambda **kwargs: []\n",
            )
            .expect("test Python source has no interior NUL");
            py.run(code.as_c_str(), Some(&globals), None)?;
            let fake_bpy = globals
                .get_item("fake_bpy")?
                .ok_or_else(|| BlError::ValueError("fake bpy module was not created".to_owned()))?;
            modules.set_item("bpy", fake_bpy)?;

            let kwargs = pyo3::types::PyDict::new(py);
            let finished = ops_call(py, "test", "finished", &kwargs)
                .map(|outcome| outcome.is_finished())
                .map_err(|error| error.to_string());
            let cancelled = ops_call(py, "test", "cancelled", &kwargs)
                .map(|_| ())
                .map_err(|error| error.to_string());
            let malformed = ops_call(py, "test", "malformed", &kwargs)
                .map(|_| ())
                .map_err(|error| error.to_string());

            match previous {
                Some(previous) => modules.set_item("bpy", previous)?,
                None => modules.del_item("bpy")?,
            }

            Ok((finished, cancelled, malformed))
        })
        .expect("fake bpy status test must initialize Python");

        assert_eq!(finished, Ok(true));
        assert!(cancelled
            .expect_err("CANCELLED must be rejected")
            .contains("CANCELLED"));
        assert!(malformed
            .expect_err("a non-set return must be rejected")
            .contains("expected a Python set"));
    }

    #[test]
    fn ops_call_distinguishes_preflight_from_invoked_failures() {
        const CHILD: &str = "BLR_BPY_OPERATOR_PHASE_CHILD";
        if std::env::var_os(CHILD).is_none() {
            run_child(
                "bpy::tests::ops_call_distinguishes_preflight_from_invoked_failures",
                CHILD,
            );
            return;
        }

        use crate::utils::test_tracing::python_test_lock;

        let _python = python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let sys = py.import("sys")?;
            let modules_object = sys.getattr("modules")?;
            let modules = modules_object
                .cast::<pyo3::types::PyDict>()
                .map_err(|_| BlError::TypeError("sys.modules was not a dict".to_owned()))?;
            let previous = modules.get_item("bpy")?;
            let globals = pyo3::types::PyDict::new(py);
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
            modules.set_item("bpy", fake_bpy)?;
            let kwargs = PyDict::new(py);
            let reservation =
                crate::types::objects::mesh_geometry::EvaluatedMeshReservation::reserve(
                    0x5107_0000_0000_0001,
                    0x5107_0001,
                    0x5107_0002,
                )?;

            // Missing operator lookup is proven preflight and cannot be a partial mutation.
            let lookup = ops_call(py, "test", "missing", &kwargs)
                .expect_err("missing operator must fail before dispatch");
            assert!(matches!(lookup, BlError::PyError(_)));
            let still_reserved =
                crate::types::objects::mesh_geometry::EvaluatedMeshReservation::reserve(
                    0x5107_0000_0000_0001,
                    0x5107_0001,
                    0x5107_0002,
                );
            assert!(matches!(
                still_reserved,
                Err(BlError::ValueError(message))
                    if message.contains("outstanding mesh temporary")
            ));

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
            ));
            let poisoned =
                crate::types::objects::mesh_geometry::EvaluatedMeshReservation::reserve(
                    0x5107_0000_0000_0001,
                    0x5107_0001,
                    0x5107_0002,
                );
            assert!(matches!(
                poisoned,
                Err(BlError::ValueError(message))
                    if message.contains("slot is uncertain")
            ));
            let malformed = ops_call(py, "test", "malformed", &kwargs)
                .expect_err("malformed status must fail");
            assert!(matches!(
                malformed,
                BlError::PartialMutation {
                    operation: "Blender operator",
                    completed_steps: 0,
                    source,
                } if matches!(source.as_ref(), BlError::ValueError(message) if message.contains("malformed"))
            ));
            let cancelled = ops_call(py, "test", "cancelled", &kwargs)
                .expect_err("cancelled status must fail");
            assert!(matches!(
                cancelled,
                BlError::PartialMutation {
                    operation: "Blender operator",
                    completed_steps: 0,
                    source,
                } if matches!(source.as_ref(), BlError::ValueError(message) if message.contains("CANCELLED"))
            ));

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
            match previous {
                Some(previous) => modules.set_item("bpy", previous)?,
                None => modules.del_item("bpy")?,
            }
            Ok(())
        })
        .expect("operator phase test must initialize Python");
    }

    #[test]
    fn ops_call_emits_contract_spans_and_single_failure_events() {
        use crate::utils::test_tracing::{python_test_lock, with_capture};
        use tracing::Level;

        // Serialize with every other host test that swaps interpreter-global fakes.
        let _python = python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let sys = py.import("sys")?;
            let modules_object = sys.getattr("modules")?;
            let modules = modules_object
                .cast::<pyo3::types::PyDict>()
                .map_err(|_| BlError::TypeError("sys.modules was not a dict".to_owned()))?;
            let previous = modules.get_item("bpy")?;
            let globals = pyo3::types::PyDict::new(py);
            let code = CString::new(
                "import types\n\
fake_bpy = types.SimpleNamespace()\n\
fake_bpy.ops = types.SimpleNamespace()\n\
fake_bpy.ops.test = types.SimpleNamespace()\n\
fake_bpy.ops.test.finished = lambda **kwargs: {'FINISHED'}\n\
fake_bpy.ops.test.cancelled = lambda **kwargs: {'CANCELLED'}\n\
fake_bpy.ops.test.malformed = lambda **kwargs: []\n",
            )
            .expect("test Python source has no interior NUL");
            py.run(code.as_c_str(), Some(&globals), None)?;
            let fake_bpy = globals
                .get_item("fake_bpy")?
                .ok_or_else(|| BlError::ValueError("fake bpy module was not created".to_owned()))?;
            modules.set_item("bpy", fake_bpy)?;

            let kwargs = pyo3::types::PyDict::new(py);

            // Success: the dispatch span carries the pinned fields and no warning is emitted.
            let (result, log) = with_capture(|| ops_call(py, "test", "finished", &kwargs));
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
            assert!(log.warn_events().is_empty());
            for event in &log.events {
                assert_eq!(
                    event.span.as_deref(),
                    Some("blr.bpy.operator"),
                    "operator events must be emitted inside the operator span"
                );
            }

            // Adapter failure (missing operator): exactly one warning at this owning seam.
            let (result, log) = with_capture(|| ops_call(py, "test", "does_not_exist", &kwargs));
            result.expect_err("a missing operator must fail");
            let warns = log.warn_events();
            assert_eq!(warns.len(), 1, "one failure event at the owning seam");
            assert_eq!(warns[0].message, "bpy operator failed");
            assert_eq!(warns[0].field_keys(), ["error"]);

            // Malformed status set: the parse failure owns its single warning.
            let (result, log) = with_capture(|| ops_call(py, "test", "malformed", &kwargs));
            result.expect_err("a malformed status set must fail");
            let warns = log.warn_events();
            assert_eq!(warns.len(), 1);
            assert_eq!(warns[0].message, "bpy operator returned malformed status");
            assert_eq!(warns[0].field_keys(), ["error"]);

            // Policy rejection: statuses and error are reported together, once.
            let (result, log) = with_capture(|| ops_call(py, "test", "cancelled", &kwargs));
            result.expect_err("CANCELLED must be rejected");
            let warns = log.warn_events();
            assert_eq!(warns.len(), 1);
            assert_eq!(warns[0].message, "bpy operator status rejected");
            assert_eq!(warns[0].field_keys(), ["statuses", "error"]);
            assert!(warns[0].field("statuses").unwrap().contains("Cancelled"));

            match previous {
                Some(previous) => modules.set_item("bpy", previous)?,
                None => modules.del_item("bpy")?,
            }
            Ok(())
        })
        .expect("ops_call tracing capture test must initialize Python");
    }

    #[test]
    #[ignore = "requires a live Blender bpy runtime; run one test per process"]
    fn live_bpy_cancelled_operator_is_not_completion() {
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let bpy = py.import("bpy")?;
            let globals = pyo3::types::PyDict::new(py);
            globals.set_item("bpy", &bpy)?;
            let code = CString::new(
                r#"for obj in list(bpy.context.selected_objects):
    obj.select_set(False)
bpy.context.view_layer.objects.active = None
"#,
            )
            .expect("test Python source has no interior NUL");
            py.run(code.as_c_str(), Some(&globals), None)?;

            let kwargs = pyo3::types::PyDict::new(py);
            let error = ops_call(py, "object", "delete", &kwargs)
                .expect_err("deleting with no selected objects must not complete");
            assert!(error.to_string().contains("CANCELLED"));
            Ok(())
        })
        .expect("live cancellation probe failed");
    }
}
