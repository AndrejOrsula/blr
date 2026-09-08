//! Repository package/release contract.
//!
//! The package boundary is observable in Cargo's normalized archive and in the trusted release
//! workflow. These tests intentionally inspect only repository-owned package metadata and the
//! package gate; they are excluded from the private release archive.

use std::{fs, path::PathBuf, process::Command};

#[cfg(unix)]
use std::os::unix::fs::MetadataExt;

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

const DOCKER_META_MARKER: &str = ".blr-repository-meta-excluded";
const DOCKER_META_MARKER_CONTENT: &[u8] = b"blr repository metadata excluded marker v1\n";

/// The Docker image build context excludes `.github/` and `Dockerfile`.
/// Repository-only release assertions skip only when Dockerfile supplies a root-owned,
/// read-only marker and both paths are absent; an ambient environment value, source checkout,
/// or arbitrary tarball fails closed.
fn repo_meta_excluded() -> bool {
    let root = repo_root();
    let marker = root.join(DOCKER_META_MARKER);
    let metadata = match fs::symlink_metadata(&marker) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return false,
        Err(error) => panic!("failed to inspect Docker metadata marker: {error}"),
    };
    assert!(
        metadata.file_type().is_file(),
        "Docker metadata marker must be a regular file"
    );
    #[cfg(unix)]
    {
        assert_eq!(
            metadata.uid(),
            0,
            "Docker metadata marker must be root-owned"
        );
        assert_eq!(
            metadata.mode() & 0o777,
            0o444,
            "Docker metadata marker must be read-only"
        );
    }
    assert_eq!(
        fs::read(&marker).expect("read Docker metadata marker"),
        DOCKER_META_MARKER_CONTENT,
        "Docker metadata marker content is not the reviewed proof"
    );
    #[cfg(unix)]
    {
        let root_metadata = fs::metadata(&root).expect("inspect Docker workspace metadata");
        assert_eq!(
            root_metadata.uid(),
            0,
            "Docker workspace must be root-owned so its sticky proof cannot be replaced"
        );
        assert_eq!(
            root_metadata.mode() & 0o7777,
            0o1775,
            "Docker workspace must be sticky and group-writable for blr"
        );
    }
    assert!(
        !root.join(".github").exists() && !root.join("Dockerfile").exists(),
        "Docker metadata marker requires Docker-excluded .github/ and Dockerfile"
    );
    true
}

macro_rules! require_repo_meta {
    () => {
        if repo_meta_excluded() {
            eprintln!(
                "skipping {}: Dockerfile-created metadata proof confirms .github/ and Dockerfile \
                 are excluded from this build context",
                module_path!()
            );
            return;
        }
    };
}

fn executable_lines(source: &str) -> String {
    source
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n")
}

fn job_block(workflow: &str, name: &str) -> String {
    let start = workflow
        .lines()
        .enumerate()
        .find(|(_, line)| *line == format!("  {}:", name))
        .map(|(line, _)| line)
        .unwrap_or_else(|| panic!("release workflow has no `{}` job", name));
    let lines: Vec<&str> = workflow.lines().collect();
    let end = lines
        .iter()
        .enumerate()
        .skip(start + 1)
        .find(|(_, line)| line.starts_with("  ") && !line.starts_with("    "))
        .map_or(lines.len(), |(line, _)| line);
    lines[start..end].join("\n")
}

fn package_policy(workflow: &str) -> Result<(), String> {
    let executable = executable_lines(workflow);
    if executable.contains("--no-verify") {
        return Err("package/release flow must not bypass Cargo verification".into());
    }
    let package = job_block(workflow, "package");
    if !package.contains("needs: [cargo, deny, drift]") {
        return Err("package job must depend on host, advisory, and drift gates".into());
    }
    if !package.contains("bash scripts/package_gate.sh") {
        return Err("package job must run the extracted package gate".into());
    }
    if package.contains("secrets.") || package.contains("CARGO_REGISTRY_TOKEN") {
        return Err("package verification must run before registry credentials are exposed".into());
    }
    for required in [
        "bash scripts/release_artifact.sh create",
        "bash scripts/release_artifact.sh verify",
        "actions/upload-artifact@043fb46d1a93c77aae656e7c1c64a875d1fc6a0a",
        "if-no-files-found: error",
        "artifact-digest",
    ] {
        if !package.contains(required) {
            return Err(format!("private package artifact is missing {required:?}"));
        }
    }
    if workflow.lines().any(|line| line == "  publish:") {
        return Err("private release workflow must not define a public publish job".into());
    }
    Ok(())
}

#[test]
fn readme_doctest_is_staged_into_out_dir() {
    let lib = read("crates/blr/src/lib.rs");
    assert!(
        lib.contains("include_str!(concat!(env!(\"OUT_DIR\"), \"/README.md\"))"),
        "README doctest must read the build-script staged artifact"
    );
    let build = read("crates/blr/build.rs");
    assert!(
        build.contains("cargo:rerun-if-changed") && build.contains("README.md"),
        "blr build.rs must track and stage the root README"
    );
}

#[test]
fn blr_sys_repository_generator_targets_are_excluded() {
    let manifest = read("crates/blr_sys/Cargo.toml");
    for target in [
        "\"examples/generate.rs\"",
        "\"tests/codegen_contract.rs\"",
        "\"tests/generated_drift.rs\"",
        "\"tests/support/provenance.rs\"",
    ] {
        assert!(
            manifest.contains(target),
            "blr_sys package must exclude repository-only target {}",
            target
        );
    }
}

#[test]
fn blr_repository_contract_targets_are_excluded() {
    let manifest = read("crates/blr/Cargo.toml");
    for target in [
        "tests/ci_contract.rs",
        "tests/package_contract.rs",
        "tests/schema_parity.rs",
        "tests/tooling_contract.rs",
        "tests/tracing_contract.rs",
    ] {
        assert!(
            manifest.contains(&format!("\"{target}\"")),
            "blr package must exclude repository-only target {target}"
        );
    }
}

#[test]
fn private_release_manifests_disable_registry_publication() {
    for manifest in ["crates/blr/Cargo.toml", "crates/blr_sys/Cargo.toml"] {
        let source = read(manifest);
        assert!(
            source.lines().any(|line| line.trim() == "publish = false"),
            "{manifest} must set publish = false"
        );
    }
}

#[test]
fn embedded_nopie_truth_table_is_pinned() {
    for file in ["crates/blr/build.rs", "crates/blr_sys/build.rs"] {
        let source = read(file);
        assert!(
            source.contains("None | Some(\"0\")"),
            "{}: unset/0 must disable NOPIE",
            file
        );
        assert!(
            source.contains("Some(\"1\")"),
            "{}: 1 must enable NOPIE",
            file
        );
        assert!(
            source.contains("must be `0` or `1`"),
            "{}: invalid NOPIE values must fail closed",
            file
        );
    }
}

#[test]
fn package_gate_fixture_contract_is_executable() {
    require_repo_meta!();
    let fixture = repo_root().join("scripts/package_gate_fixture_test.sh");
    assert!(fixture.is_file(), "package gate fixture is missing");
    let source = fs::read_to_string(&fixture)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", fixture.display()));
    for needle in [
        "final symlink",
        "fake-cargo-override",
        "emitted-output-error",
        "emitted-root-error",
        "FAKE_FIND_STATUS=37",
        "FAKE_FIND_FAILURE_CALL=3",
        "spaces and an embedded newline",
    ] {
        assert!(
            source.contains(needle),
            "package gate fixture missing coverage marker {needle:?}"
        );
    }
    let output = Command::new("bash")
        .arg(&fixture)
        .output()
        .expect("failed to spawn package gate fixture");
    assert!(
        output.status.success(),
        "package gate fixture failed ({}):\n--- stdout ---\n{}--- stderr ---\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

#[test]
fn release_artifact_fixture_contract_is_executable() {
    require_repo_meta!();
    let fixture = repo_root().join("scripts/release_artifact_fixture_test.sh");
    assert!(fixture.is_file(), "release artifact fixture is missing");
    let source = fs::read_to_string(&fixture)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", fixture.display()));
    for needle in [
        "mutated archive",
        "wrong source SHA",
        "wrong release tag",
        "missing metadata",
        "unexpected artifact file",
        "missing blr_sys archive",
        "symlink archive",
    ] {
        assert!(
            source.contains(needle),
            "release artifact fixture missing coverage marker {needle:?}"
        );
    }
    let output = Command::new("bash")
        .arg(&fixture)
        .output()
        .expect("failed to spawn release artifact fixture");
    assert!(
        output.status.success(),
        "release artifact fixture failed ({}):\n--- stdout ---\n{}--- stderr ---\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

#[test]
fn package_policy_rejects_no_verify_fixture() {
    let insecure = r#"
jobs:
  package:
    needs: [cargo, deny, drift]
    steps:
      - run: cargo package --locked --no-verify
      - run: bash scripts/release_artifact.sh create
      - run: bash scripts/release_artifact.sh verify
      - uses: actions/upload-artifact@043fb46d1a93c77aae656e7c1c64a875d1fc6a0a
        with:
          if-no-files-found: error
          artifact-digest: true
"#;
    assert!(package_policy(insecure).is_err());
}

#[test]
fn package_policy_rejects_registry_credentials_before_verification_fixture() {
    let insecure = r#"
jobs:
  package:
    needs: [cargo, deny, drift]
    env:
      CARGO_REGISTRY_TOKEN: ${{ secrets.CARGO_REGISTRY_TOKEN }}
    steps:
      - run: bash scripts/package_gate.sh
      - run: cargo pkgid --locked --package blr
      - run: bash scripts/release_artifact.sh create
      - run: bash scripts/release_artifact.sh verify
      - uses: actions/upload-artifact@043fb46d1a93c77aae656e7c1c64a875d1fc6a0a
        with:
          if-no-files-found: error
          artifact-digest: true
"#;
    assert!(package_policy(insecure).is_err());
}
