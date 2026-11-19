//! Generator for `blr_sys`: pinned RNA dump -> generic `SchemaIr` envelope -> `pyo3_bindgen` emit.
//!
//! Pipeline:
//! 1. `python3 tools/build_schema_ir.py schema/rna_5_2.json <tmp>/schema_ir.json` — the
//!    Blender-RNA -> generic-IR translation, emitting the versioned external-IR
//!    envelope (`{"schema_version": 1, "schema": {...}}`). Lives in blr so
//!    `pyo3_bindgen` stays Blender-free. The provider validates pinned schema
//!    invariants before emitting.
//! 2. `pyo3_bindgen --ir <tmp>/schema_ir.json -o <private-tmp>/generated.rs --report ...` —
//!    the generic `SchemaIr` -> Rust emit via the external schema-source seam. The owner then
//!    stages that completed artifact beside `generated/blr.rs` and publishes it atomically.
//!
//! ```bash
//! cargo run -p blr_sys --example generate            # regenerate generated/blr.rs
//! cargo run -p blr_sys --example generate -- --check # verify committed output is fresh
//! ```
//! The generator identity is PINNED by the committed `generated/provenance.json`
//! manifest (shared rules in `tests/support/provenance.rs`): the resolved checkout —
//! `PYO3_BINDGEN_MANIFEST_DIR` (a Cargo.toml path despite the legacy name), defaulting
//! to `../../../pyo3_bindgen/Cargo.toml` — must be at exactly the manifest's recorded
//! revision with a clean tree, and the child's `PYO3_BINDGEN_PYO3_VERSION` comes from
//! the manifest. `PYO3_BINDGEN_BIN` still overrides the binary, but only together with
//! the explicit `PYO3_BINDGEN_BIN_UNPINNED_OK=1` acknowledgment. After an intentional
//! regeneration that changes inputs or output, update `generated/provenance.json` in
//! the same change (the drift gate binds it to the artifact).

#[path = "../tests/support/provenance.rs"]
mod provenance;

use std::error::Error;
use std::ffi::OsString;
use std::fmt::{self, Display, Formatter};
use std::path::PathBuf;
use std::process::Command;
use std::{env, io};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Mode {
    Generate,
    Check,
    Help,
}

fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Mode, String> {
    let args: Vec<_> = args.into_iter().collect();
    match args.as_slice() {
        [] => Ok(Mode::Generate),
        [arg] if arg == "--check" => Ok(Mode::Check),
        [arg] if arg == "--help" || arg == "-h" => Ok(Mode::Help),
        _ => Err(format!(
            "unsupported generator arguments: {}\n{}",
            args.iter()
                .map(|arg| arg.to_string_lossy())
                .collect::<Vec<_>>()
                .join(" "),
            usage()
        )),
    }
}

fn usage() -> &'static str {
    "usage: generate [--check | --help]"
}

#[derive(Debug)]
struct ProviderStatusError {
    command: String,
    source: io::Error,
}

impl Display for ProviderStatusError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "RNA -> SchemaIr provider command failed to start or wait (command: {}): {}",
            self.command, self.source
        )
    }
}

impl Error for ProviderStatusError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.source)
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let mode = parse_args(env::args_os().skip(1))?;
    if mode == Mode::Help {
        println!("{}", usage());
        return Ok(());
    }
    let check = mode == Mode::Check;
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let temp = provenance::SecureTempDir::new("blr_sys_generate");

    // Fail-closed provenance: the committed manifest is the canonical generator
    // identity; resolving the generator below asserts the pinned revision + clean
    // tree (or the acknowledged `PYO3_BINDGEN_BIN` escape). Unlike the drift gate,
    // regeneration does NOT require the schema/provider hashes to match the
    // manifest — regenerating after an intentional input change is this example's
    // job — but the drift gate will fail until the manifest is updated to match.
    let provenance = provenance::load(&root);
    if check {
        provenance.assert_inputs_fresh();
    }
    provenance.assert_output_bound();
    let dump = &provenance.schema_path;
    let provider = &provenance.provider_path;
    let ir_out = temp.create_file("schema_ir.json");
    let generated = &provenance.output_path;
    let mut staged_output = (!check).then(|| provenance::AtomicOutput::new(generated));
    let generated_temp = (!check).then(|| temp.path("generated.rs"));
    let report = temp.path("report.json");

    // Step 1 — RNA -> generic SchemaIr envelope (always runs; deterministic transform).
    let mut provider_cmd =
        Command::new(env::var_os("PYO3_PYTHON").unwrap_or_else(|| OsString::from("python3")));
    provider_cmd
        .env_remove("BLR_SCHEMA_IR_ALLOW_ABSENT_USED_TYPES")
        .arg(provider)
        .arg("--reserved-output")
        .arg(dump)
        .arg(ir_out.path());
    let status = provider_cmd
        .status()
        .map_err(|source| ProviderStatusError {
            command: format!("{provider_cmd:?}"),
            source,
        })?;
    if !status.success() {
        return Err("RNA -> SchemaIr provider (tools/build_schema_ir.py) failed".into());
    }
    ir_out.assert_path_identity();
    provenance.assert_ir_bound(ir_out.path());
    eprintln!("[1/2] SchemaIr ready -> {}", ir_out.path().display());

    // Step 2 — generic SchemaIr -> Rust via the pyo3_bindgen `--ir` seam.
    //
    // `-o`/`--report` are passed in BOTH modes: under `--check` the CLI uses the
    // output path as the existing-file comparison target (it diffs, it does not
    // write), and `--check` requires that target to be set. A normal regeneration
    // emits into the private temporary directory, then the owner copies the
    // completed artifact into a same-directory staging path and publishes it only
    // after the child succeeds.
    let generated_for_emit = generated_temp.as_deref().unwrap_or(generated.as_path());
    let mut cmd = provenance.generator_command();
    cmd.env("CARGO_TARGET_DIR", temp.path("generator-target"));
    cmd.arg("--ir")
        .arg(ir_out.path())
        .arg("-o")
        .arg(generated_for_emit)
        .arg("--report")
        .arg(&report)
        // blr's RNA-shaped IR declares its enum lowering per enum in the IR document
        // itself (`string_backed`: RNA enum properties are the member string with no
        // backing Python enum class; `plain_mirror`: flag enums sign off the plain
        // mirror — the typed `HashSet<Enum>` set-property lowering carries the set
        // semantics), and strict validation accepts required-after-defaulted
        // parameters unconditionally in the pinned generator — so neither
        // `--lenient-ir` nor `--enum-string-backed` is needed anymore. The remaining
        // flag suppresses the per-method inherent forwarders (blr reaches members
        // through the `*Methods` traits). It MUST also be set in the drift-test
        // mirror (tests/generated_drift.rs) so `--check` regenerates byte-identical
        // output, and it is recorded in generated/provenance.json `flags`.
        .args(provenance.emit_flags());
    if check {
        cmd.arg("--check");
    }
    let status = cmd.status();
    match status {
        Ok(s) if s.success() => {
            if let Some(staged) = staged_output.as_mut() {
                staged.stage_from(generated_temp.as_deref().expect("generation output path"))
                    .map_err(|error| {
                        format!(
                            "[2/2] generated artifact could not be staged for durable replacement of {}: {error}",
                            generated.display()
                        )
                    })?;
                staged.publish().map_err(|error| {
                    format!(
                        "[2/2] emitted staging file but durable replacement of {} failed: {error}",
                        generated.display()
                    )
                })?;
            }
            if check {
                eprintln!("[2/2] up to date -> {}", generated.display());
            } else {
                eprintln!("[2/2] emitted -> {}", generated.display());
                eprintln!(
                    "      if the bytes changed, update generated/provenance.json \
                     (schema/provider/output hashes + counts) in the same change"
                );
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
            ir_out.path().display()
        )
        .into()),
    }
}

#[cfg(test)]
mod tests {
    use super::{Mode, parse_args};
    use std::ffi::OsString;

    #[test]
    fn accepts_only_supported_generator_modes() {
        assert_eq!(
            parse_args([]).expect("no arguments select generation mode"),
            Mode::Generate
        );
        assert_eq!(
            parse_args([OsString::from("--check")]).expect("--check selects check mode"),
            Mode::Check
        );
        assert_eq!(
            parse_args([OsString::from("--help")]).expect("--help selects help mode"),
            Mode::Help
        );
        assert_eq!(
            parse_args([OsString::from("-h")]).expect("-h selects help mode"),
            Mode::Help
        );
        assert!(
            parse_args([OsString::from("--chek")]).is_err(),
            "misspelled generator flag should be rejected"
        );
        assert!(
            parse_args([OsString::from("--check"), OsString::from("--check")]).is_err(),
            "duplicate generator flags should be rejected"
        );
        assert!(
            parse_args([OsString::from("output.rs")]).is_err(),
            "positional generator arguments should be rejected"
        );
    }
}
