//! Build script: locates the generated bindings under `generated/`, copies them into `OUT_DIR`
//! and applies the optional `BLR_SYS_EMBED_NOPIE` link configuration.

use std::path::{Path, PathBuf};
use std::{env, fs};

const GENERATED_DIR: &str = "generated";
const BINDINGS: &str = "blr.rs";

fn main() {
    let manifest_dir = PathBuf::from(
        env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR should be set by Cargo"),
    );
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR should be set by Cargo"));

    copy_generated_artifact(
        &manifest_dir.join(GENERATED_DIR).join(BINDINGS),
        &out_dir.join(BINDINGS),
    );

    configure_embedded_python_link();
}

/// Whether the generated bindings are part of this build.
///
/// `src/generated.rs` — the only consumer of the staged artifact — is `#[cfg(feature = "python")]`,
/// so without the feature the 6.5 MB copy below is pure build-time cost.
fn python_feature_enabled() -> bool {
    env::var_os("CARGO_FEATURE_PYTHON").is_some()
}

/// Link configuration for *embedding* a relocated, statically-built `CPython` (e.g.
/// Blender's bundled `python3.13`, where `libpython3.13.a` is compiled **without**
/// `-fPIC` and ships at a path unrelated to the stale `sysconfig` `LIBDIR`).
///
/// This is entirely opt-in and only affects the final executable link of this
/// crate's own targets (tests / examples / bins) — never proc-macros or build
/// scripts — so ordinary `--features python` builds are unchanged unless the env
/// knobs below are set:
///
/// * `BLR_SYS_PYLIB_DIR` — directory containing `libpython3.13.a`; emitted as an
///   extra native link-search path so the linker can actually find the archive.
/// * `BLR_SYS_EMBED_NOPIE=1` — link the test/example/bin executables as non-PIE
///   with `--export-dynamic`, which is required because the static `libpython.a`
///   carries absolute (`R_X86_64_32`) relocations and because the embedded
///   interpreter's C extensions (`bpy`, lib-dynload `*.so`) resolve Python C-API
///   symbols from the host executable. Linux targets only: any other target OS fails the
///   build, with or without the `python` feature, instead of receiving these flags.
fn configure_embedded_python_link() {
    println!("cargo:rerun-if-env-changed=BLR_SYS_PYLIB_DIR");
    println!("cargo:rerun-if-env-changed=BLR_SYS_EMBED_NOPIE");

    // Parse the knob, and check its target, even for a no-Python build: an invalid process-wide
    // setting must fail closed instead of being silently accepted merely because linkage is
    // currently disabled.
    let embed_nopie_links = if embed_nopie_enabled() {
        embed_nopie_link_directives(&target_os()).unwrap_or_else(|error| panic!("{error}"))
    } else {
        Vec::new()
    };
    if !python_feature_enabled() {
        return;
    }

    if let Some(lib_dir) = env::var_os("BLR_SYS_PYLIB_DIR") {
        println!(
            "cargo:rustc-link-search=native={}",
            Path::new(&lib_dir).display()
        );
    }

    for directive in embed_nopie_links {
        println!("{directive}");
    }
}

/// Cargo directives that `BLR_SYS_EMBED_NOPIE=1` emits for `target_os`.
///
/// `-no-pie`, `--export-dynamic` and the system libraries below are GNU/Linux link conventions for
/// an embedded static `CPython`. Every other target fails loudly instead of receiving them; the
/// Emscripten bridge build (`web/runtime/build-bridge-staticlib.sh`) unsets the knob.
fn embed_nopie_link_directives(target_os: &str) -> Result<Vec<String>, String> {
    if target_os != "linux" {
        return Err(format!(
            "BLR_SYS_EMBED_NOPIE=1 is supported only for Linux targets, but this build targets \
             CARGO_CFG_TARGET_OS={target_os:?}; unset BLR_SYS_EMBED_NOPIE or set it to `0`"
        ));
    }
    // The `All` form covers BOTH this crate's library unit-test harness
    // (`cargo test --lib`) AND its integration tests; `-arg-tests` alone would leave
    // the lib harness PIE and it would fail to link against the non-PIC static
    // `libpython.a`. `rustc-link-arg` applies only to this package's own executable
    // artifacts (tests + the std-only `generate` example, which carries no Python
    // symbols) and never propagates to dependents; the library itself is an rlib
    // (archived, not linked), so ordinary library / proc-macro (PIC) builds are
    // untouched.
    let mut directives = vec![
        "cargo:rustc-link-arg=-no-pie".to_owned(),
        "cargo:rustc-link-arg=-Wl,--export-dynamic".to_owned(),
    ];
    // A statically-linked CPython pulls in its interpreter's transitive system
    // dependencies (these come from python's `sysconfig` `LIBS`/`SYSLIBS`, which a
    // hand-written `PYO3_CONFIG_FILE` does not carry). All are folded into glibc on
    // modern Linux except `-lm`, but listing them is harmless and order-robust.
    directives.extend(
        ["pthread", "dl", "util", "m"].map(|lib| format!("cargo:rustc-link-lib=dylib={lib}")),
    );
    Ok(directives)
}

fn target_os() -> String {
    env::var("CARGO_CFG_TARGET_OS").expect("CARGO_CFG_TARGET_OS should be set by Cargo")
}

fn embed_nopie_enabled() -> bool {
    match env::var("BLR_SYS_EMBED_NOPIE") {
        Ok(value) => parse_embed_nopie(Some(&value)).unwrap_or_else(|error| panic!("{}", error)),
        Err(env::VarError::NotPresent) => parse_embed_nopie(None).expect("unset is valid"),
        Err(env::VarError::NotUnicode(_)) => {
            panic!("BLR_SYS_EMBED_NOPIE must be `0` or `1`, not non-Unicode data")
        }
    }
}

fn parse_embed_nopie(value: Option<&str>) -> Result<bool, String> {
    match value {
        None | Some("0") => Ok(false),
        Some("1") => Ok(true),
        Some(other) => Err(format!(
            "BLR_SYS_EMBED_NOPIE must be `0` or `1`, got {other:?}"
        )),
    }
}

fn copy_generated_artifact(source: &Path, destination: &Path) {
    // Always declared, so enabling the feature later still re-runs this script when the committed
    // artifact changes.
    println!("cargo:rerun-if-changed={}", source.display());
    if !python_feature_enabled() {
        return;
    }
    let bytes = fs::read(source).unwrap_or_else(|error| {
        panic!(
            "failed to read generated blr_sys artifact '{}': {error}",
            source.display()
        )
    });
    fs::write(destination, bytes).unwrap_or_else(|error| {
        panic!(
            "failed to stage generated blr_sys artifact '{}': {error}",
            destination.display()
        )
    });
}

#[cfg(test)]
mod tests {
    use super::{embed_nopie_link_directives, parse_embed_nopie};

    #[test]
    fn embed_nopie_values_are_explicit() {
        assert_eq!(parse_embed_nopie(None), Ok(false));
        assert_eq!(parse_embed_nopie(Some("0")), Ok(false));
        assert_eq!(parse_embed_nopie(Some("1")), Ok(true));
        assert!(
            parse_embed_nopie(Some("true")).is_err(),
            "BLR_SYS_EMBED_NOPIE must reject unsupported value `true`"
        );
    }

    #[test]
    fn embed_nopie_link_directives_are_linux_only() {
        assert_eq!(
            embed_nopie_link_directives("linux"),
            Ok([
                "cargo:rustc-link-arg=-no-pie",
                "cargo:rustc-link-arg=-Wl,--export-dynamic",
                "cargo:rustc-link-lib=dylib=pthread",
                "cargo:rustc-link-lib=dylib=dl",
                "cargo:rustc-link-lib=dylib=util",
                "cargo:rustc-link-lib=dylib=m",
            ]
            .map(str::to_owned)
            .to_vec())
        );
        for target_os in [
            "emscripten",
            "unknown",
            "wasi",
            "macos",
            "windows",
            "android",
        ] {
            let error = embed_nopie_link_directives(target_os)
                .expect_err("a non-Linux target must reject the Linux link flags");
            assert!(
                error.contains("BLR_SYS_EMBED_NOPIE=1 is supported only for Linux targets")
                    && error.contains(&format!("CARGO_CFG_TARGET_OS={target_os:?}")),
                "{target_os}: {error}"
            );
        }
    }
}
