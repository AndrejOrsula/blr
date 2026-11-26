//! Generated binding freshness checks.
//!
//! With `BLR_CHECK_GENERATED`, compare committed `generated/blr.rs` byte-for-byte
//! with output from the pinned `schema/rna_5_3.json`.
//!
//! Opt-in because emission is slow (~150k lines). Needs only `python3`, the pinned
//! schema, and the exact `pyo3_bindgen` revision in `generated/provenance.json`.
//!
//! Both checks fail closed on missing or invalid provenance, changed schema or
//! provider hashes, a dirty or wrong-revision generator checkout, or an
//! unacknowledged `PYO3_BINDGEN_BIN` override (`PYO3_BINDGEN_BIN_UNPINNED_OK=1`).
//!
//! Ordinary `cargo test` and PR CI skip the checks. Each skipped test writes
//! `SKIPPED` to process stderr, which libtest does not capture, so a skip cannot
//! look like freshness evidence. The drift workflow checks trusted pushes to
//! `main` and `dev` and manual dispatch; release CI checks too.
//!
//! It mirrors `examples/generate.rs` directly. Running nested Cargo against this
//! workspace would deadlock on the test runner's build lock; a private temporary
//! target avoids that and keeps build products out of the pinned checkout.

#[path = "support/provenance.rs"]
mod provenance;

use std::path::PathBuf;
use std::process::Command;
use std::{env, fs, io};

/// Reports a skipped opt-in check on process stderr, outside libtest's capture.
fn report_skipped(check: &str) {
    use std::io::Write as _;

    // A failed diagnostic write must not fail the skipped test; the skip itself is the result.
    let _ = writeln!(
        io::stderr().lock(),
        "SKIPPED {check}. Set BLR_CHECK_GENERATED=1 to run it."
    );
}

#[test]
fn committed_blr_rs_matches_pinned_schema() {
    if env::var_os("BLR_CHECK_GENERATED").is_none() {
        report_skipped("generated binding comparison");
        return;
    }

    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    // Fail-closed provenance: manifest present and parseable, schema/provider
    // hashes fresh, and the committed artifact bound to the recorded output
    // identity — all BEFORE any pipeline runs.
    let provenance = provenance::load(&root);
    provenance.assert_inputs_fresh();
    provenance.assert_output_bound();

    let temp = provenance::SecureTempDir::new("blr_sys_drift");
    let generated = &provenance.output_path;
    let report = temp.path("report.json");
    let ir_out = temp.create_file("schema_ir.json");

    // Step 1 — RNA dump -> generic SchemaIr envelope (deterministic data transform).
    let step1 = Command::new(provenance::python_interpreter())
        .env_remove("BLR_SCHEMA_IR_ALLOW_ABSENT_USED_TYPES")
        .arg(&provenance.provider_path)
        .arg("--reserved-output")
        .arg(&provenance.schema_path)
        .arg(ir_out.path())
        .status()
        .expect("failed to spawn the provider interpreter for build_schema_ir.py");
    assert!(step1.success(), "RNA -> SchemaIr provider failed");
    ir_out.assert_path_identity();
    provenance.assert_ir_bound(ir_out.path());

    // Step 2 — generic SchemaIr -> Rust, in `--check` mode (diff, do not write).
    // `-o` doubles as the existing-file comparison target the CLI's `--check` needs.
    let mut cmd = provenance.generator_command();
    cmd.env("CARGO_TARGET_DIR", temp.path("generator-target"));
    cmd.arg("--ir")
        .arg(ir_out.path())
        .arg("-o")
        .arg(generated)
        .arg("--report")
        .arg(&report)
        // Must mirror examples/generate.rs exactly (including this flag), or `--check`
        // would regenerate a different surface and spuriously report drift.
        .args(provenance.emit_flags())
        .arg("--check");
    let status = cmd.status().expect("failed to spawn pyo3_bindgen CLI");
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

/// Checks the `sanitize_variant` mirror (`build_schema_ir.py`) against `pyo3_bindgen`'s
/// `enum_variant_ident`. The provider must drop/dedup exactly the members the generator would,
/// because the enum builder HARD-REJECTS a colliding or unrepresentable member (aborting the whole
/// emit) rather than silently dropping it. If the mirror diverged it would either lose a variant the
/// generator keeps or feed it one it rejects.
///
/// Routes an adversarial enum through the provider and pinned generator:
/// members that collide after sanitizing (`AL_PHA`/`al_pha`), a leading digit (`3GAMMA`), and
/// members that sanitize to nothing (`!!!`, `@#$`). The provider's kept set must be exactly what
/// the generator emits. Like the freshness check, this requires the pinned generator,
/// `python3`, and valid provenance.
#[test]
fn enum_variant_mirror_matches_generator() {
    if env::var_os("BLR_CHECK_GENERATED").is_none() {
        report_skipped("generated enum name comparison");
        return;
    }

    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    // Same fail-closed provenance rules as the freshness check (shared support module);
    // `assert_output_bound` is not relevant here — this test emits a synthetic
    // fixture, not the committed artifact.
    let provenance = provenance::load(&root);
    provenance.assert_inputs_fresh();

    let temp = provenance::SecureTempDir::new("blr_enum_mirror");
    let dump = temp.create_file("rna.json");
    let ir = temp.create_file("schema_ir.json");
    let out = temp.path("output.rs");
    let report = temp.path("report.json");

    // Minimal RNA-shaped dump: one kept USED_TYPE ("Camera") with a single enum property.
    // enum_items are RNA-style [identifier, name, description, icon, value]; the provider reads
    // item[0] as the Python member name.
    let rna = r#"{"blender_version":[5,2,0],"blender_version_string":"5.2.0 LTS","counts":{"types":1,"operators":0,"functions":0,"functions_on_types":0,"function_args_total":0,"operator_args_total":0,"properties_total":1,"enum_properties":1,"typed_pointer_props":0,"max_inheritance_depth":0},"types":{"Camera":{"module":"bpy.types","base":null,"bases":[],"nested":null,"n_functions":0,"functions":[],"properties":[{"identifier":"test_enum","type":"enum","subtype":"","is_array":false,"array_length":0,"array_dimensions":[],"is_readonly":false,"is_required":false,"is_never_none":false,"is_argument_optional":false,"default_str":"","fixed_type":null,"collection_srna":null,"is_enum_flag":false,"enum_items":[["ALPHA","Alpha","",0,0],["BETA","Beta","",0,0],["AL_PHA","Al pha","",0,0],["al_pha","al pha","",0,0],["3GAMMA","3 gamma","",0,0],["self","self","",0,0],["SELF","SELF","",0,0],["!!!","","",0,0],["@#$","","",0,0]]}] }},"operators":{}}"#;
    fs::write(&dump, rna).expect("write synthetic RNA dump");
    dump.assert_path_identity();

    // Step 1 — the REAL provider (this is where sanitize_variant dedups/drops).
    // The synthetic dump deliberately contains only "Camera", so every other real
    // USED_TYPES entry is absent — which the provider hard-rejects by default. This
    // fixture passes the explicit test-only escape hatch; the freshness check above still
    // runs the provider strict against the real schema.
    let step1 = Command::new(provenance::python_interpreter())
        .arg(&provenance.provider_path)
        .arg("--reserved-output")
        .arg("--allow-absent-used-types")
        .arg(dump.path())
        .arg(ir.path())
        .status()
        .expect("failed to spawn the provider interpreter for build_schema_ir.py");
    assert!(
        step1.success(),
        "provider failed on the synthetic enum dump"
    );
    dump.assert_path_identity();
    ir.assert_path_identity();
    provenance.assert_ir_bound(ir.path());

    // Step 2 — the generator must accept the provider's kept set without a collision/reject.
    let mut command = provenance.generator_command();
    command.env("CARGO_TARGET_DIR", temp.path("generator-target"));
    let output = command
        .arg("--ir")
        .arg(ir.path())
        .arg("-o")
        .arg(&out)
        .arg("--report")
        .arg(&report)
        .args(provenance.emit_flags())
        .output()
        .expect("failed to spawn pyo3_bindgen CLI");
    assert!(
        output.status.success(),
        "generator rejected the provider's deduped enum ({}); sanitize_variant diverged from \
         enum_variant_ident (kept a colliding or unrepresentable member)\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let emitted = fs::read_to_string(&out)
        .unwrap_or_else(|error| panic!("read generated output {}: {error}", out.display()));

    let mut variants = emitted_variants(&emitted, "Camera_test_enum");
    variants.sort();
    let mut expected: Vec<String> = ["Alpha", "Beta", "AlPha", "V3gamma", "VSelf"]
        .iter()
        .map(ToString::to_string)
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
