//! Isolated child-process execution for unit tests that need fresh interpreter-global state.
//!
//! The child reruns the current test binary filtered to one exact test. A libtest filter that
//! matches nothing still exits successfully, so the parent accepts the child only when its output
//! reports that exact test as passed and exactly one test ran.

use std::env;
use std::process::{Command, Output};

const CHILD_TEST_ENV: &str = "BLR_TEST_CHILD_PATH";

/// Reruns `test_name` alone in a child process with `variable` set to `value`, then asserts it
/// passed. `test_name` is the full path inside the library test binary.
pub(crate) fn run_exact_child(test_name: &str, variable: &str, value: &str) {
    let output = Command::new(env::current_exe().expect("test binary path"))
        .args(["--exact", test_name])
        .env(variable, value)
        .output()
        .expect("child test process should start");
    assert_child_test_passed(&output, test_name);
}

/// Runs `test_name` in an isolated child when this is its parent invocation.
///
/// Returns `true` after launching and validating the child. Returns `false` when this exact test
/// path is marked as the child, so the current invocation can run the test body.
pub(crate) fn run_if_parent(test_name: &str) -> bool {
    if env::var(CHILD_TEST_ENV).as_deref() == Ok(test_name) {
        return false;
    }

    run_exact_child(test_name, CHILD_TEST_ENV, test_name);
    true
}

/// Asserts that a child test process ran exactly `test_name` and that it passed.
pub(crate) fn assert_child_test_passed(output: &Output, test_name: &str) {
    if let Err(details) = validate_child_test_passed(output, test_name) {
        panic!("{details}");
    }
}

/// Validates that a child test process ran exactly `test_name` and that it passed.
pub(crate) fn validate_child_test_passed(output: &Output, test_name: &str) -> Result<(), String> {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let details = format!("stdout:\n{stdout}\nstderr:\n{stderr}");
    if !output.status.success() {
        return Err(format!("child test process failed: {details}"));
    }
    if !stdout
        .lines()
        .any(|line| line.trim() == format!("test {test_name} ... ok"))
    {
        return Err(format!(
            "child did not report the exact intended test as passed: {details}"
        ));
    }
    let summaries = stdout
        .lines()
        .filter(|line| line.starts_with("test result:"))
        .collect::<Vec<_>>();
    if summaries.len() != 1 {
        return Err(format!(
            "child test summary missing or ambiguous: {details}"
        ));
    }
    if !summaries[0].starts_with("test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured;") {
        return Err(format!(
            "child did not execute exactly one passing test: {details}"
        ));
    }
    Ok(())
}
