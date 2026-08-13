//! Wire-neutral operator execution contract.

use crate::domain::{OperatorOutcome, OperatorOutcomeError, OperatorRequest};
use std::{error::Error, fmt};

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
