use std::process::Output;

pub fn assert_passed(output: &Output, expected_test: &str, phase: &str) -> Result<(), String> {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    validate(
        output.status.success(),
        &output.status.to_string(),
        &stdout,
        &stderr,
        expected_test,
        phase,
    )
}

fn validate(
    status_success: bool,
    status: &str,
    stdout: &str,
    stderr: &str,
    expected_test: &str,
    phase: &str,
) -> Result<(), String> {
    let passed_identity_count = stdout
        .lines()
        .filter_map(|line| line.strip_prefix("test "))
        .filter_map(|line| line.strip_prefix(expected_test))
        .filter(|suffix| suffix.starts_with(" ..."))
        .count();
    let summary = stdout
        .lines()
        .filter(|line| line.starts_with("test result: "))
        .collect::<Vec<_>>();

    let valid_summary = match summary.as_slice() {
        [summary] => parse_summary(summary)
            .is_some_and(|(passed, failed, ignored)| passed == 1 && failed == 0 && ignored == 0),
        _ => false,
    };

    if status_success && passed_identity_count == 1 && valid_summary {
        return Ok(());
    }

    Err(format!(
        "{phase}: expected exactly one passing test `{expected_test}`; child status: {status}\nstdout:\n{stdout}\nstderr:\n{stderr}"
    ))
}

fn parse_summary(line: &str) -> Option<(usize, usize, usize)> {
    let counts = line.strip_prefix("test result: ok. ")?;
    let mut passed = None;
    let mut failed = None;
    let mut ignored = None;
    for count in counts.split(';') {
        let mut fields = count.split_whitespace();
        let first = fields.next()?;
        if first == "finished" {
            if fields.next()? != "in" {
                return None;
            }
            let duration = fields.next()?.strip_suffix('s')?.parse::<f64>().ok()?;
            if !duration.is_finite() || duration < 0.0 || fields.next().is_some() {
                return None;
            }
            continue;
        }

        let value: usize = first.parse().ok()?;
        match (fields.next()?, fields.next()) {
            ("passed", None) if passed.replace(value).is_none() => {}
            ("failed", None) if failed.replace(value).is_none() => {}
            ("ignored", None) if ignored.replace(value).is_none() => {}
            ("measured", None) | ("filtered", Some("out")) => {}
            _ => return None,
        }
    }
    Some((passed?, failed?, ignored?))
}

#[cfg(test)]
mod tests {
    use std::env;
    use std::process::Command;

    #[test]
    fn parses_current_libtest_summary() {
        assert_eq!(
            super::parse_summary(
                "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 4 filtered out; finished in 0.00s"
            ),
            Some((1, 0, 0))
        );
    }

    #[test]
    fn rejects_non_success_summary() {
        assert_eq!(
            super::parse_summary(
                "test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 4 filtered out"
            ),
            None
        );
    }

    #[test]
    fn child_oracle_probe() {}

    #[test]
    fn accepts_real_one_test_libtest_subprocess() {
        let module = module_path!()
            .split_once("::")
            .map_or(module_path!(), |(_, module)| module);
        let expected = format!("{module}::child_oracle_probe");
        let output = Command::new(env::current_exe().expect("current test executable"))
            .args(["--exact", &expected, "--nocapture"])
            .output()
            .expect("run one real libtest child");
        super::assert_passed(&output, &expected, "real one-test child")
            .unwrap_or_else(|error| panic!("{error}"));
    }

    #[test]
    fn rejects_real_zero_match_libtest_subprocess() {
        let module = module_path!()
            .split_once("::")
            .map_or(module_path!(), |(_, module)| module);
        let missing = format!("{module}::deliberately_missing_filter");
        let output = Command::new(env::current_exe().expect("current test executable"))
            .args(["--exact", &missing, "--ignored", "--nocapture"])
            .output()
            .expect("run zero-match libtest child");
        assert!(
            output.status.success(),
            "libtest zero-match behavior changed"
        );
        let error = super::assert_passed(&output, &missing, "zero-match child")
            .expect_err("zero-match libtest child must be rejected");
        assert!(error.contains("running 0 tests"), "{error}");
        assert!(error.contains("0 passed"), "{error}");
    }

    #[test]
    fn requires_the_expected_test_and_one_success() {
        let output = "Blender startup chatter\ntest tests::wanted ...\nBlender nocapture noise\nok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 4 filtered out; finished in 0.00s\n";
        assert!(
            super::validate(true, "exit status: 0", output, "", "tests::wanted", "phase").is_ok(),
            "valid child summary is accepted"
        );
        assert!(super::validate(
            true,
            "exit status: 0",
            "running 0 tests\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 5 filtered out\n",
            "",
            "tests::wanted",
            "phase",
        )
        .is_err(), "zero-match child is rejected");
    }

    #[test]
    fn rejects_failed_and_ignored_children_with_diagnostics() {
        let failed = super::validate(
            false,
            "exit status: 101",
            "test tests::wanted ... FAILED\ntest result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 4 filtered out\n",
            "child stderr detail\n",
            "tests::wanted",
            "phase",
        )
        .expect_err("failed child must be rejected");
        assert!(
            failed.contains("exit status: 101"),
            "diagnostic must carry the exit status: {failed}"
        );
        assert!(
            failed.contains("child stderr detail"),
            "diagnostic must carry the child stderr: {failed}"
        );

        super::validate(
            true,
            "exit status: 0",
            "test tests::wanted ... ignored\ntest result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 4 filtered out\n",
            "",
            "tests::wanted",
            "phase",
        )
        .expect_err("a child whose wanted test was ignored must be rejected");
    }
}
