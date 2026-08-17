//! Host-side tooling contract: the Docker/devcontainer wrapper scripts must preserve caller
//! argument boundaries, and the two deliberately-mirrored Docker toolchain recipes must not
//! drift apart.
//!
//! Both tests assert over repository files OUTSIDE the crate. The Docker image build
//! context deliberately excludes the wrappers and the root `Dockerfile`
//! (`.dockerignore`), so when these files are absent the tests print an explicit SKIP
//! note instead of failing: the canonical enforcement point is the host gate / CI
//! `cargo` job, which always runs on a full checkout where the guard cannot trigger.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repository root above crates/blr")
}

/// Runs `scripts/check_wrapper_args.sh`: every wrapper, invoked with
/// `BLR_WRAPPER_DRY_RUN=true`, must deliver an argument containing whitespace, an
/// armed glob, and a quote character as exactly one verbatim argv element.
#[test]
fn wrapper_argument_paths_preserve_boundaries() {
    let root = repo_root();
    if !root.join(".git").exists() && !root.join(".docker/run.bash").is_file() {
        println!(
            "SKIP: .docker wrappers absent (dockerignored build context); \
             enforced by the host gate on a full checkout"
        );
        return;
    }
    let probe = root.join("scripts/check_wrapper_args.sh");
    assert!(probe.is_file(), "scripts/check_wrapper_args.sh is missing");
    let output = Command::new("bash")
        .arg(&probe)
        .output()
        .expect("failed to spawn bash for scripts/check_wrapper_args.sh");
    assert!(
        output.status.success(),
        "wrapper argument-path probe failed ({}):\n--- stdout ---\n{}--- stderr ---\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

/// Package tokens of the FIRST `apt-get install` block of a Dockerfile section (the
/// continuation lines between the `apt-get install` line and its `&& …` terminator).
fn apt_install_packages(dockerfile: &str, context: &str) -> Vec<String> {
    let mut packages = Vec::new();
    let mut in_install = false;
    for raw in dockerfile.lines() {
        let line = raw.trim();
        if !in_install {
            in_install = line.contains("apt-get install");
            continue;
        }
        if line.starts_with("&&") {
            break;
        }
        packages.extend(
            line.split_whitespace()
                .filter(|token| *token != "\\")
                .map(str::to_owned),
        );
    }
    assert!(
        !packages.is_empty(),
        "{context}: found no `apt-get install` package block"
    );
    packages
}

/// First `FROM` image reference of a Dockerfile.
fn base_image(dockerfile: &str, context: &str) -> String {
    dockerfile
        .lines()
        .filter_map(|line| line.trim().strip_prefix("FROM "))
        .filter_map(|rest| rest.split_whitespace().next())
        .next()
        .unwrap_or_else(|| panic!("{context}: no FROM line"))
        .to_owned()
}

/// The root `Dockerfile`'s `bpy-build` stage documents itself as mirroring
/// `crates/blr_sys/tools/Dockerfile.blr` (and vice versa). Real consolidation is
/// rejected on purpose — each file must stay a standalone entrypoint — so this pins
/// the mirror instead: same base image, same gcc-14 compiler pins, and every build
/// package of the standalone toolchain present in the root stage.
#[test]
fn docker_toolchain_recipes_stay_in_sync() {
    let root = repo_root();
    let root_path = root.join("Dockerfile");
    let tool_path = root.join("crates/blr_sys/tools/Dockerfile.blr");
    if !root.join(".git").exists() && !root_path.is_file() {
        println!(
            "SKIP: root Dockerfile absent (dockerignored build context); \
             enforced by the host gate on a full checkout"
        );
        return;
    }
    let read = |path: &Path| {
        std::fs::read_to_string(path)
            .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()))
    };
    let root_text = read(&root_path);
    let tool_text = read(&tool_path);

    assert_eq!(
        base_image(&root_text, "Dockerfile"),
        base_image(&tool_text, "Dockerfile.blr"),
        "the bpy-build stage and Dockerfile.blr must share the same base image"
    );
    for pin in ["CC=gcc-14", "CXX=g++-14"] {
        assert!(root_text.contains(pin), "Dockerfile lost its `{pin}` pin");
        assert!(
            tool_text.contains(pin),
            "Dockerfile.blr lost its `{pin}` pin"
        );
    }

    // Anchor the scan at the bpy-build stage so a stage added earlier in the file
    // cannot silently repoint the comparison.
    let bpy_build_at = root_text
        .find("AS bpy-build")
        .expect("Dockerfile must contain the `AS bpy-build` stage");
    let root_packages =
        apt_install_packages(&root_text[bpy_build_at..], "Dockerfile (bpy-build stage)");
    let tool_packages = apt_install_packages(&tool_text, "Dockerfile.blr");
    for package in &tool_packages {
        assert!(
            root_packages.contains(package),
            "Dockerfile.blr package `{package}` is missing from the root Dockerfile's \
             bpy-build stage — the mirrored toolchain recipes drifted apart (see the \
             cross-reference headers in both files)"
        );
    }
}
