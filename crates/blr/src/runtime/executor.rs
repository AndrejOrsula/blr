//! Wire-neutral operator execution contract.
//!
//! The seam's failure and result types live in the domain model and are re-exported here.

pub use crate::domain::execution::{OperatorExecutionError, OperatorResult};
use crate::domain::{OperatorOutcome, OperatorRequest};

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
