//! Repository contract for the `BLR-PERF-*` measurement seams.
//!
//! This test measures nothing. It exists so the probe cannot become a hidden cost or a hidden
//! authority: the seams must stay behind `--cfg blr_perf_probe`, no gate may set that flag or run
//! the probe, no benchmark harness may enter the dependency graph, and no timing artifact may be
//! committed. It is excluded from the published `blr` archive.

use std::{fs, path::PathBuf};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repository root above crates/blr")
}

fn read(relative: &str) -> String {
    let path = repo_root().join(relative);
    fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()))
}

#[test]
fn probe_seams_are_cfg_gated_not_feature_gated() {
    let lib = read("crates/blr/src/lib.rs");
    assert!(
        lib.contains("#[cfg(blr_perf_probe)]\n#[doc(hidden)]\npub mod perf;"),
        "the perf module must be cfg-gated and hidden, so an ordinary build never exposes it"
    );

    let items = read("crates/blr/src/types/nodes/items.rs");
    assert!(
        items.contains("#[cfg(blr_perf_probe)]\n#[doc(hidden)]\npub mod perf_probe {"),
        "the generation-map probe seam must be cfg-gated"
    );

    // A Cargo feature would be enabled by `--all-features`, which every gate uses. A `--cfg` flag
    // cannot be reached that way.
    let manifest = read("crates/blr/Cargo.toml");
    let features = manifest
        .split("[features]")
        .nth(1)
        .map(|rest| rest.split("\n[").next().unwrap_or(rest).to_owned())
        .unwrap_or_default();
    assert!(
        !features.contains("perf"),
        "the probe must not be reachable through a Cargo feature: {features}"
    );
}

#[test]
fn probe_cfg_is_declared_so_warnings_stay_denied() {
    let workspace = read("Cargo.toml");
    assert!(
        workspace.contains(
            r#"unexpected_cfgs = { level = "warn", check-cfg = ["cfg(blr_perf_probe)"] }"#
        ),
        "the probe cfg must be declared in check-cfg; otherwise a probe build silently warns"
    );
}

#[test]
fn probe_runner_is_inert_without_the_cfg_and_refuses_unlabelled_runs() {
    let example = read("crates/blr/examples/perf_probe.rs");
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
fn no_benchmark_harness_enters_the_dependency_graph() {
    for manifest in [
        "Cargo.toml",
        "crates/blr/Cargo.toml",
        "crates/blr_sys/Cargo.toml",
    ] {
        let text = read(manifest);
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
    let lock = read("Cargo.lock");
    for crate_name in ["name = \"criterion\"", "name = \"divan\"", "name = \"iai\""] {
        assert!(
            !lock.contains(crate_name),
            "Cargo.lock contains {crate_name}"
        );
    }
}

#[test]
fn no_gate_sets_the_probe_cfg_or_runs_the_probe() {
    let root = repo_root();
    let mut scanned = 0usize;

    let workflows = root.join(".github/workflows");
    if workflows.is_dir() {
        for entry in fs::read_dir(&workflows).expect("read workflow directory") {
            let path = entry.expect("workflow entry").path();
            let text = fs::read_to_string(&path).expect("read workflow");
            assert!(
                !text.contains("blr_perf_probe")
                    && !text.contains("perf_probe")
                    && !text.contains("perf_baseline"),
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

    // Exactly one repository-native driver may build or run the probe. Every other script is a
    // gate or a gate's helper, and a measurement inside a gate stops being evidence.
    const DRIVER: &str = "perf_baseline.sh";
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
            docker_build_context || scripts.join(DRIVER).is_file(),
            "the measurement driver must stay repository-native so a baseline is reproducible"
        );
        for entry in fs::read_dir(&scripts).expect("read scripts directory") {
            let path = entry.expect("script entry").path();
            if path.extension().and_then(|value| value.to_str()) != Some("sh") {
                continue;
            }
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let text = fs::read_to_string(&path).expect("read script");
            let mentions = text.contains("blr_perf_probe") || text.contains("perf_probe");
            if name == DRIVER {
                assert!(
                    mentions,
                    "{DRIVER} must be the driver that builds and runs the probe"
                );
                continue;
            }
            assert!(
                !mentions,
                "{} must not run the measurement probe",
                path.display()
            );
            assert!(
                !text.contains(DRIVER),
                "{} must not invoke the measurement driver",
                path.display()
            );
        }
    }

    let hooks = root.join(".pre-commit-config.yaml");
    if hooks.exists() {
        let text = fs::read_to_string(&hooks).expect("read pre-commit config");
        assert!(
            !text.contains("perf_probe") && !text.contains("perf_baseline"),
            "no pre-commit hook may run the measurement probe"
        );
    }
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
    walk(&repo_root(), &mut found);
    assert!(
        found.is_empty(),
        "timing artifacts must stay outside the repository: {found:?}"
    );
}
