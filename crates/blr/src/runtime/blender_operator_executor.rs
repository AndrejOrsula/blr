//! `PyO3` adapter for wire-neutral operator requests.
//!
//! The adapter calls the runtime-owned dynamic dispatch in [`super::operator`]; [`crate::runtime`]
//! re-exports it at its public `blr::runtime::BlenderOperatorExecutor` path.

use super::operator::{filepath_arg, ops_call_neutral};
use super::{OperatorExecutor, SessionAccess};
use crate::domain::execution::{OperatorExecutionError, OperatorResult};
use crate::domain::{OperatorArguments, OperatorOutcome, OperatorRequest, OperatorValue};
use crate::foundation::result::Result;
use pyo3::prelude::{Bound, Python};
use pyo3::types::PyDict;

/// Production [`OperatorExecutor`] backed by Blender's embedded Python runtime.
///
/// # Security
///
/// Not a policy filter: it dispatches any `bpy.ops` operator the request names, with arbitrary
/// keyword arguments. Validate requests built from untrusted input against your own allowlist
/// first.
#[derive(Debug)]
pub struct BlenderOperatorExecutor<'session, 'py> {
    access: SessionAccess<'session, 'py>,
}

impl<'session, 'py> BlenderOperatorExecutor<'session, 'py> {
    /// Creates an executor bound to an owner-checked session access.
    #[must_use]
    pub const fn new(access: SessionAccess<'session, 'py>) -> Self {
        Self { access }
    }
}

impl OperatorExecutor for BlenderOperatorExecutor<'_, '_> {
    fn execute(&mut self, request: &OperatorRequest) -> OperatorResult<OperatorOutcome> {
        let py = self
            .access
            .checked_python()
            .map_err(OperatorExecutionError::preflight_adapter)?;
        let operator = request.operator();
        let span = tracing::info_span!(
            "blr.operator.execute",
            backend = "blender",
            bpy_module = operator.module(),
            bpy_operator = operator.name(),
            argument_count = request.arguments().len(),
        );
        let _entered = span.enter();
        let kwargs = arguments_to_kwargs(py, request.arguments())
            .map_err(OperatorExecutionError::preflight_adapter)?;
        self.access
            .ensure_live()
            .map_err(OperatorExecutionError::preflight_adapter)?;
        ops_call_neutral(py, operator.module(), operator.name(), &kwargs)
    }
}

/// Converts domain arguments into the Python kwargs dictionary required by `bpy.ops`.
pub(crate) fn arguments_to_kwargs<'py>(
    py: Python<'py>,
    arguments: &OperatorArguments,
) -> Result<Bound<'py, PyDict>> {
    use pyo3::types::PyDictMethods;

    let kwargs = PyDict::new(py);
    for (name, value) in arguments {
        match value {
            OperatorValue::Bool(value) => kwargs.set_item(name, *value)?,
            OperatorValue::Signed(value) => kwargs.set_item(name, *value)?,
            OperatorValue::Unsigned(value) => kwargs.set_item(name, *value)?,
            OperatorValue::Float(value) => kwargs.set_item(name, *value)?,
            OperatorValue::String(value) => kwargs.set_item(name, value)?,
            OperatorValue::StringSet(value) => kwargs.set_item(name, value)?,
            OperatorValue::Path(value) => kwargs.set_item(name, filepath_arg(value)?)?,
        }
    }
    Ok(kwargs)
}
