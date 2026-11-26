//! Stage generated bindings in `OUT_DIR` and optionally configure static `CPython` embedding links.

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

/// Whether this build uses generated bindings.
///
/// Without `python`, `src/generated.rs` does not consume the staged 6.5 MB artifact.
fn python_feature_enabled() -> bool {
    env::var_os("CARGO_FEATURE_PYTHON").is_some()
}

/// Opt-in link configuration for embedding relocated static `CPython`, such as Blender's bundled
/// `python3.13` whose non-PIC archive ships outside the stale `sysconfig` `LIBDIR`.
///
/// Only this crate's executable targets are affected; ordinary `--features python` builds are
/// unchanged unless the shared environment knobs are set:
///
/// * `BLR_SYS_PYLIB_DIR` — archive directory added to native link search.
/// * `BLR_SYS_EMBED_NOPIE=1` — non-PIE links with exported host symbols, required by absolute
///   relocations and Python C extensions. Unsupported target OSes fail, even without `python`.
fn configure_embedded_python_link() {
    println!("cargo:rerun-if-env-changed=BLR_SYS_PYLIB_DIR");
    println!("cargo:rerun-if-env-changed=BLR_SYS_EMBED_NOPIE");

    // Validate the process-wide knob even without `python`; invalid settings fail closed.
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

/// Directives emitted for `BLR_SYS_EMBED_NOPIE=1` and `target_os`.
///
/// GNU/Linux flags for embedded static `CPython`. Other targets fail; the Emscripten bridge unsets
/// the knob.
fn embed_nopie_link_directives(target_os: &str) -> Result<Vec<String>, String> {
    if target_os != "linux" {
        return Err(format!(
            "BLR_SYS_EMBED_NOPIE=1 is supported only for Linux targets, but this build targets \
             CARGO_CFG_TARGET_OS={target_os:?}; unset BLR_SYS_EMBED_NOPIE or set it to `0`"
        ));
    }
    // `All` covers unit and integration harnesses; `-arg-tests` leaves the unit harness PIE.
    // These args apply only to this package's executables and do not propagate to dependents.
    let mut directives = vec![
        "cargo:rustc-link-arg=-no-pie".to_owned(),
        "cargo:rustc-link-arg=-Wl,--export-dynamic".to_owned(),
    ];
    // Static CPython's sysconfig `LIBS`/`SYSLIBS` are absent from hand-written
    // `PYO3_CONFIG_FILE`; list them even though modern glibc includes most.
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
    // Track the artifact even without `python`, so later feature builds rerun this script.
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
