//! Codegen drift gate.
//!
//! When `BLR_CHECK_GENERATED` is set, verify the committed `generated/blr.rs` is
//! byte-identical to a fresh emit from the pinned `schema/rna_5_2.json`. This makes
//! the "drift-checked codegen" convention enforceable from `cargo test` / CI.
//!
//! Opt-in (env-gated) because a full emit is slow (~810k lines). Offline-safe: it
//! needs only `python3`, the pinned schema, and the sibling `pyo3_bindgen` checkout
//! — never a live Blender.
//!
//! It deliberately mirrors the two-step pipeline of `examples/generate.rs` instead
//! of shelling `cargo run -p blr_sys --example generate`: a nested `cargo` against
//! THIS workspace's target dir would deadlock on the build lock the test runner
//! already holds. Nesting only into `pyo3_bindgen`'s separate target dir is safe
//! (same approach the gymnasium generator uses).

use std::{env, path::PathBuf, process::Command};

#[test]
fn committed_blr_rs_matches_pinned_schema() {
    if env::var_os("BLR_CHECK_GENERATED").is_none() {
        eprintln!("skipping drift gate: set BLR_CHECK_GENERATED=1 to enforce it");
        return;
    }

    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let dump = root.join("schema/rna_5_2.json");
    let provider = root.join("tools/build_schema_ir.py");
    let generated = root.join("generated/blr.rs");
    let report = root.join("generated/blr.report.json");
    let ir_out = env::temp_dir().join(format!("blr_sys_drift_ir_{}.json", std::process::id()));

    // Step 1 — RNA dump -> generic SchemaIr (deterministic data transform).
    let step1 = Command::new("python3")
        .arg(&provider)
        .arg(&dump)
        .arg(&ir_out)
        .status()
        .expect("failed to spawn python3 for build_schema_ir.py");
    assert!(step1.success(), "RNA -> SchemaIr provider failed");

    // Step 2 — generic SchemaIr -> Rust, in `--check` mode (diff, do not write).
    // `-o` doubles as the existing-file comparison target the CLI's `--check` needs.
    let mut cmd = pyo3_bindgen_command(&root);
    cmd.arg("--ir")
        .arg(&ir_out)
        .arg("-o")
        .arg(&generated)
        .arg("--report")
        .arg(&report)
        .arg("--check");
    let status = cmd.status().expect("failed to spawn pyo3_bindgen CLI");
    let _ = std::fs::remove_file(&ir_out);

    assert!(
        status.success(),
        "committed {} regeneration failed or drifted from the pinned schema \
         (pyo3_bindgen CLI exited {}); \
         re-run `cargo run -p blr_sys --example generate` to regenerate",
        generated.display(),
        status
    );
}

/// Resolve the `pyo3_bindgen` CLI exactly as `examples/generate.rs` does:
/// `PYO3_BINDGEN_BIN` overrides the binary; otherwise `cargo run` the sibling
/// checkout (`PYO3_BINDGEN_MANIFEST_DIR`, default `../../pyo3_bindgen`).
fn pyo3_bindgen_command(root: &std::path::Path) -> Command {
    if let Some(bin) = env::var_os("PYO3_BINDGEN_BIN") {
        return Command::new(bin);
    }
    let manifest = env::var_os("PYO3_BINDGEN_MANIFEST_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("../../pyo3_bindgen/Cargo.toml"));
    let mut command = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    command
        .arg("run")
        .arg("--quiet")
        .arg("--manifest-path")
        .arg(manifest)
        .arg("-p")
        .arg("pyo3_bindgen_cli")
        .arg("--");
    command
}
