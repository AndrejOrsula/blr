//! Helpers shared by the `crates/blr/tests/*.rs` integration-test crates.
//!
//! Cargo compiles every top-level `tests/*.rs` file as its own crate and never treats a
//! `tests/<dir>/mod.rs` file as a test target, so a test opts in with a plain `mod common;`.
//! The live runners discover only top-level files, so this module adds no live inventory.
//! It holds the repository-path, RNA-identity and `bpy.ops` restoration helpers that the test
//! files previously each redeclared, the recording [`OperatorExecutor`] used by host facade
//! tests, and the fixture-completion, fake-executable and clean-`bash` helpers used by the
//! repository contract tests.
#![allow(
    dead_code,
    reason = "each integration-test crate compiles this module and uses only the helpers it needs"
)]

use blr::BlResult;
use blr::domain::{OperatorOutcome, OperatorRequest};
use blr::pyo3::intern;
use blr::pyo3::prelude::{Bound, Python};
use blr::pyo3::types::PyAny;
use blr::runtime::{OperatorExecutionError, OperatorExecutor, OperatorResult};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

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

/// A `bash` command that inherits neither a startup file (`BASH_ENV`, `ENV`) nor `CDPATH`.
///
/// Either would let the runner's environment change what a repository fixture executes or which
/// directory its `cd` reaches, so the fixture's verdict would depend on the runner.
pub fn bash() -> Command {
    let mut command = Command::new("bash");
    command
        .env_remove("BASH_ENV")
        .env_remove("ENV")
        .env_remove("CDPATH");
    command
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

/// Creates the executable `path` holding `contents` without this process ever opening it for
/// writing.
///
/// Test threads spawn processes concurrently, and a child forked while this process holds a file
/// open for writing keeps that descriptor until its own `exec`. The kernel refuses to execute a
/// file that any process still has open for writing (`ETXTBSY`, "Text file busy"), so writing an
/// executable in-process races every sibling spawn. The bytes go to a staging file instead, and a
/// separate `install` process creates the executable from it: only that process, which has exited
/// before this returns, ever writes the executable's inode.
pub fn install_executable(path: &Path, contents: &str) {
    let mut staging = path.as_os_str().to_owned();
    staging.push(".staging");
    let staging = PathBuf::from(staging);
    fs::write(&staging, contents)
        .unwrap_or_else(|error| panic!("failed to stage {}: {error}", staging.display()));
    let status = Command::new("install")
        .args(["-m", "0755"])
        .arg(&staging)
        .arg(path)
        .status()
        .unwrap_or_else(|error| panic!("failed to spawn install for {}: {error}", path.display()));
    assert!(
        status.success(),
        "install failed to create {} ({status})",
        path.display()
    );
    fs::remove_file(&staging)
        .unwrap_or_else(|error| panic!("failed to remove {}: {error}", staging.display()));
}

/// Blender's `as_pointer()` identity for an RNA value.
pub fn rna_pointer(value: &Bound<'_, PyAny>) -> BlResult<usize> {
    use blr::pyo3::types::PyAnyMethods;
    Ok(value
        .call_method0(intern!(value.py(), "as_pointer"))?
        .extract()?)
}

/// Reinstates the `bpy.ops` object captured before a test installed a failure-injecting proxy.
pub fn restore_ops(py: Python<'_>, original_ops: &Bound<'_, PyAny>) -> BlResult<()> {
    use blr::pyo3::types::PyAnyMethods;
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
    pub fn new_with_error(error: OperatorExecutionError) -> Self {
        Self {
            error: Some(error),
            ..Self::default()
        }
    }

    /// An adapter that returns `outcome` for every request.
    pub fn new_with_outcome(outcome: OperatorOutcome) -> Self {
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
