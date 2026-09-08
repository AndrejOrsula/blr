//! Error type for `blr` operations.
use crate::runtime::{OperatorExecutionError, OperatorExecutionPhase};
use std::thread::ThreadId;
use thiserror::Error;

/// Error type returned by fallible `blr` operations.
#[derive(Error, Debug)]
pub enum BlError {
    /// A required `derive_builder`-generated builder field was not set before building.
    #[error(transparent)]
    BuilderUninitializedFieldError(#[from] derive_builder::UninitializedFieldError),

    /// A required external dependency (e.g. `bpy` module or the Blender binary) was not found
    /// or does not meet the version requirement.
    #[error("Dependency error: {0}")]
    DependencyError(String),

    /// An I/O error from the standard library.
    #[error(transparent)]
    IoError(#[from] std::io::Error),

    /// A Python-level error propagated via `pyo3`.
    #[error(transparent)]
    PyError(#[from] pyo3::PyErr),

    /// A type mismatch or invalid downcast.
    #[error("Type error: {0}")]
    TypeError(String),

    /// A resource was used after its explicit cleanup completed.
    #[error("Resource `{resource}` is already closed")]
    ResourceClosed {
        /// Stable resource name included in diagnostics.
        resource: &'static str,
    },

    /// A thread-affine resource was used from a different owner thread.
    #[error(
        "Resource `{resource}` belongs to thread {owner:?}, but the current thread is {current:?}"
    )]
    WrongOwner {
        /// Stable resource name included in diagnostics.
        resource: &'static str,
        /// Thread which created the resource.
        owner: ThreadId,
        /// Thread which attempted the operation.
        current: ThreadId,
    },

    /// A safe operation cannot access its expected Blender document generation.
    ///
    /// Document-bound handles report the generation they captured. Session-level access attempted
    /// while no usable generation exists uses `expected_epoch == 0` as an explicit sentinel;
    /// document epochs themselves never use zero.
    #[error(
        "stale Blender document handle: expected epoch {expected_epoch}, current epoch {actual_epoch:?}"
    )]
    StaleDocument {
        /// Captured document generation, or zero for session-level access with no usable epoch.
        expected_epoch: u64,
        /// Current generation, or `None` while a document transition is in progress or failed.
        actual_epoch: Option<u64>,
    },

    /// Both the primary operation and its mandatory cleanup failed.
    #[error("primary operation failed: {primary}; cleanup also failed: {cleanup}")]
    PrimaryAndCleanup {
        /// Error from the primary operation.
        primary: Box<Self>,
        /// Error from mandatory cleanup.
        cleanup: Box<Self>,
    },

    /// A Blender mutation failed after some irreversible steps had already completed.
    #[error("{operation} failed after {completed_steps} completed mutation step(s): {source}")]
    PartialMutation {
        /// Stable operation name included in diagnostics.
        operation: &'static str,
        /// Number of mutation steps known to have completed before the failure.
        completed_steps: usize,
        /// Error which stopped the remaining mutation steps.
        #[source]
        source: Box<Self>,
    },

    /// An invalid value was provided or returned by `bpy`.
    #[error("Value error: {0}")]
    ValueError(String),
}

/// Converts an operator failure while retaining whether the production adapter had reached the
/// invocation boundary.
///
/// The phase marker is private to the runtime. An unmarked adapter error is produced by a custom
/// [`crate::runtime::OperatorExecutor`], whose point of failure is unknown; it is therefore
/// conservatively reported as a partial mutation. The original [`BlError`] or [`pyo3::PyErr`]
/// remains the nested source instead of being flattened into a string.
pub(crate) fn operator_execution_error(
    operation: &'static str,
    error: OperatorExecutionError,
) -> BlError {
    match error {
        OperatorExecutionError::Adapter(error) => {
            let (phase, error) = OperatorExecutionError::adapter_parts(error);
            let error = adapter_error(error);
            match phase {
                OperatorExecutionPhase::Preflight => error,
                OperatorExecutionPhase::Dispatched | OperatorExecutionPhase::Unknown => {
                    partial_operator_error(operation, error)
                }
            }
        }
        OperatorExecutionError::Outcome(error) => {
            partial_operator_error(operation, BlError::ValueError(error.to_string()))
        }
    }
}

fn adapter_error(error: Box<dyn std::error::Error + 'static>) -> BlError {
    match error.downcast::<BlError>() {
        Ok(error) => *error,
        Err(error) => match error.downcast::<pyo3::PyErr>() {
            Ok(error) => BlError::PyError(*error),
            Err(error) => BlError::DependencyError(format!("Operator adapter failed: {error}")),
        },
    }
}

fn partial_operator_error(operation: &'static str, source: BlError) -> BlError {
    if matches!(&source, BlError::PartialMutation { .. }) {
        source
    } else {
        BlError::PartialMutation {
            operation,
            completed_steps: 0,
            source: Box::new(source),
        }
    }
}

impl From<OperatorExecutionError> for BlError {
    fn from(error: OperatorExecutionError) -> Self {
        operator_execution_error("Blender operator", error)
    }
}

impl From<BlError> for pyo3::PyErr {
    fn from(e: BlError) -> Self {
        match e {
            BlError::BuilderUninitializedFieldError(e) => {
                pyo3::exceptions::PyValueError::new_err(e.to_string())
            }
            BlError::DependencyError(e) => pyo3::exceptions::PyImportError::new_err(e),
            BlError::IoError(e) => pyo3::exceptions::PyIOError::new_err(e),
            BlError::PyError(e) => e,
            BlError::TypeError(e) => pyo3::exceptions::PyTypeError::new_err(e),
            BlError::ResourceClosed { resource } => pyo3::exceptions::PyRuntimeError::new_err(
                format!("Resource `{resource}` is already closed"),
            ),
            BlError::WrongOwner {
                resource,
                owner,
                current,
            } => pyo3::exceptions::PyRuntimeError::new_err(format!(
                "Resource `{resource}` belongs to thread {owner:?}, but the current thread is {current:?}"
            )),
            BlError::StaleDocument {
                expected_epoch,
                actual_epoch,
            } => pyo3::exceptions::PyRuntimeError::new_err(format!(
                "stale Blender document handle: expected epoch {expected_epoch}, current epoch {actual_epoch:?}"
            )),
            BlError::PrimaryAndCleanup { primary, cleanup } => {
                pyo3::exceptions::PyRuntimeError::new_err(format!(
                    "primary operation failed: {primary}; cleanup also failed: {cleanup}"
                ))
            }
            BlError::PartialMutation {
                operation,
                completed_steps,
                source,
            } => pyo3::exceptions::PyRuntimeError::new_err(format!(
                "{operation} failed after {completed_steps} completed mutation step(s): {source}"
            )),
            BlError::ValueError(e) => pyo3::exceptions::PyValueError::new_err(e),
        }
    }
}
