//! Wire-neutral operator execution contract.

use crate::domain::{OperatorOutcome, OperatorOutcomeError, OperatorRequest};
use std::{error::Error, fmt};

/// Internal phase of the production operator adapter.
///
/// This is deliberately private to the hand layer. The public executor seam remains the small
/// `execute` method and its two existing error variants; the phase only tells the facade whether
/// an adapter error was proven to happen before invocation or may follow an invocation attempt.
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

impl fmt::Display for PhasedAdapterError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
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
/// Adapter failures stay boxed so a runtime can preserve its native error type at the facade
/// boundary. Outcome failures remain in the wire-neutral domain model.
#[derive(Debug)]
pub enum OperatorExecutionError {
    /// An adapter or runtime failure that is not part of the domain outcome model.
    Adapter(Box<dyn Error + 'static>),
    /// A parsed operator outcome rejected by the executor or its caller's policy.
    Outcome(OperatorOutcomeError),
}

impl OperatorExecutionError {
    /// Wraps an adapter error proven to have happened before operator invocation.
    pub(crate) fn preflight_adapter<E>(source: E) -> Self
    where
        E: Error + 'static,
    {
        Self::Adapter(Box::new(PhasedAdapterError::new(
            OperatorExecutionPhase::Preflight,
            Box::new(source),
        )))
    }

    /// Wraps an adapter error returned after operator invocation was attempted.
    pub(crate) fn dispatched_adapter<E>(source: E) -> Self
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
pub type OperatorResult<T> = std::result::Result<T, OperatorExecutionError>;

impl fmt::Display for OperatorExecutionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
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
pub trait OperatorExecutor {
    /// Executes one request and returns Blender's parsed status outcome.
    fn execute(&mut self, request: &OperatorRequest) -> OperatorResult<OperatorOutcome>;
}
