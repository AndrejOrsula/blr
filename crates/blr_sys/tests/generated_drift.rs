//! Codegen drift gate.
//!
//! When `BLR_CHECK_GENERATED` is set, verify the committed `generated/blr.rs` is
//! byte-identical to a fresh emit from the pinned `schema/rna_5_2.json`. This makes
//! the "drift-checked codegen" convention enforceable from `cargo test` / CI.
//!
//! Opt-in (env-gated) because a full emit is slow (~150k lines). Offline-safe: it
//! needs only `python3`, the pinned schema, and a `pyo3_bindgen` checkout at the
//! exact revision pinned by `generated/provenance.json` — never a live Blender.
//!
//! Provenance is fail-closed (see `tests/support/provenance.rs`): the committed
//! `generated/provenance.json` manifest is the canonical generator identity, and
//! both tests refuse to run when the manifest is missing/unparseable, when the
//! schema/provider on disk drifted from the recorded hashes, when the generator
//! checkout is at the wrong revision or dirty, or when a `PYO3_BINDGEN_BIN`
//! override is not explicitly acknowledged via `PYO3_BINDGEN_BIN_UNPINNED_OK=1`.
//!
//! NOTE: because it is opt-in, ordinary `cargo test` and PR CI do NOT verify drift —
//! only the release-gated CI job that sets `BLR_CHECK_GENERATED` does. A mis-regenerated
//! `generated/blr.rs` is therefore caught at release time, not on every PR.
//!
//! It deliberately mirrors the two-step pipeline of `examples/generate.rs` instead
//! of shelling `cargo run -p blr_sys --example generate`: a nested `cargo` against
//! THIS workspace's target dir would deadlock on the build lock the test runner
//! already holds. Nesting only into `pyo3_bindgen`'s separate target dir is safe
//! (same approach the gymnasium generator uses).

#[path = "support/provenance.rs"]
mod provenance;

use std::{env, path::PathBuf, process::Command};

#[test]
fn committed_blr_rs_matches_pinned_schema() {
    if env::var_os("BLR_CHECK_GENERATED").is_none() {
        eprintln!("skipping drift gate: set BLR_CHECK_GENERATED=1 to enforce it");
        return;
    }

    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    // Fail-closed provenance: manifest present and parseable, schema/provider
    // hashes fresh, and the committed artifact bound to the recorded output
    // identity — all BEFORE any pipeline runs.
    let provenance = provenance::load(&root);
    provenance.assert_inputs_fresh();
    provenance.assert_output_bound();

    let generated = root.join("generated/blr.rs");
    let report = root.join("generated/blr.report.json");
    let ir_out = env::temp_dir().join(format!("blr_sys_drift_ir_{}.json", std::process::id()));

    // Step 1 — RNA dump -> generic SchemaIr envelope (deterministic data transform).
    let step1 = Command::new(provenance::python_interpreter())
        .arg(&provenance.provider_path)
        .arg(&provenance.schema_path)
        .arg(&ir_out)
        .status()
        .expect("failed to spawn the provider interpreter for build_schema_ir.py");
    assert!(step1.success(), "RNA -> SchemaIr provider failed");

    // Step 2 — generic SchemaIr -> Rust, in `--check` mode (diff, do not write).
    // `-o` doubles as the existing-file comparison target the CLI's `--check` needs.
    let mut cmd = provenance.generator_command();
    cmd.arg("--ir")
        .arg(&ir_out)
        .arg("-o")
        .arg(&generated)
        .arg("--report")
        .arg(&report)
        // Must mirror examples/generate.rs exactly (including this flag), or `--check`
        // would regenerate a different surface and spuriously report drift.
        .arg("--no-inherent-forwarders")
        .arg("--check");
    let status = cmd.status().expect("failed to spawn pyo3_bindgen CLI");
    let _ = std::fs::remove_file(&ir_out);

    assert!(
        status.success(),
        "committed {} regeneration failed or drifted from the pinned schema \
         (pyo3_bindgen CLI exited {}); \
         re-run `cargo run -p blr_sys --example generate` against the pinned generator \
         to regenerate, and update generated/provenance.json in the same change",
        generated.display(),
        status
    );
}

/// Fixture gate for the `sanitize_variant` mirror (build_schema_ir.py) vs pyo3_bindgen's
/// `enum_variant_ident`. The provider must drop/dedup exactly the members the generator would,
/// because the enum builder HARD-REJECTS a colliding or unrepresentable member (aborting the whole
/// emit) rather than silently dropping it. If the mirror diverged it would either lose a variant the
/// generator keeps or feed it one it rejects.
///
/// Routes an adversarial enum through the REAL provider + the real pinned generator end to end:
/// members that collide after sanitizing (`AL_PHA`/`al_pha`), a leading digit (`3GAMMA`), and
/// members that sanitize to nothing (`!!!`, `@#$`). The provider's kept set must be exactly what
/// the generator emits, without error. Env-gated like the drift gate (it needs the generator +
/// `python3`) and provenance-checked like it too (same manifest, same pinned checkout).
#[test]
fn enum_variant_mirror_matches_generator() {
    if env::var_os("BLR_CHECK_GENERATED").is_none() {
        eprintln!("skipping enum-mirror gate: set BLR_CHECK_GENERATED=1 to enforce it");
        return;
    }

    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    // Same fail-closed provenance rules as the drift gate (shared support module);
    // `assert_output_bound` is not relevant here — this test emits a synthetic
    // fixture, not the committed artifact.
    let provenance = provenance::load(&root);
    provenance.assert_inputs_fresh();

    let pid = std::process::id();
    let dump = env::temp_dir().join(format!("blr_enum_mirror_rna_{pid}.json"));
    let ir = env::temp_dir().join(format!("blr_enum_mirror_ir_{pid}.json"));
    let out = env::temp_dir().join(format!("blr_enum_mirror_out_{pid}.rs"));
    let report = env::temp_dir().join(format!("blr_enum_mirror_rep_{pid}.json"));

    // Minimal RNA-shaped dump: one kept USED_TYPE ("Camera") with a single enum property.
    // enum_items are RNA-style [identifier, name, description, icon, value]; the provider reads
    // item[0] as the Python member name.
    let rna = r#"{"types":{"Camera":{"bases":[],"properties":[{"identifier":"test_enum","type":"enum","is_enum_flag":false,"is_readonly":false,"enum_items":[["ALPHA","Alpha","",0,0],["BETA","Beta","",0,0],["AL_PHA","Al pha","",0,0],["al_pha","al pha","",0,0],["3GAMMA","3 gamma","",0,0],["!!!","","",0,0],["@#$","","",0,0]]}],"functions":[]}},"operators":{}}"#;
    std::fs::write(&dump, rna).expect("write synthetic RNA dump");

    // Step 1 — the REAL provider (this is where sanitize_variant dedups/drops).
    // The synthetic dump deliberately contains only "Camera", so every other real
    // USED_TYPES entry is absent — which the provider hard-rejects by default. This
    // fixture is exactly what the documented escape hatch exists for; the drift gate
    // above still runs the provider strict against the real schema.
    let step1 = Command::new(provenance::python_interpreter())
        .env("BLR_SCHEMA_IR_ALLOW_ABSENT_USED_TYPES", "1")
        .arg(&provenance.provider_path)
        .arg(&dump)
        .arg(&ir)
        .status()
        .expect("failed to spawn the provider interpreter for build_schema_ir.py");
    assert!(
        step1.success(),
        "provider failed on the synthetic enum dump"
    );

    // Step 2 — the generator must accept the provider's kept set without a collision/reject.
    let status = provenance
        .generator_command()
        .arg("--ir")
        .arg(&ir)
        .arg("-o")
        .arg(&out)
        .arg("--report")
        .arg(&report)
        .arg("--no-inherent-forwarders")
        .status()
        .expect("failed to spawn pyo3_bindgen CLI");
    let emitted = std::fs::read_to_string(&out).unwrap_or_default();
    for p in [&dump, &ir, &out, &report] {
        let _ = std::fs::remove_file(p);
    }
    assert!(
        status.success(),
        "generator rejected the provider's deduped enum ({status}); sanitize_variant diverged from \
         enum_variant_ident (kept a colliding or unrepresentable member)"
    );

    let mut variants = emitted_variants(&emitted, "Camera_test_enum");
    variants.sort();
    let mut expected: Vec<String> = ["Alpha", "Beta", "AlPha", "V3gamma"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    expected.sort();
    assert_eq!(
        variants, expected,
        "emitted enum variants != the mirror's kept set; sanitize_variant and enum_variant_ident \
         disagree on drop/dedup for these members"
    );
}

/// Extract the variant identifiers of a generated `pub enum <name> {{ ... }}` block by scanning
/// (no regex dependency). Enum bodies contain only variant idents (plus doc `///` / `#[...]`
/// lines), never nested braces, so the first `}` after the opening `{` closes the body.
fn emitted_variants(src: &str, enum_name: &str) -> Vec<String> {
    let Some(pos) = src.find(&format!("pub enum {enum_name}")) else {
        return Vec::new();
    };
    let after = &src[pos..];
    let Some(open) = after.find('{') else {
        return Vec::new();
    };
    let body = &after[open + 1..];
    let Some(close) = body.find('}') else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in body[..close].lines() {
        let s = line.trim();
        if s.is_empty() || s.starts_with("//") || s.starts_with('#') {
            continue;
        }
        let ident: String = s
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        if !ident.is_empty() {
            out.push(ident);
        }
    }
    out
}
