//! Generator for `blr_sys`: pinned RNA dump -> generic SchemaIr -> `pyo3_bindgen` emit.
//!
//! Pipeline:
//! 1. `python3 tools/build_schema_ir.py schema/rna_5_2.json <tmp>/schema_ir.json` — the
//!    Blender-RNA -> generic-IR translation. Lives in blr (the zero-Blender invariant keeps
//!    `pyo3_bindgen` Blender-free). Validated: 14/14 schema counts reconcile + per-CR
//!    consumability audit passes.
//! 2. `pyo3_bindgen --ir <tmp>/schema_ir.json -o generated/blr.rs --report ...` — the
//!    GENERIC SchemaIr -> Rust emit, via the `pyo3_bindgen` external schema-source seam
//!    (CR1, the `--ir` flag; landed).
//!
//! ```bash
//! cargo run -p blr_sys --example generate            # regenerate generated/blr.rs
//! cargo run -p blr_sys --example generate -- --check # verify committed output is fresh
//! ```
//! Override the generator with `PYO3_BINDGEN_BIN`, or its Cargo.toml path with
//! `PYO3_BINDGEN_MANIFEST_DIR` (defaults to `../../pyo3_bindgen/Cargo.toml`).
//!
//! Unless `PYO3_BINDGEN_BIN` is set, the resolved sibling checkout's `git HEAD` is asserted to
//! equal the documented pin (`generated/pyo3_bindgen.pin`) BEFORE emitting: a checkout that has
//! drifted off the pin must not silently overwrite `generated/blr.rs` from an unpinned generator.

use std::{env, error::Error, path::PathBuf, process::Command};

/// The pinned `pyo3_bindgen` commit that produced the committed `generated/blr.rs`. Single machine
/// -readable source of truth (mirrored in prose in `generated/README.md` and in the CI drift job).
const PYO3_BINDGEN_PIN: &str = include_str!("../generated/pyo3_bindgen.pin");

fn main() -> Result<(), Box<dyn Error>> {
    let check = env::args().skip(1).any(|a| a == "--check");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let dump = root.join("schema/rna_5_2.json");
    let provider = root.join("tools/build_schema_ir.py");
    let ir_out = env::temp_dir().join(format!("blr_sys_schema_ir_{}.json", std::process::id()));
    let generated = root.join("generated/blr.rs");
    let report = root.join("generated/blr.report.json");

    // Step 1 — RNA -> generic SchemaIr (always runs; deterministic data transform).
    let status = Command::new("python3")
        .arg(&provider)
        .arg(&dump)
        .arg(&ir_out)
        .status()?;
    if !status.success() {
        let _ = std::fs::remove_file(&ir_out);
        return Err("RNA -> SchemaIr provider (tools/build_schema_ir.py) failed".into());
    }
    eprintln!("[1/2] SchemaIr ready -> {}", ir_out.display());

    // Step 2 — generic SchemaIr -> Rust via the pyo3_bindgen `--ir` seam (CR1).
    //
    // `-o`/`--report` are passed in BOTH modes: under `--check` the CLI uses the
    // output path as the existing-file comparison target (it diffs, it does not
    // write), and `--check` requires that target to be set.
    let mut cmd = pyo3_bindgen_command();
    cmd.arg("--ir")
        .arg(&ir_out)
        .arg("-o")
        .arg(&generated)
        .arg("--report")
        .arg(&report)
        // blr's RNA-shaped IR needs lenient acceptance (required-after-defaulted params +
        // is_flag/is_open enums) and suppresses the per-method inherent forwarders (blr reaches
        // members through the `*Methods` traits). Both flags MUST also be set in the drift-test
        // mirror (tests/generated_drift.rs) so `--check` regenerates byte-identical output.
        .arg("--lenient-ir")
        .arg("--no-inherent-forwarders");
    if check {
        cmd.arg("--check");
    }
    let status = cmd.status();
    let _ = std::fs::remove_file(&ir_out);
    match status {
        Ok(s) if s.success() => {
            if check {
                eprintln!("[2/2] up to date -> {}", generated.display());
            } else {
                eprintln!("[2/2] emitted -> {}", generated.display());
            }
            Ok(())
        }
        Ok(s) if check => Err(format!(
            "[2/2] DRIFT: committed {} is stale vs the pinned schema (exit {s}). \
             Re-run `cargo run -p blr_sys --example generate` to regenerate.",
            generated.display()
        )
        .into()),
        result => Err(format!(
            "[2/2] pyo3_bindgen `--ir` emit failed (result: {result:?}). \
             The generic SchemaIr was at {}.",
            ir_out.display()
        )
        .into()),
    }
}

fn pyo3_bindgen_command() -> Command {
    if let Some(bin) = env::var_os("PYO3_BINDGEN_BIN") {
        // Explicit binary override: the caller owns generator provenance; the git pin is unchecked.
        return Command::new(bin);
    }
    let manifest = env::var_os("PYO3_BINDGEN_MANIFEST_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../pyo3_bindgen/Cargo.toml")
        });
    assert_generator_pinned(&manifest);
    let mut command =
        Command::new(env::var_os("CARGO").unwrap_or_else(|| std::ffi::OsString::from("cargo")));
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

/// Fail fast if the `pyo3_bindgen` checkout resolved from `manifest` is not at the documented pin
/// (`generated/pyo3_bindgen.pin`).
///
/// Without this a sibling checkout that has drifted off the pin would silently regenerate
/// `generated/blr.rs` from an unpinned generator (or spuriously fail the drift gate) — the whole
/// point of the "committed output == verbatim pinned-generator output" invariant. A checkout at the
/// pin (including a detached `git worktree add <dir> <pin>`) passes. Only skipped when the HEAD
/// cannot be determined (not a git repo, or `git` unavailable), where it warns rather than blocks.
fn assert_generator_pinned(manifest: &std::path::Path) {
    let pin = PYO3_BINDGEN_PIN.trim();
    let repo = manifest.parent().unwrap_or(manifest);
    match Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["rev-parse", "HEAD"])
        .output()
    {
        Ok(out) if out.status.success() => {
            let head = String::from_utf8_lossy(&out.stdout);
            let head = head.trim();
            assert!(
                head == pin,
                "pyo3_bindgen checkout at {} is at HEAD {head}, not the pinned {pin} \
                 (generated/pyo3_bindgen.pin). Check out the pin (`git worktree add <dir> {pin}` is \
                 the safe way to avoid disturbing the sibling checkout), or set PYO3_BINDGEN_BIN to \
                 a binary built from the pin.",
                repo.display()
            );
        }
        _ => eprintln!(
            "warning: could not determine the pyo3_bindgen checkout HEAD at {} to verify pin {pin}; \
             proceeding unverified",
            repo.display()
        ),
    }
}
