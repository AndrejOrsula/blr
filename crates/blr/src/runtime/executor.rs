//! Wire-neutral operator execution contract.
//!
//! The domain model defines the failure and result types, which this module re-exports.

pub use crate::domain::execution::{OperatorExecutionError, OperatorResult};
use crate::domain::{OperatorOutcome, OperatorRequest};

/// Executes wire-neutral Blender operator requests.
///
/// Implementations dispatch requests and do not enforce a policy. Callers that accept untrusted
/// requests must apply an allowlist before execution (see
/// [`crate::runtime::BlenderOperatorExecutor`]).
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
