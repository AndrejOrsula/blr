//! Conversions between `BlError` and Python exceptions keep the runtime error mapping and nested
//! primary and cleanup causes.

use blr::BlError;
use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::{PyErr, Python};

#[test]
fn python_errors_preserve_runtime_mapping_and_nested_causes() {
    Python::initialize();

    let dependency = PyErr::from(BlError::DependencyError("runtime invalidated".into()));
    let paired = BlError::PrimaryAndCleanup {
        primary: Box::new(BlError::PyError(PyValueError::new_err(
            "paired python failure",
        ))),
        cleanup: Box::new(BlError::ValueError("cleanup failure".into())),
    };
    let paired = PyErr::from(paired);
    let partial = BlError::PartialMutation {
        operation: "write",
        completed_steps: 1,
        source: Box::new(BlError::PyError(PyValueError::new_err(
            "partial python failure",
        ))),
    };
    let partial = PyErr::from(partial);
    // A cleanup failure did not cause the primary one, so it is reported only in the message.
    let cleanup_only = PyErr::from(BlError::PrimaryAndCleanup {
        primary: Box::new(BlError::ValueError("primary failure".into())),
        cleanup: Box::new(BlError::PyError(PyValueError::new_err(
            "cleanup python failure",
        ))),
    });

    Python::attach(|py| {
        assert!(
            dependency.is_instance_of::<PyRuntimeError>(py),
            "dependency error maps to a runtime error"
        );
        assert_eq!(dependency.value(py).to_string(), "runtime invalidated");

        let cause = paired.cause(py).expect("paired Python error is the cause");
        assert!(
            cause.is_instance_of::<PyValueError>(py),
            "paired python error remains the cause"
        );
        assert_eq!(cause.value(py).to_string(), "paired python failure");

        assert!(
            partial.is_instance_of::<PyRuntimeError>(py),
            "partial mutation error maps to a runtime error"
        );
        let cause = partial.cause(py).expect("nested Python error is the cause");
        assert!(
            cause.is_instance_of::<PyValueError>(py),
            "partial mutation python error remains the cause"
        );
        assert_eq!(cause.value(py).to_string(), "partial python failure");

        assert!(
            cleanup_only.is_instance_of::<PyRuntimeError>(py),
            "cleanup-only error maps to a runtime error"
        );
        assert!(
            cleanup_only.cause(py).is_none(),
            "cleanup-only error has no Python cause"
        );
        assert!(
            cleanup_only
                .value(py)
                .to_string()
                .contains("cleanup python failure"),
            "cleanup-only error includes the cleanup failure in its message"
        );
    });
}
