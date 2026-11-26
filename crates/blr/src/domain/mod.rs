//! Values for describing Blender work without depending on Python or generated bindings.
//!
//! Runtime adapters convert these values at the Python boundary.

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
