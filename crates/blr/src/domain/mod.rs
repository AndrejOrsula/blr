//! Wire-neutral domain values used to describe Blender work.
//!
//! This module deliberately has no PyO3 or generated-binding dependency. It is the first
//! extraction-ready slice for a future domain crate; runtime adapters consume these values at the
//! Python boundary.

mod operator;

pub use operator::{
    OperatorArguments, OperatorId, OperatorOutcome, OperatorOutcomeError, OperatorRequest,
    OperatorStatus, OperatorValue,
};

pub(crate) use operator::OperatorOutcomePolicy;
