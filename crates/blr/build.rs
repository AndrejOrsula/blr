//! Link configuration for embedding a relocated, statically-built `CPython` (Blender's
//! bundled `python3.13`, whose `libpython3.13.a` is built without `-fPIC`).
//!
//! This mirrors `blr_sys`'s build script, but for `blr`'s OWN test executables. Cargo's
//! `cargo:rustc-link-arg*` instructions apply to the emitting crate's own artifacts and
//! do NOT propagate to dependent crates, so `blr_sys` linking its own tests non-PIE does
//! not cover `blr`'s test binaries. `blr` therefore emits the same `-no-pie` /
//! `--export-dynamic` link args for its own test executables.
//!
//! Entirely opt-in via `BLR_SYS_EMBED_NOPIE`: a no-op when unset, so ordinary builds and
//! CI are unchanged. The env var names are shared with `blr_sys` so a single environment
//! (e.g. the Docker image) drives both crates.
//!
//! * `BLR_SYS_PYLIB_DIR` — directory containing `libpython3.13.a` (native link-search).
//! * `BLR_SYS_EMBED_NOPIE=1` — link `blr`'s test executables non-PIE with
//!   `--export-dynamic` (the static `libpython.a` carries absolute `R_X86_64_32`
//!   relocations, and the embedded interpreter's C extensions resolve Python C-API
//!   symbols from the host executable). Linux targets only: any other target OS fails
//!   the build instead of receiving these Linux link flags.
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

fn main() {
    let manifest_dir = PathBuf::from(
        env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR should be set by Cargo"),
    );
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR should be set by Cargo"));

    stage_readme(&readme_source(&manifest_dir), &out_dir.join("README.md"));
    stage_root_readme(&manifest_dir, &out_dir.join("ROOT_README.md"));
    emit_build_identity();

    println!("cargo:rerun-if-env-changed=BLR_SYS_PYLIB_DIR");
    println!("cargo:rerun-if-env-changed=BLR_SYS_EMBED_NOPIE");

    // Opt-in via the shared env knob. Unlike `blr_sys` (where pyo3 is optional and its
    // `python` feature gates linkage), `blr` ALWAYS links libpython — through its
    // `blr_sys = { features = ["python"] }` dependency and its non-optional `pyo3` dep —
    // so there is no feature to gate on; the env knob is the switch.
    if !embed_nopie_enabled() {
        return;
    }
    // Checked before any directive is printed, so a non-Linux target receives none of them.
    let embed_nopie_links =
        embed_nopie_link_directives(&target_os()).unwrap_or_else(|error| panic!("{error}"));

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

// Private compile-time metadata for application diagnostics. No timestamps or Git access:
// the same code also runs from an extracted package without repository metadata.
fn emit_build_identity() {
    for (cargo_name, report_name) in [
        ("TARGET", "BLR_BUILD_TARGET"),
        ("PROFILE", "BLR_BUILD_PROFILE"),
    ] {
        let value = env::var(cargo_name).expect("Cargo should supply build identity");
        println!("cargo:rustc-env={report_name}={value}");
    }
    println!("cargo:rerun-if-env-changed=RUSTC");
    let rustc = env::var_os("RUSTC").expect("Cargo should supply RUSTC");
    let output = Command::new(rustc)
        .arg("--version")
        .output()
        .expect("Rust compiler identity should be readable");
    assert!(output.status.success(), "rustc --version failed");
    let version = String::from_utf8(output.stdout).expect("Rust compiler identity should be UTF-8");
    println!("cargo:rustc-env=BLR_BUILD_RUSTC={}", version.trim());
}

fn readme_source(manifest_dir: &Path) -> PathBuf {
    let packaged = manifest_dir.join("README.md");
    if packaged.is_file() {
        packaged
    } else {
        manifest_dir.join("../../README.md")
    }
}

fn stage_readme(source: &Path, destination: &Path) {
    println!("cargo:rerun-if-changed={}", source.display());
    let bytes = fs::read(source).unwrap_or_else(|error| {
        panic!(
            "failed to read package README for doctests '{}': {error}",
            source.display()
        )
    });
    fs::write(destination, bytes).unwrap_or_else(|error| {
        panic!(
            "failed to stage README for doctests '{}': {error}",
            destination.display()
        )
    });
}

fn stage_root_readme(manifest_dir: &Path, destination: &Path) {
    if let Some(source) = workspace_root_readme(manifest_dir) {
        stage_readme(&source, destination);
    } else {
        // Extracted crates can have unrelated files two parents above their manifest. Do not treat
        // such a README as repository documentation; keep its compile-time include empty instead.
        fs::write(destination, "").unwrap_or_else(|error| {
            panic!(
                "failed to stage empty root README for doctests '{}': {error}",
                destination.display()
            )
        });
    }
}

fn workspace_root_readme(manifest_dir: &Path) -> Option<PathBuf> {
    let root = manifest_dir.join("../..").canonicalize().ok()?;
    let workspace_manifest = root.join("Cargo.toml");
    let member_manifest = root.join("crates/blr/Cargo.toml");
    if member_manifest.canonicalize().ok()?
        != manifest_dir.join("Cargo.toml").canonicalize().ok()?
    {
        return None;
    }

    let manifest = fs::read_to_string(workspace_manifest).ok()?;
    if !manifest.lines().any(|line| line.trim() == "[workspace]")
        || !manifest.contains("\"crates/blr\"")
    {
        return None;
    }

    let readme = root.join("README.md");
    readme.is_file().then_some(readme)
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
    // The `All` form (NOT `-tests`) so BOTH this crate's library unit-test harness
    // (`cargo test --lib`, which the Docker `--all-targets` step builds) AND its
    // integration tests link non-PIE — `-tests` alone would leave the lib harness PIE,
    // and it would fail against the non-PIC static `libpython3.13.a`. Safe because `blr`
    // has no cdylib, so this touches only `blr`'s own executables (including examples)
    // and never propagates to dependents.
    let mut directives = vec![
        "cargo:rustc-link-arg=-no-pie".to_owned(),
        "cargo:rustc-link-arg=-Wl,--export-dynamic".to_owned(),
    ];
    // Transitive system deps of a statically-linked CPython (python's sysconfig
    // LIBS/SYSLIBS, absent from a hand-written PYO3_CONFIG_FILE). Folded into glibc
    // except -lm on modern Linux; listing all is harmless + order-robust.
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

#[cfg(test)]
mod tests {
    use super::{embed_nopie_link_directives, parse_embed_nopie, workspace_root_readme};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::{env, fs, process};

    static NEXT_FIXTURE: AtomicUsize = AtomicUsize::new(0);

    fn fixture_root() -> PathBuf {
        env::temp_dir().join(format!(
            "blr-build-readme-{}-{}",
            process::id(),
            NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed)
        ))
    }

    #[test]
    fn root_readme_requires_the_blr_workspace_member_identity() {
        let root = fixture_root();
        let package = root.join("crates/blr");
        fs::create_dir_all(&package).expect("create workspace fixture");
        fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/blr\"]\n",
        )
        .expect("write workspace manifest");
        fs::write(package.join("Cargo.toml"), "[package]\nname = \"blr\"\n")
            .expect("write package manifest");
        fs::write(root.join("README.md"), "workspace docs").expect("write workspace README");
        assert_eq!(
            workspace_root_readme(&package),
            Some(root.join("README.md"))
        );

        let extracted_root = root.join("extracted");
        let extracted_package = extracted_root.join("blr");
        fs::create_dir_all(&extracted_package).expect("create extracted package fixture");
        fs::write(
            extracted_root.join("Cargo.toml"),
            "unrelated parent manifest",
        )
        .expect("write unrelated parent manifest");
        fs::write(extracted_root.join("README.md"), "unrelated parent README")
            .expect("write unrelated parent README");
        fs::write(
            extracted_package.join("Cargo.toml"),
            "[package]\nname = \"blr\"\n",
        )
        .expect("write extracted package manifest");
        assert_eq!(workspace_root_readme(&extracted_package), None);

        fs::remove_dir_all(root).expect("remove README staging fixture");
    }

    #[test]
    fn embed_nopie_values_are_explicit() {
        assert_eq!(parse_embed_nopie(None), Ok(false));
        assert_eq!(parse_embed_nopie(Some("0")), Ok(false));
        assert_eq!(parse_embed_nopie(Some("1")), Ok(true));
        assert!(
            parse_embed_nopie(Some("true")).is_err(),
            "true is not a valid BLR_SYS_EMBED_NOPIE value"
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
