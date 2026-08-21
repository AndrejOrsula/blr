//! Shared provenance rules for everything that runs the pinned `pyo3_bindgen`
//! generator: the drift/enum-mirror gates (`tests/generated_drift.rs`) and the
//! regeneration example (`examples/generate.rs`), which include this file via
//! `#[path]` so both enforce identical rules.
//!
//! Canonical identity lives in the committed `generated/provenance.json`
//! manifest: schema + provider hashes, the exact generator revision, the PyO3
//! version, the emit flags, the IR envelope version, and the output identity.
//! Every consumer here fails closed — a missing/unparseable manifest, a
//! generator checkout at the wrong revision, a dirty generator tree, or an
//! unacknowledged `PYO3_BINDGEN_BIN` override is an error, never a silent
//! fallback to whatever the sibling checkout currently contains.
//!
//! `python3` is used for JSON parsing and SHA-256 hashing; it is already a
//! hard dependency of every caller (the RNA -> IR provider is a Python
//! script), so this adds no Rust dependencies.
#![allow(dead_code)] // included by two independent targets; each uses a subset

use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

/// The fields of `generated/provenance.json` that the tooling enforces.
///
/// Paths are recorded crate-relative in the manifest and resolved against the
/// `blr_sys` crate root here.
pub struct Provenance {
    pub root: PathBuf,
    pub schema_path: PathBuf,
    pub schema_sha256: String,
    pub provider_path: PathBuf,
    pub provider_sha256: String,
    pub generator_revision: String,
    pub pyo3_version: String,
    pub output_path: PathBuf,
    pub output_sha256: String,
    pub output_bytes: u64,
}

/// Load and validate `generated/provenance.json`, failing closed with an
/// actionable message when it is missing or unparseable.
pub fn load(root: &Path) -> Provenance {
    let manifest = root.join("generated/provenance.json");
    assert!(
        manifest.is_file(),
        "{} is MISSING — the generated artifact has no provenance manifest, so the \
         pinned-generator contract cannot be enforced. Restore the committed manifest \
         (see crates/blr_sys/generated/README.md) before regenerating or checking drift.",
        manifest.display()
    );

    // Flatten the JSON to `key<TAB>value` lines with python3 (stdlib json), so the
    // test needs no Rust JSON dependency. Any missing key or malformed JSON makes
    // the helper exit non-zero.
    let flatten = r#"
import json, sys
d = json.load(open(sys.argv[1]))
def g(*ks):
    v = d
    for k in ks:
        v = v[k]
    return v
for key, value in [
    ("manifest_version", g("manifest_version")),
    ("schema.path", g("schema", "path")),
    ("schema.sha256", g("schema", "sha256")),
    ("provider.path", g("provider", "path")),
    ("provider.sha256", g("provider", "sha256")),
    ("generator.revision", g("generator", "revision")),
    ("pyo3_version", g("pyo3_version")),
    ("ir.schema_version", g("ir", "schema_version")),
    ("output.path", g("output", "path")),
    ("output.sha256", g("output", "sha256")),
    ("output.bytes", g("output", "bytes")),
]:
    print("%s\t%s" % (key, value))
"#;
    let out = Command::new(python_interpreter())
        .arg("-c")
        .arg(flatten)
        .arg(&manifest)
        .output()
        .expect("failed to spawn python3 to parse generated/provenance.json");
    assert!(
        out.status.success(),
        "{} is UNPARSEABLE or missing required fields — refusing to run against an \
         unverifiable generator. Restore the committed manifest (see \
         crates/blr_sys/generated/README.md).\n--- python3 stderr ---\n{}",
        manifest.display(),
        String::from_utf8_lossy(&out.stderr)
    );

    let text = String::from_utf8(out.stdout).expect("provenance flattener emitted non-UTF-8");
    let field = |key: &str| -> String {
        text.lines()
            .find_map(|line| line.strip_prefix(&format!("{key}\t")))
            .unwrap_or_else(|| panic!("provenance flattener output is missing `{key}`"))
            .to_string()
    };

    let manifest_version = field("manifest_version");
    assert_eq!(
        manifest_version, "1",
        "generated/provenance.json declares manifest_version {manifest_version}, but this \
         tooling only understands version 1; update the tooling together with the manifest"
    );
    let ir_schema_version = field("ir.schema_version");
    assert_eq!(
        ir_schema_version, "1",
        "generated/provenance.json records IR envelope schema_version {ir_schema_version}, \
         but the provider emits envelope v1; the manifest is inconsistent with the pipeline"
    );

    let output_bytes = field("output.bytes");
    Provenance {
        root: root.to_path_buf(),
        schema_path: root.join(field("schema.path")),
        schema_sha256: field("schema.sha256"),
        provider_path: root.join(field("provider.path")),
        provider_sha256: field("provider.sha256"),
        generator_revision: field("generator.revision"),
        pyo3_version: field("pyo3_version"),
        output_path: root.join(field("output.path")),
        output_sha256: field("output.sha256"),
        output_bytes: output_bytes
            .parse()
            .unwrap_or_else(|_| panic!("output.bytes `{output_bytes}` is not an integer")),
    }
}

/// The interpreter used by the provenance helpers.
///
/// `PYO3_PYTHON` first: the Blender container deliberately ships no `python3` on `PATH` (it embeds
/// Blender's bundled CPython and points `PYO3_PYTHON` at it), so a hardcoded `python3` cannot spawn
/// there. These helpers only need stdlib `json` and `hashlib`, so any 3.x satisfies them; `python3`
/// remains the fallback for ordinary host runs.
pub fn python_interpreter() -> std::ffi::OsString {
    env::var_os("PYO3_PYTHON").unwrap_or_else(|| std::ffi::OsString::from("python3"))
}

/// SHA-256 of a file, via python3's stdlib `hashlib` (lowercase hex).
pub fn sha256_file(path: &Path) -> String {
    let out = Command::new(python_interpreter())
        .arg("-c")
        .arg("import hashlib, sys; print(hashlib.sha256(open(sys.argv[1], 'rb').read()).hexdigest())")
        .arg(path)
        .output()
        .unwrap_or_else(|error| panic!("failed to spawn python3 to hash {}: {error}", path.display()));
    assert!(
        out.status.success(),
        "failed to hash {}: {}",
        path.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

impl Provenance {
    /// Stale-manifest guard: the pinned schema and the provider script on disk must
    /// hash to exactly what the manifest recorded, BEFORE any pipeline runs.
    ///
    /// A mismatch means someone changed an input without re-recording provenance;
    /// a green regeneration from those inputs would silently launder the change.
    pub fn assert_inputs_fresh(&self) {
        for (name, path, recorded) in [
            ("schema", &self.schema_path, &self.schema_sha256),
            ("provider", &self.provider_path, &self.provider_sha256),
        ] {
            let actual = sha256_file(path);
            assert_eq!(
                &actual,
                recorded,
                "STALE MANIFEST: {name} {} hashes to {actual}, but generated/provenance.json \
                 records {recorded}. If the change is intentional, regenerate generated/blr.rs \
                 at the pinned generator and update generated/provenance.json in the same \
                 change (see crates/blr_sys/generated/README.md); otherwise restore the file.",
                path.display()
            );
        }
    }

    /// Bind the committed artifact to the manifest: `generated/blr.rs` must have
    /// exactly the recorded byte count and SHA-256.
    ///
    /// This catches a regeneration that forgot to update the manifest even when
    /// the regenerated bytes match the committed file.
    pub fn assert_output_bound(&self) {
        let bytes = std::fs::read(&self.output_path).unwrap_or_else(|error| {
            panic!("failed to read {}: {error}", self.output_path.display())
        });
        let actual_len = bytes.len() as u64;
        let actual_sha = sha256_file(&self.output_path);
        assert!(
            actual_len == self.output_bytes && actual_sha == self.output_sha256,
            "committed {} ({actual_len} bytes, sha256 {actual_sha}) does not match the \
             identity recorded in generated/provenance.json ({} bytes, sha256 {}); \
             regenerate at the pinned generator and update the manifest together",
            self.output_path.display(),
            self.output_bytes,
            self.output_sha256
        );
    }

    /// Resolve the `pyo3_bindgen` CLI under the pinned-generator contract.
    ///
    /// Resolution order is unchanged from the historical tooling — `PYO3_BINDGEN_BIN`
    /// overrides the binary; otherwise `cargo run` the checkout named by
    /// `PYO3_BINDGEN_MANIFEST_DIR` (a Cargo.toml path despite the legacy name),
    /// defaulting to the sibling `../../../pyo3_bindgen/Cargo.toml` — but every path
    /// is now provenance-checked:
    ///
    /// * a checkout must be at exactly the manifest's `generator.revision` AND have a
    ///   clean tree (this never mutates the checkout; it fails with the fix command);
    /// * `PYO3_BINDGEN_BIN` bypasses the revision check, so it additionally requires
    ///   `PYO3_BINDGEN_BIN_UNPINNED_OK=1` as an explicit acknowledgment;
    /// * the child's `PYO3_BINDGEN_PYO3_VERSION` is set FROM the manifest rather than
    ///   inherited from the caller's environment;
    /// * the sibling `cargo run` uses `--locked` so the pinned lockfile is honored.
    pub fn generator_command(&self) -> Command {
        if let Some(bin) = env::var_os("PYO3_BINDGEN_BIN") {
            assert_eq!(
                env::var("PYO3_BINDGEN_BIN_UNPINNED_OK").as_deref(),
                Ok("1"),
                "PYO3_BINDGEN_BIN is set, which bypasses the pinned-generator revision \
                 check (the binary's provenance cannot be verified). Set \
                 PYO3_BINDGEN_BIN_UNPINNED_OK=1 to explicitly acknowledge running an \
                 unpinned generator binary, or unset PYO3_BINDGEN_BIN to use the pinned \
                 checkout."
            );
            let mut command = Command::new(bin);
            command.env("PYO3_BINDGEN_PYO3_VERSION", &self.pyo3_version);
            return command;
        }

        let manifest = env::var_os("PYO3_BINDGEN_MANIFEST_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| self.root.join("../../../pyo3_bindgen/Cargo.toml"));
        let checkout = manifest
            .parent()
            .unwrap_or_else(|| panic!("{} has no parent directory", manifest.display()))
            .to_path_buf();
        self.assert_checkout_pinned(&checkout);

        let mut command =
            Command::new(env::var_os("CARGO").unwrap_or_else(|| std::ffi::OsString::from("cargo")));
        command
            .env("PYO3_BINDGEN_PYO3_VERSION", &self.pyo3_version)
            .arg("run")
            .arg("--quiet")
            .arg("--locked")
            .arg("--manifest-path")
            .arg(manifest)
            .arg("-p")
            .arg("pyo3_bindgen_cli")
            .arg("--");
        command
    }

    /// The generator checkout must be exactly the pinned revision with a clean tree.
    /// Never mutates the checkout; failures print the exact fix commands.
    fn assert_checkout_pinned(&self, checkout: &Path) {
        let pinned = &self.generator_revision;
        let fix = format!(
            "fix (clean scratch clone at the pin):\n  \
             git clone {checkout} <scratch> && git -C <scratch> checkout {pinned}\n  \
             export PYO3_BINDGEN_MANIFEST_DIR=<scratch>/Cargo.toml",
            checkout = checkout.display()
        );

        let head = Command::new("git")
            .arg("-C")
            .arg(checkout)
            .args(["rev-parse", "HEAD"])
            .output()
            .expect("failed to spawn git to verify the generator checkout revision");
        assert!(
            head.status.success(),
            "could not resolve the generator revision at {} (not a git checkout?); the \
             pinned-generator contract requires a git checkout at revision {pinned}.\n{fix}\n\
             --- git stderr ---\n{}",
            checkout.display(),
            String::from_utf8_lossy(&head.stderr)
        );
        let head = String::from_utf8_lossy(&head.stdout).trim().to_string();
        assert_eq!(
            &head,
            pinned,
            "generator checkout {} is at revision {head}, but generated/provenance.json \
             pins {pinned}. Refusing to run an unpinned generator (this check never \
             mutates the checkout).\n{fix}",
            checkout.display()
        );

        let status = Command::new("git")
            .arg("-C")
            .arg(checkout)
            .args(["status", "--porcelain"])
            .output()
            .expect("failed to spawn git to verify the generator checkout is clean");
        assert!(
            status.status.success(),
            "could not verify the generator checkout at {} is clean.\n{fix}\n\
             --- git stderr ---\n{}",
            checkout.display(),
            String::from_utf8_lossy(&status.stderr)
        );
        let dirt = String::from_utf8_lossy(&status.stdout).trim().to_string();
        assert!(
            dirt.is_empty(),
            "generator checkout {} has uncommitted changes; refusing to run a generator \
             whose sources do not match pinned revision {pinned} (this check never \
             mutates the checkout).\n{fix}\n--- git status --porcelain ---\n{dirt}",
            checkout.display()
        );

        // The revision/clean checks above interrogate whichever repository encloses the
        // manifest path, so an UNTRACKED Cargo.toml planted inside a pinned checkout
        // (e.g. under target/) would pass them while `cargo run` executed an arbitrary
        // package. Require the manifest itself to be tracked at the pin.
        let tracked = Command::new("git")
            .arg("-C")
            .arg(checkout)
            .args(["ls-files", "--error-unmatch", "Cargo.toml"])
            .output()
            .expect("failed to spawn git to verify the generator manifest is tracked");
        assert!(
            tracked.status.success(),
            "the generator manifest {}/Cargo.toml is not tracked by the checkout's \
             repository at pinned revision {pinned}; refusing to run an arbitrary \
             untracked package as the generator.\n{fix}",
            checkout.display()
        );
    }
}
