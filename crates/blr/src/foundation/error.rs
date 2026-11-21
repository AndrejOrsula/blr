//! Error type for `blr` operations.
use crate::domain::OperatorOutcomeError;
use crate::domain::execution::{OperatorExecutionError, OperatorExecutionPhase};
use derive_builder::UninitializedFieldError;
use pyo3::PyErr;
use pyo3::exceptions::{PyIOError, PyRuntimeError, PyTypeError, PyValueError};
use std::fmt::{Display, Formatter, Result as FmtResult};
use std::thread::ThreadId;
use std::{error, io, iter};
use thiserror::Error;

/// Stable classification of a [`BlError`] variant.
///
/// A kind identifies the error shape only. It does not prove that an operation made no changes
/// or that retrying it is safe.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[must_use]
pub enum BlErrorKind {
    /// A required builder field was missing.
    BuilderUninitializedFieldError,
    /// A required external dependency was unavailable or incompatible.
    DependencyError,
    /// An I/O operation failed.
    IoError,
    /// A Python-level operation failed.
    PyError,
    /// A type mismatch or invalid downcast occurred.
    TypeError,
    /// A resource had already been closed.
    ResourceClosed,
    /// A thread-affine resource was accessed from a different thread.
    WrongOwner,
    /// The expected Blender document generation was unavailable.
    StaleDocument,
    /// Both a primary operation and mandatory cleanup failed.
    PrimaryAndCleanup,
    /// An operation failed and subsequent validation also found invalid state.
    PrimaryAndValidation,
    /// A mutation failed after its effects became uncertain or prior steps completed.
    PartialMutation,
    /// An operator returned a parsed outcome rejected by policy.
    OperatorOutcome,
    /// An operator adapter failed with an error type `blr` does not recognise.
    OperatorAdapter,
    /// An invalid value was provided or returned by `bpy`.
    ValueError,
}

/// Error type returned by fallible `blr` operations.
///
/// The enum is `#[non_exhaustive]`, like [`BlErrorKind`]: new failure shapes can be added without
/// a breaking release, so a `match` outside `blr` needs a wildcard arm.
#[must_use]
#[non_exhaustive]
#[derive(Error, Debug)]
pub enum BlError {
    /// A required `derive_builder`-generated builder field was not set before building.
    #[error(transparent)]
    BuilderUninitializedFieldError(#[from] UninitializedFieldError),

    /// A required external dependency (e.g. `bpy` module or the Blender binary) was not found
    /// or does not meet the version requirement.
    #[error("Dependency error: {0}")]
    DependencyError(String),

    /// An I/O error from the standard library.
    #[error(transparent)]
    IoError(#[from] io::Error),

    /// A Python-level error propagated via `pyo3`.
    #[error(transparent)]
    PyError(#[from] PyErr),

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
        #[source]
        primary: Box<Self>,
        /// Error from mandatory cleanup.
        cleanup: Box<Self>,
    },

    /// The operation failed and subsequent state validation also failed.
    #[error("operation failed: {primary}; state validation failed: {validation}")]
    PrimaryAndValidation {
        /// Error from the operation itself.
        #[source]
        primary: Box<Self>,
        /// Error proving that the resulting state failed validation.
        validation: Box<Self>,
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

    /// A Blender operator returned a parsed outcome rejected by its caller's policy.
    ///
    /// The display text matches the former `ValueError` representation so existing diagnostics
    /// remain stable while callers can inspect the precise outcome.
    #[error("Value error: {0}")]
    OperatorOutcome(#[source] OperatorOutcomeError),

    /// An operator adapter failed with an error type other than [`BlError`] or [`PyErr`].
    ///
    /// The adapter's diagnostic chain stays available through [`std::error::Error::source`]. The
    /// display text matches the former `DependencyError` representation so existing diagnostics
    /// remain stable.
    #[error("Dependency error: Operator adapter failed: {0}")]
    OperatorAdapter(#[source] OperatorAdapterError),

    /// An invalid value was provided or returned by `bpy`.
    #[error("Value error: {0}")]
    ValueError(String),
}

impl BlError {
    /// Returns the stable variant category for this error.
    ///
    /// The category does not imply whether an operation mutated Blender state or whether retry
    /// is safe. Inspect [`Self::causes`] and the operation's contract for those details.
    pub fn kind(&self) -> BlErrorKind {
        match self {
            Self::BuilderUninitializedFieldError(_) => BlErrorKind::BuilderUninitializedFieldError,
            Self::DependencyError(_) => BlErrorKind::DependencyError,
            Self::IoError(_) => BlErrorKind::IoError,
            Self::PyError(_) => BlErrorKind::PyError,
            Self::TypeError(_) => BlErrorKind::TypeError,
            Self::ResourceClosed { .. } => BlErrorKind::ResourceClosed,
            Self::WrongOwner { .. } => BlErrorKind::WrongOwner,
            Self::StaleDocument { .. } => BlErrorKind::StaleDocument,
            Self::PrimaryAndCleanup { .. } => BlErrorKind::PrimaryAndCleanup,
            Self::PrimaryAndValidation { .. } => BlErrorKind::PrimaryAndValidation,
            Self::PartialMutation { .. } => BlErrorKind::PartialMutation,
            Self::OperatorOutcome(_) => BlErrorKind::OperatorOutcome,
            Self::OperatorAdapter(_) => BlErrorKind::OperatorAdapter,
            Self::ValueError(_) => BlErrorKind::ValueError,
        }
    }

    /// Iterates over nested [`BlError`] causes in depth-first, primary-first order.
    ///
    /// The iterator excludes `self`. For paired errors, it visits the primary branch before the
    /// cleanup or validation branch; for [`Self::PartialMutation`], it visits the nested source.
    /// Errors stored as non-`BlError` sources, such as the typed operator outcome, remain
    /// available through [`std::error::Error::source`].
    pub fn causes(&self) -> impl Iterator<Item = &Self> {
        let mut pending = Vec::new();
        push_bl_error_children(self, &mut pending);

        iter::from_fn(move || {
            let error = pending.pop()?;
            push_bl_error_children(error, &mut pending);
            Some(error)
        })
    }

    /// Stable category for tracing. This intentionally excludes the rendered error message,
    /// which may contain caller-controlled paths or other sensitive details.
    pub(crate) fn tracing_category(&self) -> &'static str {
        match self {
            Self::BuilderUninitializedFieldError(_) => "builder",
            // Adapter failures keep the category they had before their typed variant existed.
            Self::DependencyError(_) | Self::OperatorAdapter(_) => "dependency",
            Self::IoError(_) => "io",
            Self::PyError(_) => "python",
            Self::TypeError(_) => "type",
            Self::ResourceClosed { .. } => "resource_closed",
            Self::WrongOwner { .. } => "wrong_owner",
            Self::StaleDocument { .. } => "stale_document",
            Self::PrimaryAndCleanup { .. } => "primary_and_cleanup",
            Self::PrimaryAndValidation { .. } => "primary_and_validation",
            Self::PartialMutation { .. } => "partial_mutation",
            Self::OperatorOutcome(_) | Self::ValueError(_) => "value",
        }
    }
}

/// Diagnostic snapshot of an operator adapter error whose concrete type `blr` does not recognise.
///
/// [`OperatorExecutionError::Adapter`] boxes errors that need not be `Send` or `Sync`, while
/// [`BlError`] is both, so the facade cannot keep the adapter's value itself. The snapshot keeps
/// the adapter error's display text and, through [`std::error::Error::source`], the display text
/// of each error in its source chain, in order. Applications that need the concrete type should
/// inspect [`OperatorExecutionError`] before converting it to [`BlError`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OperatorAdapterError {
    message: String,
    source: Option<Box<Self>>,
}

impl OperatorAdapterError {
    /// Bounds snapshotting of pathological or cyclic `source()` chains.
    const MAX_CHAIN: usize = 64;

    fn capture(error: &(dyn error::Error + 'static)) -> Self {
        let mut source_messages = Vec::new();
        let mut current = error.source();
        while let Some(source) = current {
            if source_messages.len() + 1 == Self::MAX_CHAIN {
                break;
            }
            source_messages.push(source.to_string());
            current = source.source();
        }
        let mut source = None;
        while let Some(message) = source_messages.pop() {
            source = Some(Box::new(Self { message, source }));
        }
        Self {
            message: error.to_string(),
            source,
        }
    }

    /// The adapter error's display text.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl Display for OperatorAdapterError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> FmtResult {
        formatter.write_str(&self.message)
    }
}

impl error::Error for OperatorAdapterError {
    fn source(&self) -> Option<&(dyn error::Error + 'static)> {
        self.source
            .as_deref()
            .map(|source| source as &(dyn error::Error + 'static))
    }
}

fn push_bl_error_children<'a>(error: &'a BlError, pending: &mut Vec<&'a BlError>) {
    match error {
        BlError::PrimaryAndCleanup { primary, cleanup } => {
            pending.push(cleanup.as_ref());
            pending.push(primary.as_ref());
        }
        BlError::PrimaryAndValidation {
            primary,
            validation,
        } => {
            pending.push(validation.as_ref());
            pending.push(primary.as_ref());
        }
        BlError::PartialMutation { source, .. } => pending.push(source.as_ref()),
        BlError::BuilderUninitializedFieldError(_)
        | BlError::DependencyError(_)
        | BlError::IoError(_)
        | BlError::PyError(_)
        | BlError::TypeError(_)
        | BlError::ResourceClosed { .. }
        | BlError::WrongOwner { .. }
        | BlError::StaleDocument { .. }
        | BlError::OperatorOutcome(_)
        | BlError::OperatorAdapter(_)
        | BlError::ValueError(_) => {}
    }
}

/// Converts an operator failure while retaining whether the production adapter had reached the
/// invocation boundary.
///
/// The phase marker remains private to the runtime and is encoded by the public adapter
/// constructors. An adapter error created directly with [`OperatorExecutionError::Adapter`] has
/// an unknown phase and is conservatively reported as a partial mutation. The original
/// [`BlError`] or [`pyo3::PyErr`] remains the nested source instead of being flattened into a
/// string; any other adapter error becomes [`BlError::OperatorAdapter`] with its source chain.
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
            partial_operator_error(operation, BlError::OperatorOutcome(error))
        }
    }
}

fn adapter_error(error: Box<dyn error::Error + 'static>) -> BlError {
    match error.downcast::<BlError>() {
        Ok(error) => *error,
        Err(error) => match error.downcast::<PyErr>() {
            Ok(error) => BlError::PyError(*error),
            Err(error) => BlError::OperatorAdapter(OperatorAdapterError::capture(error.as_ref())),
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

impl BlError {
    /// The Python exception for this error, without consuming it.
    ///
    /// This is the one mapping for every Python-facing path: [`From<BlError> for PyErr`] and the
    /// exception a Rust-owned context-manager body passes to `__exit__`. A `PyError` keeps its
    /// original type, value and traceback. A composite error whose primary failure is a Python
    /// exception chains that exception as `__cause__`; a cleanup failure is reported in the
    /// message only, because it is not what caused the primary failure.
    pub(crate) fn to_py_err(&self) -> PyErr {
        match self {
            Self::BuilderUninitializedFieldError(e) => PyValueError::new_err(e.to_string()),
            Self::DependencyError(e) => PyRuntimeError::new_err(e.clone()),
            Self::IoError(e) => PyIOError::new_err(e.to_string()),
            Self::PyError(e) => pyo3::Python::attach(|py| e.clone_ref(py)),
            Self::TypeError(e) => PyTypeError::new_err(e.clone()),
            Self::ResourceClosed { resource } => {
                PyRuntimeError::new_err(format!("Resource `{resource}` is already closed"))
            }
            Self::WrongOwner {
                resource,
                owner,
                current,
            } => PyRuntimeError::new_err(format!(
                "Resource `{resource}` belongs to thread {owner:?}, but the current thread is {current:?}"
            )),
            Self::StaleDocument {
                expected_epoch,
                actual_epoch,
            } => PyRuntimeError::new_err(format!(
                "stale Blender document handle: expected epoch {expected_epoch}, current epoch {actual_epoch:?}"
            )),
            Self::PrimaryAndCleanup { primary, cleanup } => with_python_cause(
                PyRuntimeError::new_err(format!(
                    "primary operation failed: {primary}; cleanup also failed: {cleanup}"
                )),
                nested_python_error(primary),
            ),
            Self::PrimaryAndValidation {
                primary,
                validation,
            } => PyRuntimeError::new_err(format!(
                "operation failed: {primary}; state validation failed: {validation}"
            )),
            Self::PartialMutation {
                operation,
                completed_steps,
                source,
            } => with_python_cause(
                PyRuntimeError::new_err(format!(
                    "{operation} failed after {completed_steps} completed mutation step(s): {source}"
                )),
                nested_python_error(source),
            ),
            Self::OperatorOutcome(e) => PyValueError::new_err(e.to_string()),
            Self::OperatorAdapter(e) => {
                PyRuntimeError::new_err(format!("Operator adapter failed: {e}"))
            }
            Self::ValueError(e) => PyValueError::new_err(e.clone()),
        }
    }
}

impl From<BlError> for PyErr {
    fn from(e: BlError) -> Self {
        match e {
            BlError::PyError(e) => e,
            other @ (BlError::BuilderUninitializedFieldError(_)
            | BlError::DependencyError(_)
            | BlError::IoError(_)
            | BlError::TypeError(_)
            | BlError::ResourceClosed { .. }
            | BlError::WrongOwner { .. }
            | BlError::StaleDocument { .. }
            | BlError::PrimaryAndCleanup { .. }
            | BlError::PrimaryAndValidation { .. }
            | BlError::PartialMutation { .. }
            | BlError::OperatorOutcome(_)
            | BlError::OperatorAdapter(_)
            | BlError::ValueError(_)) => other.to_py_err(),
        }
    }
}

fn nested_python_error(error: &BlError) -> Option<&PyErr> {
    match error {
        BlError::PyError(error) => Some(error),
        BlError::PrimaryAndCleanup { primary, .. } => nested_python_error(primary),
        BlError::PartialMutation { source, .. } => nested_python_error(source),
        BlError::BuilderUninitializedFieldError(_)
        | BlError::DependencyError(_)
        | BlError::IoError(_)
        | BlError::TypeError(_)
        | BlError::ResourceClosed { .. }
        | BlError::WrongOwner { .. }
        | BlError::StaleDocument { .. }
        | BlError::PrimaryAndValidation { .. }
        | BlError::OperatorOutcome(_)
        | BlError::OperatorAdapter(_)
        | BlError::ValueError(_) => None,
    }
}

fn with_python_cause(error: PyErr, cause: Option<&PyErr>) -> PyErr {
    if let Some(cause) = cause {
        pyo3::Python::attach(|py| error.set_cause(py, Some(cause.clone_ref(py))));
    }
    error
}
