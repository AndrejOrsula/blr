//! Runtime adapters for executing domain requests.
//!
//! [`OperatorExecutor`] supports custom adapters for recording, policy, tests, and telemetry.
//! [`BlenderOperatorExecutor`] dispatches through `PyO3`.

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
pub use session::{BlenderSession, SessionAccess};
pub(crate) use session::{
    DocumentBinding, bpy_version_raw, current_document_epoch, document_binding_if_initialized,
    ensure_live_if_initialized, mark_runtime_poisoned,
};
