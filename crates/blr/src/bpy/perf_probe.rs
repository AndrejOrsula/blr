//! Measurement helper for `BLR-PERF-05`, separating dynamic lookup from operator execution.
//!
//! Compiled only under `--cfg blr_perf_probe`; its timing helps determine whether resolution
//! caching could materially affect operator calls.

use crate::bpy;
use crate::domain::execution::{OperatorExecutionError, OperatorResult};
use crate::domain::{OperatorArguments, OperatorOutcome, OperatorOutcomePolicy};
use crate::foundation::result::Result;
use crate::runtime::{SessionAccess, operator};
use pyo3::Python;
use pyo3::prelude::{Bound, PyAny};
use pyo3::types::PyDict;

/// Only the dynamic lookup a call performs: `bpy` -> `ops` -> module -> operator.
pub fn resolve_only<'py>(
    access: SessionAccess<'_, 'py>,
    module: &str,
    op: &str,
) -> OperatorResult<Bound<'py, PyAny>> {
    operator::resolve_operator(
        access
            .checked_python()
            .map_err(OperatorExecutionError::preflight_adapter)?,
        module,
        op,
    )
}

/// Calls an already resolved Blender operator, including the production invalidation fence.
///
/// Resolution and status parsing deliberately stay outside this function so the probe can account
/// for the dispatch boundary independently while retaining production adapter errors.
pub fn call_resolved<'py>(
    access: SessionAccess<'_, 'py>,
    function: &Bound<'py, PyAny>,
    kwargs: &Bound<'py, PyDict>,
) -> OperatorResult<Bound<'py, PyAny>> {
    let _py = access
        .checked_python()
        .map_err(OperatorExecutionError::preflight_adapter)?;
    operator::call_resolved_operator(function, kwargs)
}

/// Parses one operator status set and applies the production `FinishedOnly` policy.
pub fn outcome_only<'py>(
    access: SessionAccess<'_, 'py>,
    value: &Bound<'py, PyAny>,
) -> OperatorResult<OperatorOutcome> {
    let _py = access
        .checked_python()
        .map_err(OperatorExecutionError::preflight_adapter)?;
    let outcome =
        operator::parse_operator_outcome(value).map_err(OperatorExecutionError::Outcome)?;
    outcome
        .enforce(OperatorOutcomePolicy::FinishedOnly)
        .map_err(OperatorExecutionError::Outcome)?;
    Ok(outcome)
}

/// Converts domain arguments through the production Python kwargs adapter.
pub fn kwargs_only<'py>(
    access: SessionAccess<'_, 'py>,
    arguments: &OperatorArguments,
) -> Result<Bound<'py, PyDict>> {
    bpy::arguments_to_kwargs(
        access
            .checked_python()
            .map_err(OperatorExecutionError::preflight_adapter)?,
        arguments,
    )
}

/// The whole production dispatch: resolve, call, and parse the status set.
pub fn full_call<'py>(
    py: Python<'py>,
    module: &str,
    op: &str,
    kwargs: &Bound<'py, PyDict>,
) -> Result<OperatorOutcome> {
    operator::ops_call(py, module, op, kwargs)
}
