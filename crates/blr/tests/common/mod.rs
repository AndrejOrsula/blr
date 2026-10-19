//! Helpers shared by the `crates/blr/tests/*.rs` integration-test crates.
//!
//! Cargo compiles every top-level `tests/*.rs` file as its own crate and never treats a
//! `tests/<dir>/mod.rs` file as a test target, so a test opts in with a plain `mod common;`.
//! The live runners discover only top-level files, so this module adds no live inventory.
//! It holds the repository-path, RNA-identity and `bpy.ops` restoration helpers that the test
//! files previously each redeclared, the recording [`OperatorExecutor`] used by host facade
//! tests, and the fixture-completion check used by the repository contract tests.
#![allow(
    dead_code,
    reason = "each integration-test crate compiles this module and uses only the helpers it needs"
)]

use blr::{
    BlResult,
    domain::{OperatorOutcome, OperatorRequest},
    pyo3::{intern, prelude::*},
    runtime::{OperatorExecutionError, OperatorExecutor, OperatorResult},
};
use std::{fs, path::PathBuf, process::Output};

/// The repository root, two levels above this crate's manifest directory.
pub fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repository root above crates/blr")
}

/// Reads a repository-relative UTF-8 file, panicking with its path on failure.
pub fn read(relative: &str) -> String {
    let path = repo_root().join(relative);
    fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()))
}

/// Asserts that a repository fixture both exited successfully and printed `marker` as one
/// complete stdout line.
///
/// Exit status alone is not evidence: a launcher that exits 0 without running the fixture body
/// would pass it. Every fixture prints its own completion line only after its last check.
pub fn assert_fixture_passed(output: &Output, fixture: &str, marker: &str) {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "{fixture} failed ({}):\n--- stdout ---\n{stdout}--- stderr ---\n{stderr}",
        output.status,
    );
    assert!(
        stdout.lines().any(|line| line == marker),
        "{fixture} exited successfully without its completion marker {marker:?}:\n--- stdout ---\n{stdout}--- stderr ---\n{stderr}",
    );
}

/// Blender's `as_pointer()` identity for an RNA value.
pub fn rna_pointer(value: &Bound<'_, PyAny>) -> BlResult<usize> {
    Ok(value
        .call_method0(intern!(value.py(), "as_pointer"))?
        .extract()?)
}

/// Reinstates the `bpy.ops` object captured before a test installed a failure-injecting proxy.
pub fn restore_ops(py: Python<'_>, original_ops: &Bound<'_, PyAny>) -> BlResult<()> {
    py.import(intern!(py, "bpy"))?
        .setattr(intern!(py, "ops"), original_ops)?;
    Ok(())
}

/// Host operator adapter that records every request and returns a configured result.
///
/// `error`, when set, is returned once for the next request; afterwards, and by default, every
/// request returns `outcome`.
pub struct RecordingOperatorExecutor {
    pub requests: Vec<OperatorRequest>,
    pub outcome: OperatorOutcome,
    pub error: Option<OperatorExecutionError>,
}

impl RecordingOperatorExecutor {
    /// An adapter whose next request fails with `error`.
    pub fn failing(error: OperatorExecutionError) -> Self {
        Self {
            error: Some(error),
            ..Self::default()
        }
    }

    /// An adapter that returns `outcome` for every request.
    pub fn returning(outcome: OperatorOutcome) -> Self {
        Self {
            outcome,
            ..Self::default()
        }
    }
}

impl Default for RecordingOperatorExecutor {
    fn default() -> Self {
        Self {
            requests: Vec::new(),
            outcome: OperatorOutcome::finished(),
            error: None,
        }
    }
}

impl OperatorExecutor for RecordingOperatorExecutor {
    fn execute(&mut self, request: &OperatorRequest) -> OperatorResult<OperatorOutcome> {
        self.requests.push(request.clone());
        if let Some(error) = self.error.take() {
            return Err(error);
        }
        Ok(self.outcome.clone())
    }
}
