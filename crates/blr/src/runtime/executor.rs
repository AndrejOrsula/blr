//! Wire-neutral operator execution contract.

use crate::domain::{OperatorOutcome, OperatorOutcomeError, OperatorRequest};
use std::error::Error;
use std::fmt::{self, Display, Formatter};

/// Internal phase of the production operator adapter.
///
/// The phase is encoded in adapter errors returned through the public executor seam. It tells the
/// facade whether a custom adapter certifies failure before invocation or may have attempted
/// invocation; it does not classify the surrounding operation's other effects.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OperatorExecutionPhase {
    /// Lookup, keyword conversion, or other preflight validation completed before invocation.
    Preflight,
    /// The operator call was attempted, so Blender state may have changed before an error.
    Dispatched,
    /// A custom adapter returned an unclassified adapter error.
    Unknown,
}

/// Adapter error carrying the private phase without changing the public error enum.
#[derive(Debug)]
pub(crate) struct PhasedAdapterError {
    phase: OperatorExecutionPhase,
    source: Box<dyn Error + 'static>,
}

impl PhasedAdapterError {
    fn new(phase: OperatorExecutionPhase, source: Box<dyn Error + 'static>) -> Self {
        Self { phase, source }
    }

    fn into_parts(self) -> (OperatorExecutionPhase, Box<dyn Error + 'static>) {
        (self.phase, self.source)
    }
}

impl Display for PhasedAdapterError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        self.source.fmt(formatter)
    }
}

impl Error for PhasedAdapterError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(self.source.as_ref())
    }
}

/// Failure returned by an operator executor.
///
/// Adapter failures cross the seam as boxed errors. At the `BlError` facade, `BlError` and
/// `pyo3::PyErr` adapter errors retain their concrete types; other adapter errors are rendered
/// into `BlError::DependencyError`, preserving their diagnostic text but not their concrete type.
/// Outcome failures remain in the wire-neutral domain model.
#[must_use]
#[derive(Debug)]
pub enum OperatorExecutionError {
    /// An adapter or runtime failure that is not part of the domain outcome model.
    ///
    /// The concrete type is available here. Facades preserve `BlError` and `pyo3::PyErr`; other
    /// errors become diagnostic text in `BlError::DependencyError` when converted to `BlError`.
    Adapter(Box<dyn Error + 'static>),
    /// A parsed operator outcome rejected by the executor or its caller's policy.
    Outcome(OperatorOutcomeError),
}

impl OperatorExecutionError {
    /// Stable tracing category that never renders adapter-controlled diagnostic text.
    pub(crate) fn tracing_category(&self) -> &'static str {
        match self {
            Self::Adapter(_) => "adapter",
            Self::Outcome(_) => "outcome",
        }
    }

    /// Wraps an adapter error that this adapter can prove occurred before operator invocation.
    ///
    /// The adapter is responsible for this guarantee. Misclassifying an invoked operator as
    /// preflight can cause the facade to return an ordinary error where it would otherwise report
    /// a partial mutation. This only describes this executor call; it does not prove that retrying
    /// a larger operation is safe.
    pub fn preflight_adapter<E>(source: E) -> Self
    where
        E: Error + 'static,
    {
        Self::Adapter(Box::new(PhasedAdapterError::new(
            OperatorExecutionPhase::Preflight,
            Box::new(source),
        )))
    }

    /// Wraps an adapter error returned after operator invocation was attempted.
    ///
    /// Use this when the operator may have changed Blender state before reporting the error.
    pub fn dispatched_adapter<E>(source: E) -> Self
    where
        E: Error + 'static,
    {
        Self::Adapter(Box::new(PhasedAdapterError::new(
            OperatorExecutionPhase::Dispatched,
            Box::new(source),
        )))
    }

    /// Splits the private production marker from a public adapter error.
    pub(crate) fn adapter_parts(
        source: Box<dyn Error + 'static>,
    ) -> (OperatorExecutionPhase, Box<dyn Error + 'static>) {
        match source.downcast::<PhasedAdapterError>() {
            Ok(source) => source.into_parts(),
            Err(source) => (OperatorExecutionPhase::Unknown, source),
        }
    }
}

/// Result returned by the object-safe operator execution seam.
pub type OperatorResult<T> = Result<T, OperatorExecutionError>;

impl Display for OperatorExecutionError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Adapter(error) => write!(formatter, "operator adapter failed: {error}"),
            Self::Outcome(error) => error.fmt(formatter),
        }
    }
}

impl Error for OperatorExecutionError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Adapter(error) => Some(error.as_ref()),
            Self::Outcome(error) => Some(error),
        }
    }
}

/// Executes wire-neutral Blender operator requests.
///
/// Implementations are execution seams, not policy filters; callers that accept untrusted requests
/// own the allowlist (see [`crate::runtime::BlenderOperatorExecutor`]).
pub trait OperatorExecutor {
    /// Executes one request and returns Blender's parsed status outcome.
    ///
    /// # Errors
    ///
    /// Returns [`OperatorExecutionError::Adapter`] when the adapter or runtime fails; wrap a
    /// failure proven to precede invocation with [`OperatorExecutionError::preflight_adapter`] and
    /// one that may follow it with [`OperatorExecutionError::dispatched_adapter`]. Returns
    /// [`OperatorExecutionError::Outcome`] when the parsed outcome is rejected by the executor's
    /// policy.
    fn execute(&mut self, request: &OperatorRequest) -> OperatorResult<OperatorOutcome>;
}
