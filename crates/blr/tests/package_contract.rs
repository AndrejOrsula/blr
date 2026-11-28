//! Public crate packaging contract.
//!
//! Tests cover Cargo package contents, README links, staged doctests, build flags, and the
//! extracted downstream consumer.

mod common;

use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;
use std::{env, fs};

// Cargo never runs a build script's own `#[cfg(test)]` module. Compiling both build scripts into
// this harness runs those unit tests (`*_build_script::tests::*`), including the Linux-only
// `BLR_SYS_EMBED_NOPIE` link-directive contract; `main` stays Cargo's entry point.
#[expect(
    dead_code,
    reason = "the build-script entry points run only under Cargo"
)]
#[path = "../build.rs"]
mod blr_build_script;
#[expect(
    dead_code,
    reason = "the build-script entry points run only under Cargo"
)]
#[path = "../../blr_sys/build.rs"]
mod blr_sys_build_script;

const DOCKER_META_MARKER: &str = ".blr-repository-meta-excluded";
const DOCKER_META_MARKER_CONTENT: &[u8] = b"blr repository metadata excluded marker v1\n";

/// Skip repository-only checks only when the Docker image proves its metadata was excluded.
fn repo_meta_excluded() -> bool {
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;

    let root = common::repo_root();
    let marker = root.join(DOCKER_META_MARKER);
    let metadata = match fs::symlink_metadata(&marker) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return false,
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
            "Docker workspace must be root-owned"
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
                "skipping {}: Docker image proves repository metadata is excluded",
                module_path!()
            );
            return;
        }
    };
}

#[test]
fn readme_doctest_is_staged_into_out_dir() {
    let lib = common::read("crates/blr/src/lib.rs");
    assert!(
        lib.contains("include_str!(concat!(env!(\"OUT_DIR\"), \"/README.md\"))"),
        "README doctest must read the build-script staged artifact"
    );
    let build = common::read("crates/blr/build.rs");
    assert!(
        build.contains("cargo:rerun-if-changed") && build.contains("README.md"),
        "blr build.rs must track and stage the root README"
    );
}

/// The doctest includes compile whatever `build.rs` staged, so in this checkout the staged bytes
/// must be the real READMEs; an empty root stage would drop every root example silently.
#[test]
fn staged_readmes_are_the_checkout_readmes() {
    let out_dir = Path::new(env!("OUT_DIR"));
    for (staged, source) in [
        ("README.md", "crates/blr/README.md"),
        ("ROOT_README.md", "README.md"),
    ] {
        let staged_bytes = fs::read_to_string(out_dir.join(staged))
            .unwrap_or_else(|error| panic!("failed to read staged {staged}: {error}"));
        assert!(
            staged_bytes.contains("```rust"),
            "staged {staged} has no Rust example to compile"
        );
        assert_eq!(
            staged_bytes,
            common::read(source),
            "staged {staged} differs from {source}"
        );
    }
}

#[test]
fn blr_sys_repository_generator_targets_are_excluded() {
    let manifest = common::read("crates/blr_sys/Cargo.toml");
    let excludes = manifest_excludes(&manifest);
    for target in [
        "schema/",
        "tools/",
        "generated/blr.report.json",
        "examples/generate.rs",
        "tests/codegen_contract.rs",
        "tests/generated_drift.rs",
        "tests/support/provenance.rs",
    ] {
        assert!(
            excludes.iter().any(|exclude| exclude == target),
            "blr_sys package must exclude repository-only target {target}"
        );
    }
}

#[test]
fn blr_repository_contract_targets_are_excluded() {
    let manifest = common::read("crates/blr/Cargo.toml");
    let excludes = manifest_excludes(&manifest);
    for target in [
        "examples/perf_probe.rs",
        "tests/package_contract.rs",
        "tests/perf_contract.rs",
        "tests/schema_parity.rs",
        "tests/tooling_contract.rs",
        "tests/tracing_contract.rs",
    ] {
        assert!(
            excludes.iter().any(|exclude| exclude == target),
            "blr package must exclude repository-only target {target}"
        );
    }
}

/// Paths listed in a crate manifest's `exclude = [...]` array.
fn manifest_excludes(manifest: &str) -> Vec<String> {
    let Some((_, rest)) = manifest.split_once("\nexclude = [") else {
        return Vec::new();
    };
    let (body, _) = rest.split_once("\n]").expect("exclude array must close");
    body.lines()
        .filter_map(|line| {
            let line = line.trim();
            let quoted = line.strip_prefix('"')?;
            Some(quoted.split_once('"')?.0.to_owned())
        })
        .collect()
}

/// Every inline (`](target)`) and reference (`[label]: target`) link target in Markdown.
fn markdown_link_targets(markdown: &str) -> Vec<String> {
    let mut targets = Vec::new();
    for (index, _) in markdown.match_indices("](") {
        let rest = &markdown[index + 2..];
        if let Some(end) = rest.find(')') {
            targets.push(rest[..end].to_owned());
        }
    }
    for line in markdown.lines() {
        let line = line.trim_start();
        if let Some(rest) = line.strip_prefix('[')
            && let Some((_, target)) = rest.split_once("]: ")
        {
            targets.push(target.trim().to_owned());
        }
    }
    targets
        .into_iter()
        .map(|target| {
            target
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .to_owned()
        })
        .collect()
}

/// Resolves a Markdown path against its document within a package.
fn package_link_path(document: &str, path: &str) -> Option<String> {
    if path.starts_with('/') {
        return None;
    }
    let mut parts: Vec<_> = document
        .rsplit_once('/')
        .map(|(parent, _)| parent.split('/').collect())
        .unwrap_or_default();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// Reports relative targets that readers cannot reach in the extracted crate.
fn packaged_readme_link_problems(
    readme: &str,
    document: &str,
    excludes: &[String],
    exists: impl Fn(&str) -> bool,
) -> Vec<String> {
    let mut problems = Vec::new();
    for target in markdown_link_targets(readme) {
        if target.is_empty() || target.starts_with('#') || target.contains("://") {
            continue;
        }
        let path = target.split('#').next().unwrap_or_default();
        let Some(package_path) = package_link_path(document, path) else {
            problems.push(format!("{target}: leaves the package"));
            continue;
        };
        if excludes.iter().any(|excluded| {
            &package_path == excluded
                || (excluded.ends_with('/') && package_path.starts_with(excluded))
        }) {
            problems.push(format!("{target}: excluded from the package"));
        } else if !exists(&package_path) {
            problems.push(format!("{target}: missing"));
        }
    }
    problems
}

#[test]
fn packaged_readme_link_checker_reports_each_problem() {
    let readme = "[a](tools/README.md) [b](LICENSE-MIT) [c](https://example.org/project)\n\
        [d](../README.md) [e](gone.md#part) [f](#features) [g](https://pyo3.rs)\n\
        [ref]: generated/README.md \"title\"\n";
    let excludes = vec!["tools/".to_owned()];
    let problems = packaged_readme_link_problems(readme, "README.md", &excludes, |path| {
        ["LICENSE-MIT", "generated/README.md", "tools/README.md"].contains(&path)
    });
    assert_eq!(
        problems,
        [
            "tools/README.md: excluded from the package",
            "../README.md: leaves the package",
            "gone.md#part: missing",
        ]
    );
    assert_eq!(
        manifest_excludes("[package]\nexclude = [\n    \"schema/\",\n    \"a.rs\", # note\n]\n"),
        ["schema/", "a.rs"]
    );
    assert_eq!(
        packaged_readme_link_problems(
            "[schema](../schema/rna.json) [tools](../tools/README.md)",
            "generated/README.md",
            &["schema/".to_owned(), "tools/".to_owned()],
            |_| true,
        ),
        [
            "../schema/rna.json: excluded from the package",
            "../tools/README.md: excluded from the package",
        ]
    );
    assert_eq!(
        packaged_readme_link_problems(
            "[parent](../generated/README.md) [prefix](../toolshed/file.md) [escape](../../outside.md)",
            "generated/README.md",
            &["tools/".to_owned()],
            |path| ["generated/README.md", "toolshed/file.md"].contains(&path),
        ),
        ["../../outside.md: leaves the package"]
    );
}

/// crates.io renders each crate README, and the extracted `.crate` is read offline, so every
/// relative link must name a file the package ships.
#[test]
fn packaged_readme_links_resolve_inside_the_package() {
    let root = common::repo_root();
    for (krate, documents) in [
        ("blr", &["README.md"][..]),
        (
            "blr_sys",
            &["README.md", "generated/README.md", "generated/INDEX.md"][..],
        ),
    ] {
        let directory = root.join("crates").join(krate);
        let excludes = manifest_excludes(&common::read(&format!("crates/{krate}/Cargo.toml")));
        for document in documents {
            let problems = packaged_readme_link_problems(
                &common::read(&format!("crates/{krate}/{document}")),
                document,
                &excludes,
                |path| directory.join(path).is_file(),
            );
            assert!(
                problems.is_empty(),
                "crates/{krate}/{document}: {problems:#?}"
            );
        }
    }
}

#[test]
fn public_release_manifests_bind_registry_and_defer_docs_to_crates_io() {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let python = env::var_os("PYO3_PYTHON").unwrap_or_else(|| "python3".into());
    let check = r#"
import json
import subprocess
import sys

result = subprocess.run(
    [sys.argv[1], "metadata", "--locked", "--offline", "--no-deps", "--format-version", "1"],
    check=True,
    capture_output=True,
    text=True,
)
metadata = json.loads(result.stdout)
packages = {package["name"]: package for package in metadata["packages"]}
expected = {"blr", "blr_sys"}
assert set(packages) == expected, f"expected packages {expected}, got {set(packages)}"
for name, package in packages.items():
    assert package["documentation"] is None, f"{name} overrides docs.rs before a docs build exists"
    assert package["homepage"] == "https://andrejorsula.github.io/blr/", f"{name} homepage changed"
    assert package["repository"] == "https://github.com/AndrejOrsula/blr", f"{name} repository changed"
    assert package["publish"] == ["crates-io"], f"{name} registry scope changed"
print("package metadata contract: PASS (blr, blr_sys)")
"#;
    let python_output = Command::new(python)
        .arg("-I")
        .arg("-c")
        .arg(check)
        .arg(cargo)
        .current_dir(common::repo_root())
        .output()
        .expect("failed to spawn Python for public package metadata assertions");
    assert!(
        python_output.status.success()
            && String::from_utf8_lossy(&python_output.stdout)
                .contains("package metadata contract: PASS (blr, blr_sys)"),
        "package metadata contract failed ({}):\n{}\n{}",
        python_output.status,
        String::from_utf8_lossy(&python_output.stdout),
        String::from_utf8_lossy(&python_output.stderr),
    );
}

#[test]
fn embedded_nopie_truth_table_is_pinned() {
    for file in ["crates/blr/build.rs", "crates/blr_sys/build.rs"] {
        let source = common::read(file);
        assert!(
            source.contains("None | Some(\"0\")"),
            "{file}: unset/0 must disable NOPIE"
        );
        assert!(
            source.contains("Some(\"1\")"),
            "{file}: 1 must enable NOPIE"
        );
        assert!(
            source.contains("must be `0` or `1`"),
            "{file}: invalid NOPIE values must fail closed"
        );
    }
}

#[test]
fn embedded_nopie_link_flags_have_one_target_gated_source() {
    for file in ["crates/blr/build.rs", "crates/blr_sys/build.rs"] {
        let source = common::read(file);
        let production = source
            .split("#[cfg(test)]")
            .next()
            .expect("split yields the leading production section");
        for directive in [
            "\"cargo:rustc-link-arg=-no-pie\"",
            "\"cargo:rustc-link-arg=-Wl,--export-dynamic\"",
            "\"cargo:rustc-link-lib=dylib={lib}\"",
        ] {
            assert_eq!(
                production.matches(directive).count(),
                1,
                "{file}: {directive} must be produced only by embed_nopie_link_directives"
            );
        }
        for needle in [
            "fn embed_nopie_link_directives(target_os: &str) -> Result<Vec<String>, String>",
            "if target_os != \"linux\"",
            "env::var(\"CARGO_CFG_TARGET_OS\")",
            "embed_nopie_link_directives(&target_os()).unwrap_or_else(|error| panic!(\"{error}\"))",
        ] {
            assert!(
                production.contains(needle),
                "{file}: NOPIE link flags must stay gated on the Cargo target OS ({needle})"
            );
        }
    }
}

#[test]
fn package_gate_fixture_contract_is_executable() {
    require_repo_meta!();
    let fixture = common::repo_root().join("scripts/package_gate_fixture_test.sh");
    assert!(fixture.is_file(), "package gate fixture is missing");
    let source = fs::read_to_string(&fixture)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", fixture.display()));
    for needle in [
        "final symlink",
        "fake-cargo-override",
        "emitted-output-error",
        "emitted-root-error",
        "deterministic staged packaging",
        "FAKE_FIND_STATUS=37",
        "FAKE_FIND_FAILURE_CALL=3",
        "spaces and an embedded newline",
        "standalone consumer",
        "consumer-lock-missing-pin",
        "consumer-lock-changed-checksum",
        "consumer-lock-missing-checksum",
        "consumer-lock-invalid-toml",
        "consumer-lock-empty-metadata",
        "consumer-lock-no-external",
        "consumer-lock-missing-local",
        "consumer-failed-build",
        "consumer-failed-test",
        "consumer-no-marker",
        "consumer-no-test-result",
        "consumer test completion",
        "benign Cargo metadata diagnostic",
        "BLR_DOWNSTREAM_CONSUMER_PASS",
        "test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out",
        "FAKE_CONSUMER_LOG",
    ] {
        assert!(
            source.contains(needle),
            "package gate fixture missing coverage marker {needle:?}"
        );
    }
    let output = common::bash()
        .arg(&fixture)
        .output()
        .expect("failed to spawn package gate fixture");
    common::assert_fixture_passed(
        &output,
        "scripts/package_gate_fixture_test.sh",
        "package gate fixture: PASS — executable, discovery, staging, consumer, lock-pin and cleanup cases passed",
    );
}

#[test]
fn extracted_package_gate_compiles_a_blr_only_downstream_consumer() {
    require_repo_meta!();
    let manifest = common::read("scripts/package_gate_consumer/Cargo.toml");
    let dependency_section = manifest
        .split("[dependencies]")
        .nth(1)
        .expect("consumer dependency section");
    let dependencies: Vec<_> = dependency_section
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take_while(|line| !line.starts_with('['))
        .collect();
    assert_eq!(
        dependencies,
        ["blr = { version = \"0.2.0\", default-features = false }"],
        "consumer must declare blr as its only direct dependency"
    );
    let gate = common::read("scripts/package_gate.sh");
    for required in [
        "metadata --offline --all-features --format-version 1",
        "check_lock.py",
        "run --locked \"${features}\"",
        "test --locked \"${features}\"",
        "seed-metadata.stderr.log",
        "metadata.stderr.log",
        "stdout_path=\"$2\" stderr_path=\"$3\"",
        "without a passing test result",
        "requires Python 3.11+ with tomllib",
        "CARGO_NET_OFFLINE=true",
        "standalone consumer passed",
    ] {
        assert!(
            gate.contains(required),
            "package gate is missing standalone consumer behavior {required:?}"
        );
    }
    assert!(
        !gate.contains("generate-lockfile"),
        "consumer lock setup must retain seed pins through offline metadata"
    );
    let consumer = common::read("scripts/package_gate_consumer/src/main.rs");
    for required in [
        "BlendImporter",
        "BlendExporter",
        "UninitializedFieldError",
        "source.downcast_ref",
        "&Path",
        "Result<ExportRequest>",
        "set_base_color_image(access, image)",
        "pack_into_blend(access)",
        "camera.set_clip",
        "scene.set_active_camera",
        "blr::glam::Vec3",
        "fn parse_enum<T: FromStr>",
        "OperatorValue::from(i64::MAX)",
        "OperatorValue::from(u64::MAX)",
        "GltfFormat::Glb",
        "GltfImageFormat::Auto",
        "GltfMaterialMode::Export",
        "GltfAnimationMode::Actions",
        "BlendImporter::Fbx(importer_config.clone())",
        "importer_config.import_with(&mut executor",
        "project.import(importer",
        "project.export(exporter",
        "project.export_glb_observed(gltf_exporter",
        "scene.try_world(access)",
        "Object::try_from_name(access",
    ] {
        assert!(
            consumer.contains(required),
            "standalone consumer is missing proof for {required:?}"
        );
    }
}

/// Without its own `[workspace]` table, Cargo attaches the fixture to the repository
/// workspace and every in-place `cargo metadata` (and tools built on it) fails.
#[test]
fn package_gate_consumer_is_its_own_workspace_root() {
    require_repo_meta!();
    let consumer = common::repo_root().join("scripts/package_gate_consumer");
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .args([
            "metadata",
            "--no-deps",
            "--offline",
            "--format-version",
            "1",
        ])
        .arg("--manifest-path")
        .arg(consumer.join("Cargo.toml"))
        .output()
        .expect("failed to spawn cargo metadata for the package gate consumer");
    assert!(
        output.status.success(),
        "cargo metadata rejected the package gate consumer ({}):\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr),
    );
    let metadata = String::from_utf8(output.stdout).expect("cargo metadata emits UTF-8 JSON");
    let root = consumer.to_str().expect("UTF-8 repository path");
    let escaped = root.replace('\\', "\\\\").replace('"', "\\\"");
    assert!(
        metadata.contains(&format!("\"workspace_root\":\"{escaped}\"")),
        "package gate consumer must be its own workspace root ({root}):\n{metadata}"
    );
}
