//! Repository contract for the `BLR-PERF-*` measurement seams.
//!
//! This test measures nothing. It exists so the probe cannot become a hidden cost or a hidden
//! authority: the seams must stay behind `--cfg blr_perf_probe`, no gate may set that flag or run
//! the probe, no benchmark harness may enter the dependency graph, and no timing artifact may be
//! committed. It is excluded from the published `blr` archive.

mod common;

use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::process::{Command, Output};

/// The Python fixtures are `unittest` suites. Success requires the runner's own summary for
/// every top-level `test_` method in the fixture, so an interpreter or launcher that exits 0
/// without loading the suite, or a suite that silently stopped collecting tests, fails here.
fn check_unittest_fixture(output: &Output, fixture: &Path) -> Result<(), String> {
    let source = fs::read_to_string(fixture)
        .map_err(|error| format!("failed to read {}: {error}", fixture.display()))?;
    let expected = source
        .lines()
        .filter(|line| line.starts_with("    def test_"))
        .count();
    if expected == 0 {
        return Err(format!("{} defines no unittest methods", fixture.display()));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        return Err(format!(
            "{} failed ({}):\n{stdout}\n{stderr}",
            fixture.display(),
            output.status,
        ));
    }
    let ran = format!(
        "Ran {expected} test{} in ",
        if expected == 1 { "" } else { "s" }
    );
    if !stderr.lines().any(|line| line.starts_with(&ran)) {
        return Err(format!(
            "{} exited successfully without running its {expected} unittest method(s):\n{stderr}",
            fixture.display(),
        ));
    }
    if stderr.lines().last() != Some("OK") {
        return Err(format!(
            "{} must end with unittest's OK summary:\n{stderr}",
            fixture.display(),
        ));
    }
    Ok(())
}

/// Negative control for [`check_unittest_fixture`]: a zero exit status is rejected
/// unless unittest reports running every defined method and ends with `OK`.
#[cfg(unix)]
#[test]
fn unittest_fixture_check_rejects_partial_or_unreported_runs() {
    let dir = tempfile::tempdir().expect("temporary fixture directory");
    let fixture = dir.path().join("fixture_test.py");
    fs::write(
        &fixture,
        "class Fixture:\n    def test_one(self):\n        pass\n    def test_two(self):\n        pass\n",
    )
    .expect("write synthetic unittest fixture");
    let status = |program: &str| {
        Command::new(program)
            .status()
            .unwrap_or_else(|error| panic!("failed to spawn {program}: {error}"))
    };
    let (success, failure) = (status("true"), status("false"));
    let output = |status, stderr: &str| Output {
        status,
        stdout: Vec::new(),
        stderr: stderr.as_bytes().to_vec(),
    };
    let complete = "..\n------\nRan 2 tests in 0.001s\n\nOK";
    for (label, rejected) in [
        ("zero-exit no-op", output(success, "")),
        (
            "one of two methods ran",
            output(success, "Ran 1 test in 0.001s\n\nOK"),
        ),
        (
            "failure summary with a zero exit",
            output(success, "Ran 2 tests in 0.001s\n\nFAILED (failures=1)"),
        ),
        (
            "complete summary from a failing run",
            output(failure, complete),
        ),
    ] {
        assert!(
            check_unittest_fixture(&rejected, &fixture).is_err(),
            "{label} satisfied the unittest fixture check"
        );
    }
    check_unittest_fixture(&output(success, complete), &fixture)
        .expect("complete unittest summary must pass the fixture check");
}

#[test]
fn probe_seams_are_cfg_gated_not_feature_gated() {
    let lib = common::read("crates/blr/src/lib.rs");
    assert!(
        lib.contains("#[cfg(blr_perf_probe)]\n#[doc(hidden)]\npub mod perf;"),
        "the perf module must be cfg-gated and hidden, so an ordinary build never exposes it"
    );

    let items = common::read("crates/blr/src/types/nodes/items.rs");
    assert!(
        items.contains("#[cfg(blr_perf_probe)]\n#[doc(hidden)]\npub mod perf_probe;")
            && items.contains("#[cfg(blr_perf_probe)]\n#[doc(hidden)]\npub mod runtime_probe;"),
        "both node-item probe paths must stay cfg-gated and hidden"
    );
    let perf_probe = common::read("crates/blr/src/types/nodes/items/perf_probe.rs");
    assert!(
        perf_probe.contains("pub struct ProbeHandle")
            && perf_probe.contains("collection_generation(&CollectionIdentity"),
        "the generation-map probe must exercise the production cache"
    );
    let runtime_probe = common::read("crates/blr/src/types/nodes/items/runtime_probe.rs");
    assert!(
        runtime_probe.contains("raw_stale_before_python_runtime_oracle")
            && runtime_probe.contains("stale_key_runtime_oracle_impl"),
        "the runtime probe must retain the stale-key ordering oracle"
    );

    // A Cargo feature would be enabled by `--all-features`, which every gate uses. A `--cfg` flag
    // cannot be reached that way.
    let manifest = common::read("crates/blr/Cargo.toml");
    let features = manifest
        .split("[features]")
        .nth(1)
        .map(|rest| rest.split("\n[").next().unwrap_or(rest))
        .unwrap_or_default();
    assert!(
        !features.contains("perf"),
        "the probe must not be reachable through a Cargo feature: {features}"
    );
}

#[test]
fn probe_cfg_is_declared_so_warnings_stay_denied() {
    let workspace = common::read("Cargo.toml");
    assert!(
        workspace.contains(
            r#"unexpected_cfgs = { level = "warn", check-cfg = ["cfg(blr_perf_probe)"] }"#
        ),
        "the probe cfg must be declared in check-cfg; otherwise a probe build silently warns"
    );
}

#[test]
fn probe_runner_is_inert_without_the_cfg_and_refuses_unlabelled_runs() {
    let example = common::read("crates/blr/examples/perf_probe.rs");
    assert!(
        example.contains("#[cfg(not(blr_perf_probe))]")
            && example.contains("std::process::exit(2)"),
        "the runner must refuse loudly when built without the probe cfg"
    );
    assert!(
        example.contains("BLR_PERF_REVISION") && example.contains("BLR_PERF_DIRTY"),
        "every artifact must state the revision it measured and whether that tree was dirty"
    );
    assert!(
        !example.contains("\"target/") && !example.contains("File::create"),
        "the runner writes samples to stdout only; artifacts stay outside the repository"
    );
}

#[test]
fn perf06_contention_checksum_matches_the_validator_contract() {
    const FIXTURE: &str = r#"
import json
import sys
sys.path.insert(0, "scripts")
import perf_samples

revision = "a" * 40
samples = []
for (variant, cell), count in perf_samples.expected_groups("perf06").items():
    checksum = perf_samples.host_expected_checksum("perf06", variant, cell)
    for repetition in range(count):
        samples.append({
            "row": "BLR-PERF-06", "variant": variant, "cell": cell,
            "repetition": repetition, "setup_ns": 0, "op_ns": 0,
            "checksum": checksum, "vm_rss_kb": 100, "vm_hwm_kb": 120,
            "revision": revision, "dirty": "1",
        })

old_checksum = 1_000
old_samples = [dict(sample) for sample in samples]
for sample in old_samples:
    if sample["variant"] == "mutex-contention" and sample["cell"] == "threads=1":
        sample["checksum"] = old_checksum
try:
    perf_samples.summarize((json.dumps(sample) for sample in old_samples), "perf06", revision, "1")
except ValueError as error:
    assert "PERF06 checksum differs from the declared fixture" in str(error), error
    print(f"red: old checksum={old_checksum} rejected by validator")
else:
    raise AssertionError("old contention checksum unexpectedly passed")

result = perf_samples.summarize((json.dumps(sample) for sample in samples), "perf06", revision, "1")
contention = {
    (group["variant"], group["cell"]): group["checksum"]
    for group in result["groups"]
}
assert contention[("mutex-contention", "threads=1")] == 1
assert contention[("mutex-contention", "threads=8")] == 8
print("green: corrected thread-dimension checksums accepted for all 292 PERF-06 samples")
"#;
    let root = common::repo_root();
    let example = common::read("crates/blr/examples/perf_probe.rs");
    assert!(
        example.contains("perf06_contention_checksum(threads, successes)?"),
        "the contention producer must validate successful acquisitions before emitting a checksum"
    );
    assert!(
        example.contains("&format!(\"threads={threads}\")")
            && example.contains("\"mutex-contention\"")
            && example.contains("checksum,\n                );"),
        "the contention sample must preserve its threads dimension and emit the validated checksum"
    );

    // Exercise the repository's real validator with a complete synthetic PERF-06 row. The old
    // producer's 1,000-acquisition checksum must fail; the corrected thread dimension must pass.
    let interpreter = std::env::var_os("PYO3_PYTHON").unwrap_or_else(|| "python3".into());
    let output = Command::new(interpreter)
        .arg("-c")
        .arg(FIXTURE)
        .current_dir(&root)
        .output()
        .expect("run synthetic PERF-06 checksum contract against the Python validator");
    assert!(
        output.status.success(),
        "synthetic PERF-06 checksum contract failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "red: old checksum=1000 rejected by validator\n\
green: corrected thread-dimension checksums accepted for all 292 PERF-06 samples\n"
    );
}

#[test]
fn no_benchmark_harness_enters_the_dependency_graph() {
    for manifest in [
        "Cargo.toml",
        "crates/blr/Cargo.toml",
        "crates/blr_sys/Cargo.toml",
    ] {
        let text = common::read(manifest);
        assert!(
            !text.contains("[[bench]]"),
            "{manifest} must not declare a bench target: `cargo test --all-targets` would run it"
        );
        for crate_name in ["criterion", "iai", "divan"] {
            assert!(
                !text.contains(crate_name),
                "{manifest} must not depend on {crate_name}"
            );
        }
    }
    let lock = common::read("Cargo.lock");
    for crate_name in ["name = \"criterion\"", "name = \"divan\"", "name = \"iai\""] {
        assert!(
            !lock.contains(crate_name),
            "Cargo.lock contains {crate_name}"
        );
    }
}

#[test]
fn no_gate_sets_the_probe_cfg_or_runs_the_probe() {
    // Only these explicit manual drivers may build or run the real probe. Their fixtures use
    // fake subprocesses; no ordinary gate invokes either driver with real tools.
    const DRIVERS: &[&str] = &["perf_baseline.sh", "perf_native.py", "perf_build.py"];

    let root = common::repo_root();
    let mut scanned = 0usize;

    let workflows = root.join(".github/workflows");
    if workflows.is_dir() {
        for entry in fs::read_dir(&workflows).expect("read workflow directory") {
            let path = entry.expect("workflow entry").path();
            let text = fs::read_to_string(&path).expect("read workflow");
            assert!(
                !text.contains("blr_perf_probe")
                    && !text.contains("perf_probe")
                    && !text.contains("perf_baseline")
                    && !text.contains("perf_native")
                    && !text.contains("perf_build"),
                "{} must not run the measurement probe",
                path.display()
            );
            scanned += 1;
        }
        assert!(scanned > 0, "no workflow was scanned");
    } else {
        // The Docker image build context excludes `.github/` together with `Dockerfile`; any other
        // tree missing the workflows must fail rather than skip.
        assert!(
            !root.join("Dockerfile").exists(),
            "workflows are absent but this is not the Docker build context"
        );
    }

    let scripts = root.join("scripts");
    if scripts.is_dir() {
        // `Dockerfile` absent means this is the Docker image build context, the same
        // condition the workflow scan above tests for. There `scripts/` exists but is
        // only partly populated: `Dockerfile`'s COPY brings in the live-test helpers
        // and deliberately not the measurement driver, because a measurement driver
        // has no business inside a gate image -- which is the very rule this test
        // enforces. Before this guard the test failed inside `docker build --target
        // test` on the driver it is glad to see missing there. Outside that context
        // the driver must exist, exactly as the workflow scan insists on a non-empty
        // scan.
        let docker_build_context = !root.join("Dockerfile").exists();
        assert!(
            docker_build_context || DRIVERS.iter().all(|driver| scripts.join(driver).is_file()),
            "measurement drivers must stay repository-native so a baseline is reproducible"
        );
        for entry in fs::read_dir(&scripts).expect("read scripts directory") {
            let path = entry.expect("script entry").path();
            if !matches!(
                path.extension().and_then(|value| value.to_str()),
                Some("sh" | "py")
            ) {
                continue;
            }
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let text = fs::read_to_string(&path).expect("read script");
            let mentions = text.contains("blr_perf_probe") || text.contains("perf_probe");
            if DRIVERS.contains(&name.as_ref()) {
                assert!(
                    mentions || (name.as_ref() == "perf_build.py" && text.contains("--no-cache")),
                    "{name} must collect its declared measurement"
                );
                continue;
            }
            if matches!(
                name.as_ref(),
                "perf_baseline_fixture_test.sh"
                    | "perf_native_fixture_test.py"
                    | "perf_build_fixture_test.py"
            ) {
                continue;
            }
            assert!(
                !mentions,
                "{} must not run the measurement probe",
                path.display()
            );
            assert!(
                !DRIVERS.iter().any(|driver| text.contains(driver)),
                "{} must not invoke the measurement driver",
                path.display()
            );
        }
    }

    let hooks = root.join(".pre-commit-config.yaml");
    if hooks.exists() {
        let text = fs::read_to_string(&hooks).expect("read pre-commit config");
        assert!(
            !text.contains("perf_probe")
                && !text.contains("perf_baseline")
                && !text.contains("perf_native")
                && !text.contains("perf_build"),
            "no pre-commit hook may run the measurement probe"
        );
    }
}

#[test]
fn driver_failure_and_output_guards_are_exercised_with_mock_tools() {
    let root = common::repo_root();
    let fixture = root.join("scripts/perf_baseline_fixture_test.sh");
    if !fixture.exists() {
        assert!(
            !root.join("Dockerfile").exists(),
            "the mock fixture must exist outside the restricted Docker build context"
        );
        return;
    }
    let output = common::bash()
        .arg(&fixture)
        .env_remove("CARGO")
        .output()
        .expect("run benchmark-driver fixture with mock tools");
    common::assert_fixture_passed(
        &output,
        "scripts/perf_baseline_fixture_test.sh",
        "perf baseline mocked fixture: PASS — status capture, partial artifacts, path guards, and atomic ownership",
    );
}

#[test]
fn synthetic_sample_validation_covers_matrix_and_failure_cases() {
    let root = common::repo_root();
    let fixture = root.join("scripts/perf_samples_fixture_test.py");
    if !fixture.exists() {
        assert!(
            !root.join("Dockerfile").exists(),
            "sample validation fixtures must exist outside the Docker build context"
        );
        return;
    }
    let output = Command::new("python3")
        .arg(&fixture)
        .output()
        .expect("run synthetic sample fixtures without any measurement");
    check_unittest_fixture(&output, &fixture).expect("sample validation fixture must pass");
}

#[test]
fn native_driver_orchestration_uses_only_mocked_subprocesses_in_gates() {
    let root = common::repo_root();
    let fixture = root.join("scripts/perf_native_fixture_test.py");
    if !fixture.exists() {
        assert!(
            !root.join("Dockerfile").exists(),
            "native driver fixtures must exist outside the Docker build context"
        );
        return;
    }
    let output = Command::new("python3")
        .arg(&fixture)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .output()
        .expect("run native orchestration with mocked subprocesses only");
    check_unittest_fixture(&output, &fixture).expect("native driver fixture must pass");
}

#[test]
fn cold_build_collection_uses_only_mocked_subprocesses_in_gates() {
    let root = common::repo_root();
    let fixture = root.join("scripts/perf_build_fixture_test.py");
    if !fixture.exists() {
        assert!(
            !root.join("Dockerfile").exists(),
            "cold build driver fixtures must exist outside the Docker build context"
        );
        return;
    }
    let output = Command::new("python3")
        .arg(&fixture)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .output()
        .expect("run cold build orchestration with mocked subprocesses only");
    check_unittest_fixture(&output, &fixture).expect("cold build fixture must pass");
}

#[test]
fn no_timing_artifact_is_committed() {
    fn walk(directory: &PathBuf, found: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(directory) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if path.is_dir() {
                if matches!(
                    name.as_ref(),
                    ".git" | "target" | "host-target" | "rustup" | "host-cargo"
                ) {
                    continue;
                }
                walk(&path, found);
            } else if name.ends_with(".jsonl") || name.contains("perf-baseline") {
                found.push(path);
            }
        }
    }

    let mut found = Vec::new();
    walk(&common::repo_root(), &mut found);
    assert!(
        found.is_empty(),
        "timing artifacts must stay outside the repository: {found:?}"
    );
}
