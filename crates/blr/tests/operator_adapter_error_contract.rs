//! Host proof for the public custom-executor error boundary.

mod common;

use blr::BlError;
use blr::domain::{OperatorOutcome, OperatorOutcomeError, OperatorStatus};
use blr::error::BlErrorKind;
use blr::export::{BlendExport, ObjExporter};
use blr::import::{BlendImport, ObjImporter};
use blr::runtime::OperatorExecutionError;
use common::RecordingOperatorExecutor;
use pyo3::PyErr;
use pyo3::exceptions::{PyRuntimeError, PyValueError};
use std::error::Error;
use std::fmt::{Display, Formatter, Result as FmtResult};
use std::{fs, io, iter, thread};

#[derive(Debug)]
struct AdapterError {
    detail: &'static str,
}

impl Display for AdapterError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> FmtResult {
        formatter.write_str(self.detail)
    }
}

impl Error for AdapterError {}

/// A custom adapter failure caused by a lower-level error, to prove the facade keeps the chain.
#[derive(Debug)]
struct ChainedAdapterError {
    cause: io::Error,
}

impl Display for ChainedAdapterError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> FmtResult {
        formatter.write_str("custom adapter could not reach the exporter")
    }
}

impl Error for ChainedAdapterError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.cause)
    }
}

/// An unclassified custom adapter failure carrying a private path in its diagnostic text.
fn failing_executor() -> RecordingOperatorExecutor {
    RecordingOperatorExecutor::new_with_error(OperatorExecutionError::Adapter(Box::new(
        AdapterError {
            detail: "custom adapter failed for /private/assets/secret.obj",
        },
    )))
}

/// Asserts that the facade dispatched exactly one request to the adapter, so the error under
/// test came from that adapter call rather than from validation before dispatch.
fn assert_dispatched_once(executor: &RecordingOperatorExecutor, operator: &str) {
    let [request] = executor.requests.as_slice() else {
        panic!(
            "expected exactly one {operator} request, got {:?}",
            executor.requests
        );
    };
    let id = request.operator();
    assert_eq!(
        format!("{}.{}", id.module(), id.name()),
        operator,
        "dispatched request must use the expected operator"
    );
}

fn assert_rejected_returned_outcome(
    error: &BlError,
    operation: &'static str,
    expected: &OperatorOutcomeError,
    diagnostic: &str,
) {
    let BlError::PartialMutation {
        operation: actual_operation,
        completed_steps,
        source,
    } = error
    else {
        panic!("a rejected returned outcome must remain partial: {error:?}");
    };
    assert_eq!(
        *actual_operation, operation,
        "partial error must identify the attempted operation"
    );
    assert_eq!(
        *completed_steps, 0,
        "rejected outcome must report no completed mutation steps"
    );
    let BlError::OperatorOutcome(outcome) = source.as_ref() else {
        panic!("rejected outcome was flattened before reaching BlError: {source:?}");
    };
    assert_eq!(
        outcome, expected,
        "partial error must preserve the typed rejected outcome"
    );
    assert!(
        error.to_string().contains(diagnostic),
        "error display must retain the supplied diagnostic {diagnostic:?}"
    );
    assert_eq!(
        source.kind(),
        BlErrorKind::OperatorOutcome,
        "partial error source must be classified as an operator outcome"
    );
    assert!(
        Error::source(source.as_ref())
            .and_then(|cause| cause.downcast_ref::<OperatorOutcomeError>())
            .is_some(),
        "operator outcome source chain must retain its typed error: {source:?}"
    );
}

#[test]
fn import_and_export_preserve_typed_rejected_returned_outcomes() {
    let dir = tempfile::tempdir().expect("temp dir must be created");
    let import_path = dir.path().join("asset.obj");
    fs::write(&import_path, b"obj").expect("import fixture must be written");

    let mut cancelled = RecordingOperatorExecutor::new_with_outcome(
        OperatorOutcome::from_statuses(["CANCELLED"]).expect("cancelled is a known status"),
    );
    let error = ObjImporter::default()
        .import_with(&mut cancelled, &import_path)
        .expect_err("cancelled returned outcome must reach import facade");
    assert_dispatched_once(&cancelled, "wm.obj_import");
    assert_rejected_returned_outcome(
        &error,
        "asset import",
        &OperatorOutcomeError::Cancelled {
            statuses: vec![OperatorStatus::Cancelled],
        },
        "CANCELLED",
    );

    let mut pending = RecordingOperatorExecutor::new_with_outcome(
        OperatorOutcome::from_statuses(["RUNNING_MODAL"]).expect("running is a known status"),
    );
    let error = ObjExporter::default()
        .export_with(&mut pending, dir.path().join("pending.obj"))
        .expect_err("pending returned outcome must reach export facade");
    assert_dispatched_once(&pending, "wm.obj_export");
    assert_rejected_returned_outcome(
        &error,
        "asset export",
        &OperatorOutcomeError::NonTerminal {
            statuses: vec![OperatorStatus::RunningModal],
        },
        "RunningModal",
    );

    let mut finished = RecordingOperatorExecutor::new_with_outcome(OperatorOutcome::finished());
    ObjImporter::default()
        .import_with(&mut finished, &import_path)
        .expect("finished returned outcome must still succeed");
    assert_dispatched_once(&finished, "wm.obj_import");
    let mut finished = RecordingOperatorExecutor::new_with_outcome(OperatorOutcome::finished());
    ObjExporter::default()
        .export_with(&mut finished, dir.path().join("finished.obj"))
        .expect("finished returned outcome must still succeed");
    assert_dispatched_once(&finished, "wm.obj_export");
}

#[test]
fn facade_preserves_custom_adapter_diagnostic_text_as_an_opaque_source() {
    let mut executor = failing_executor();
    let error = ObjExporter::default()
        .export_with(&mut executor, "out.obj")
        .expect_err("custom adapter failure must reach the facade");
    assert_dispatched_once(&executor, "wm.obj_export");

    let BlError::PartialMutation { source, .. } = &error else {
        panic!("dispatched adapter failure must be marked partial: {error:?}");
    };
    let BlError::OperatorAdapter(adapter) = source.as_ref() else {
        panic!("custom adapter error must map to OperatorAdapter: {source:?}");
    };
    assert_eq!(source.kind(), BlErrorKind::OperatorAdapter);
    assert_eq!(
        adapter.message(),
        "custom adapter failed for /private/assets/secret.obj",
        "adapter diagnostic path must remain verbatim"
    );
    assert_eq!(
        source.to_string(),
        "Dependency error: Operator adapter failed: custom adapter failed for \
         /private/assets/secret.obj",
        "display text must match the former DependencyError representation"
    );
    let typed_source = Error::source(source.as_ref()).expect("adapter diagnostic is the source");
    assert_eq!(
        typed_source.to_string(),
        "custom adapter failed for /private/assets/secret.obj"
    );
    assert!(
        typed_source.source().is_none(),
        "an adapter error without a cause has no further source"
    );
    assert!(
        error.to_string().contains("/private/assets/secret.obj"),
        "partial error must preserve the adapter diagnostic path"
    );
}

/// An adapter error whose `source()` is itself: a cycle the facade must not follow forever.
#[derive(Debug)]
struct CyclicAdapterError;

impl Display for CyclicAdapterError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> FmtResult {
        formatter.write_str("adapter error that is its own cause")
    }
}

impl Error for CyclicAdapterError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(self)
    }
}

#[test]
fn facade_bounds_a_cyclic_adapter_source_chain_at_64_snapshots() {
    let mut executor = RecordingOperatorExecutor::new_with_error(
        OperatorExecutionError::preflight_adapter(CyclicAdapterError),
    );
    let error = ObjExporter::default()
        .export_with(&mut executor, "cyclic.obj")
        .expect_err("custom adapter failure must reach the facade");

    let chain: Vec<String> = iter::successors(Error::source(&error), |error| (*error).source())
        .map(ToString::to_string)
        .collect();
    assert_eq!(
        chain.len(),
        64,
        "the snapshot keeps exactly MAX_CHAIN errors"
    );
    assert!(
        chain
            .iter()
            .all(|message| message == "adapter error that is its own cause"),
        "{chain:?}"
    );
}

#[test]
fn facade_preserves_custom_adapter_source_chain() {
    let mut executor = RecordingOperatorExecutor::new_with_error(
        OperatorExecutionError::preflight_adapter(ChainedAdapterError {
            cause: io::Error::other("exporter socket closed"),
        }),
    );
    let error = ObjExporter::default()
        .export_with(&mut executor, "chained.obj")
        .expect_err("custom adapter failure must reach the facade");

    assert!(
        matches!(&error, BlError::OperatorAdapter(_)),
        "a preflight adapter failure stays unwrapped: {error:?}"
    );
    let chain: Vec<String> = iter::successors(Error::source(&error), |error| (*error).source())
        .map(ToString::to_string)
        .collect();
    assert_eq!(
        chain,
        [
            "custom adapter could not reach the exporter",
            "exporter socket closed"
        ],
        "every error in the adapter's source chain must stay reachable through source()"
    );
}

#[test]
fn facade_preserves_typed_operator_outcome() {
    let mut executor = RecordingOperatorExecutor::new_with_error(OperatorExecutionError::Outcome(
        OperatorOutcomeError::Cancelled {
            statuses: vec![OperatorStatus::Cancelled],
        },
    ));
    let error = ObjExporter::default()
        .export_with(&mut executor, "out.obj")
        .expect_err("cancelled operator outcome must reach the facade");
    assert_dispatched_once(&executor, "wm.obj_export");

    let BlError::PartialMutation { source, .. } = &error else {
        panic!("an attempted operator call must remain partial: {error:?}");
    };
    let BlError::OperatorOutcome(outcome) = source.as_ref() else {
        panic!("operator outcome was flattened before reaching BlError: {source:?}");
    };
    assert_eq!(
        outcome,
        &OperatorOutcomeError::Cancelled {
            statuses: vec![OperatorStatus::Cancelled],
        }
    );
    assert_eq!(
        error.to_string(),
        "asset export failed after 0 completed mutation step(s): Value error: Blender operator returned CANCELLED: [Cancelled]"
    );
    assert_eq!(error.kind(), BlErrorKind::PartialMutation);
    assert_eq!(source.kind(), BlErrorKind::OperatorOutcome);
    let outcome_source = Error::source(source.as_ref()).expect("typed outcome is an error source");
    assert!(
        outcome_source
            .downcast_ref::<OperatorOutcomeError>()
            .is_some(),
        "typed operator outcome must remain in the standard source chain"
    );
}

#[test]
fn custom_adapter_phase_is_explicit_and_unknown_stays_conservative() {
    let mut executor = RecordingOperatorExecutor::new_with_error(
        OperatorExecutionError::preflight_adapter(AdapterError {
            detail: "preflight rejected request",
        }),
    );
    let preflight = ObjExporter::default()
        .export_with(&mut executor, "preflight.obj")
        .expect_err("preflight failure must reach the facade");
    assert_dispatched_once(&executor, "wm.obj_export");
    assert!(
        matches!(&preflight, BlError::OperatorAdapter(adapter) if adapter.message() == "preflight rejected request"),
        "a preflight adapter failure must stay an unwrapped adapter error: {preflight:?}"
    );

    let mut executor = RecordingOperatorExecutor::new_with_error(
        OperatorExecutionError::dispatched_adapter(AdapterError {
            detail: "operator failed after dispatch",
        }),
    );
    let dispatched = ObjExporter::default()
        .export_with(&mut executor, "dispatched.obj")
        .expect_err("dispatched failure must reach the facade");
    assert_dispatched_once(&executor, "wm.obj_export");
    assert!(
        matches!(
            &dispatched,
            BlError::PartialMutation { operation: "asset export", completed_steps: 0, source }
                if matches!(source.as_ref(), BlError::OperatorAdapter(adapter) if adapter.message() == "operator failed after dispatch")
        ),
        "a dispatched adapter failure must be a partial asset export: {dispatched:?}"
    );

    let mut executor = failing_executor();
    let unknown = ObjExporter::default()
        .export_with(&mut executor, "unknown.obj")
        .expect_err("unclassified failure must reach the facade");
    assert_dispatched_once(&executor, "wm.obj_export");
    assert!(
        matches!(
            &unknown,
            BlError::PartialMutation { operation: "asset export", completed_steps: 0, source }
                if matches!(source.as_ref(), BlError::OperatorAdapter(adapter) if adapter.message().contains("custom adapter failed"))
        ),
        "an unclassified adapter failure must stay conservatively partial: {unknown:?}"
    );
}

#[test]
fn typed_blerror_adapter_source_survives_partial_mutation_wrapper() {
    let mut executor = RecordingOperatorExecutor::new_with_error(OperatorExecutionError::Adapter(
        Box::new(BlError::TypeError("typed adapter error".to_owned())),
    ));
    let error = ObjExporter::default()
        .export_with(&mut executor, "typed.obj")
        .expect_err("typed adapter error must reach the facade");
    assert_dispatched_once(&executor, "wm.obj_export");

    let causes = error.causes().collect::<Vec<_>>();
    let [source] = causes.as_slice() else {
        panic!("expected one nested typed cause: {error:?}");
    };
    assert_eq!(error.kind(), BlErrorKind::PartialMutation);
    assert_eq!(source.kind(), BlErrorKind::TypeError);
    assert!(
        matches!(source, BlError::TypeError(message) if message == "typed adapter error"),
        "nested typed adapter cause must retain its error variant and message"
    );
}

#[test]
fn paired_and_partial_causes_are_iterable_primary_first_and_source_uses_primary() {
    let error = BlError::PrimaryAndCleanup {
        primary: Box::new(BlError::PartialMutation {
            operation: "primary mutation",
            completed_steps: 1,
            source: Box::new(BlError::OperatorOutcome(OperatorOutcomeError::Cancelled {
                statuses: vec![OperatorStatus::Cancelled],
            })),
        }),
        cleanup: Box::new(BlError::PartialMutation {
            operation: "cleanup mutation",
            completed_steps: 0,
            source: Box::new(BlError::ValueError("cleanup cause".to_owned())),
        }),
    };

    let causes = error.causes().collect::<Vec<_>>();
    assert_eq!(
        causes.len(),
        4,
        "paired partial errors must expose both branches and their causes"
    );
    assert_eq!(causes[0].kind(), BlErrorKind::PartialMutation);
    assert_eq!(causes[1].kind(), BlErrorKind::OperatorOutcome);
    assert_eq!(causes[2].kind(), BlErrorKind::PartialMutation);
    assert_eq!(causes[3].kind(), BlErrorKind::ValueError);
    assert_eq!(
        error
            .causes()
            .next()
            .expect("the error has at least one cause")
            .kind(),
        BlErrorKind::PartialMutation
    );

    let primary = Error::source(&error).expect("standard source chain follows primary");
    assert!(
        primary.to_string().contains("primary mutation"),
        "standard error source must be the primary branch: {primary:?}"
    );
    let primary_cause =
        Error::source(primary).expect("standard source chain follows the primary cause");
    assert!(
        primary_cause
            .to_string()
            .contains("Value error: Blender operator returned CANCELLED"),
        "primary cause must retain the rejected operator outcome"
    );
}

#[test]
fn primary_and_validation_preserves_both_branches_with_primary_source() {
    let error = BlError::PrimaryAndValidation {
        primary: Box::new(BlError::PartialMutation {
            operation: "set and read back property",
            completed_steps: 1,
            source: Box::new(BlError::ValueError("setter failed".to_owned())),
        }),
        validation: Box::new(BlError::StaleDocument {
            expected_epoch: 4,
            actual_epoch: Some(5),
        }),
    };

    assert_eq!(
        error.kind(),
        BlErrorKind::PrimaryAndValidation,
        "paired validation error must retain its combined error kind"
    );
    assert_eq!(
        error.to_string(),
        "operation failed: set and read back property failed after 1 completed mutation step(s): Value error: setter failed; state validation failed: stale Blender document handle: expected epoch 4, current epoch Some(5)"
    );
    let causes = error.causes().collect::<Vec<_>>();
    assert_eq!(
        causes.iter().map(|cause| cause.kind()).collect::<Vec<_>>(),
        [
            BlErrorKind::PartialMutation,
            BlErrorKind::ValueError,
            BlErrorKind::StaleDocument,
        ]
    );
    let primary = Error::source(&error).expect("standard source chain follows primary");
    assert!(
        primary.to_string().contains("setter failed"),
        "standard source chain must retain the primary setter failure"
    );
    assert!(
        !primary.to_string().contains("state validation failed"),
        "standard source chain must follow the primary branch only"
    );
}

#[test]
fn bl_error_kind_covers_every_variant_and_blerror_remains_send_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<BlError>();

    let current = thread::current().id();
    // `OperatorAdapterError` has no public constructor; the facade produces it from an adapter.
    let mut executor = RecordingOperatorExecutor::new_with_error(
        OperatorExecutionError::preflight_adapter(AdapterError { detail: "adapter" }),
    );
    let operator_adapter = ObjExporter::default()
        .export_with(&mut executor, "adapter.obj")
        .expect_err("preflight adapter failure must reach the facade");
    let errors = [
        BlError::BuilderUninitializedFieldError(derive_builder::UninitializedFieldError::new(
            "value",
        )),
        BlError::DependencyError("missing".to_owned()),
        BlError::IoError(io::Error::other("io")),
        BlError::PyError(PyValueError::new_err("python")),
        BlError::TypeError("type".to_owned()),
        BlError::ResourceClosed { resource: "test" },
        BlError::WrongOwner {
            resource: "test",
            owner: current,
            current,
        },
        BlError::StaleDocument {
            expected_epoch: 1,
            actual_epoch: None,
        },
        BlError::PrimaryAndCleanup {
            primary: Box::new(BlError::ValueError("primary".to_owned())),
            cleanup: Box::new(BlError::ValueError("cleanup".to_owned())),
        },
        BlError::PrimaryAndValidation {
            primary: Box::new(BlError::ValueError("primary".to_owned())),
            validation: Box::new(BlError::ValueError("validation".to_owned())),
        },
        BlError::PartialMutation {
            operation: "test",
            completed_steps: 0,
            source: Box::new(BlError::ValueError("source".to_owned())),
        },
        BlError::OperatorOutcome(OperatorOutcomeError::EmptyStatusSet),
        operator_adapter,
        BlError::ValueError("value".to_owned()),
    ];
    let expected = [
        BlErrorKind::BuilderUninitializedFieldError,
        BlErrorKind::DependencyError,
        BlErrorKind::IoError,
        BlErrorKind::PyError,
        BlErrorKind::TypeError,
        BlErrorKind::ResourceClosed,
        BlErrorKind::WrongOwner,
        BlErrorKind::StaleDocument,
        BlErrorKind::PrimaryAndCleanup,
        BlErrorKind::PrimaryAndValidation,
        BlErrorKind::PartialMutation,
        BlErrorKind::OperatorOutcome,
        BlErrorKind::OperatorAdapter,
        BlErrorKind::ValueError,
    ];
    assert_eq!(errors.map(|error| error.kind()), expected);
}

#[test]
fn pyerr_conversion_keeps_operator_display_and_python_cause_behavior() {
    use pyo3::types::{PyAnyMethods, PyStringMethods};

    pyo3::Python::initialize();
    let outcome = BlError::OperatorOutcome(OperatorOutcomeError::EmptyStatusSet);
    assert_eq!(
        outcome.to_string(),
        "Value error: Blender operator returned an empty status set"
    );
    let converted: PyErr = outcome.into();
    pyo3::Python::attach(|py| {
        let python_error_owner = BlError::PyError(PyValueError::new_err("python cause"));
        assert!(
            python_error_owner.to_string().contains("python cause"),
            "wrapped Python error must preserve its display text"
        );
        assert!(
            Error::source(&python_error_owner).is_none(),
            "wrapped Python error intentionally has no Rust source"
        );

        assert!(
            converted.is_instance_of::<PyValueError>(py),
            "empty operator outcome converts to Python ValueError"
        );
        let converted_text = converted
            .value(py)
            .str()
            .expect("converted exception should stringify")
            .to_str()
            .expect("exception text should be UTF-8")
            .to_owned();
        assert_eq!(
            converted_text,
            "Blender operator returned an empty status set"
        );
    });
    assert!(
        Error::source(&converted).is_none(),
        "converted Python exception intentionally has no Rust source"
    );

    let paired = BlError::PrimaryAndValidation {
        primary: Box::new(BlError::ValueError("setter failed".to_owned())),
        validation: Box::new(BlError::StaleDocument {
            expected_epoch: 4,
            actual_epoch: Some(5),
        }),
    };
    let paired_python: PyErr = paired.into();
    pyo3::Python::attach(|py| {
        assert!(
            paired_python.is_instance_of::<PyRuntimeError>(py),
            "paired primary and validation errors convert to RuntimeError"
        );
        let text = paired_python
            .value(py)
            .str()
            .expect("paired exception should stringify")
            .to_str()
            .expect("paired exception should be UTF-8")
            .to_owned();
        assert!(
            text.contains("setter failed"),
            "paired Python error must retain its primary failure"
        );
        assert!(
            text.contains("expected epoch 4, current epoch Some(5)"),
            "paired Python error must retain its validation failure"
        );
    });
}
