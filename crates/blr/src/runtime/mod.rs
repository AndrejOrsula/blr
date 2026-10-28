//! Runtime seams and production adapters for executing domain requests.
//!
//! Consumers can decorate or replace [`OperatorExecutor`] for recording, policy enforcement,
//! testing, or telemetry. [`BlenderOperatorExecutor`] is the production `PyO3` adapter.

mod blender_operator_executor;
mod executor;
pub(crate) mod invalidation;
pub(crate) mod operator;
mod session;

pub use blender_operator_executor::BlenderOperatorExecutor;
pub(crate) use blender_operator_executor::arguments_to_kwargs;
pub use executor::{OperatorExecutionError, OperatorExecutor, OperatorResult};
pub(crate) use invalidation::{
    DispatchOutcome, ensure_evaluated_mesh_registry_healthy, fenced, fenced_outcome,
};
pub(crate) use operator::{filepath_arg, ops_call, ops_call_neutral};
pub(crate) use session::bpy_version_raw;
pub(crate) use session::current_document_epoch;
pub(crate) use session::ensure_live_if_initialized;
pub(crate) use session::mark_runtime_poisoned;
pub use session::{BlenderSession, SessionAccess};
pub(crate) use session::{DocumentBinding, document_binding_if_initialized};
