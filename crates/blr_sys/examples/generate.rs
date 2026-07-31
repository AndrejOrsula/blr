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
//! The generator is the sibling `pyo3_bindgen` checkout, resolved as-is (latest; `pyo3_bindgen`
//! is considered stable). Override the generator binary with `PYO3_BINDGEN_BIN`, or its
//! Cargo.toml path with `PYO3_BINDGEN_MANIFEST_DIR` (defaults to
//! `../../../pyo3_bindgen/Cargo.toml`).

use std::{env, error::Error, path::PathBuf, process::Command};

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
        // blr's RNA-shaped IR declares its enum lowering per enum in the IR document
        // itself (`string_backed`: RNA enum properties are the member string with no
        // backing Python enum class; `plain_mirror`: flag enums sign off the plain
        // mirror — the typed `HashSet<Enum>` set-property lowering carries the set
        // semantics), and strict validation accepts required-after-defaulted
        // parameters unconditionally since the post-0.6 generator — so neither
        // `--lenient-ir` nor `--enum-string-backed` is needed anymore. The remaining
        // flag suppresses the per-method inherent forwarders (blr reaches members
        // through the `*Methods` traits). It MUST also be set in the drift-test
        // mirror (tests/generated_drift.rs) so `--check` regenerates byte-identical
        // output.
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
        // Explicit binary override: the caller owns generator provenance.
        return Command::new(bin);
    }
    let manifest = env::var_os("PYO3_BINDGEN_MANIFEST_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../pyo3_bindgen/Cargo.toml")
        });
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
