//! Runtime seams and production adapters for executing domain requests.
//!
//! Consumers can decorate or replace [`OperatorExecutor`] for recording, policy enforcement,
//! testing, or telemetry. [`BlenderOperatorExecutor`] is the production `PyO3` adapter.

mod blender;
mod executor;
mod session;

pub use blender::BlenderOperatorExecutor;
pub(crate) use blender::arguments_to_kwargs;
pub(crate) use executor::OperatorExecutionPhase;
pub use executor::{OperatorExecutionError, OperatorExecutor, OperatorResult};
pub(crate) use session::current_document_epoch;
pub(crate) use session::ensure_live_if_initialized;
pub use session::{BlenderSession, SessionAccess};
pub(crate) use session::{DocumentBinding, document_binding_if_initialized};
