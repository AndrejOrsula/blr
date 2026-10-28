//! Wire-neutral domain values used to describe Blender work.
//!
//! This module deliberately has no `PyO3` or generated-binding dependency. It is the first
//! extraction-ready slice for a future domain crate; runtime adapters consume these values at the
//! Python boundary.

pub(crate) mod execution;
mod operator;
mod primitives;
mod scene;

pub use operator::{
    OperatorArguments, OperatorArgumentsIter, OperatorId, OperatorOutcome, OperatorOutcomeError,
    OperatorRequest, OperatorStatus, OperatorValue,
};

pub(crate) use operator::OperatorOutcomePolicy;

pub use primitives::{MeshPrimitive, PrimitiveFill, PrimitivePlacement, TorusRadii};
pub use scene::{MeshRecipe, RecipeError, SceneRecipe};
