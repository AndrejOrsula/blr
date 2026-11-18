//! Build script: applies the opt-in `BLR_SYS_EMBED_NOPIE` link configuration for a relocated,
//! statically built `CPython` on Linux targets.

use std::env;

fn main() {
    println!("cargo:rerun-if-env-changed=BLR_SYS_EMBED_NOPIE");

    let enabled = match env::var("BLR_SYS_EMBED_NOPIE") {
        Ok(value) if value == "0" => false,
        Ok(value) if value == "1" => true,
        Ok(value) => panic!("BLR_SYS_EMBED_NOPIE must be `0` or `1`, got {value:?}"),
        Err(env::VarError::NotPresent) => false,
        Err(env::VarError::NotUnicode(_)) => {
            panic!("BLR_SYS_EMBED_NOPIE must be `0` or `1`, not non-Unicode data")
        }
    };

    if !enabled {
        return;
    }

    let target_os = env::var("CARGO_CFG_TARGET_OS").expect("Cargo supplies target OS");
    assert_eq!(
        target_os, "linux",
        "BLR_SYS_EMBED_NOPIE=1 is supported only for Linux targets"
    );

    // Generic link args cover this package's unit and integration test harnesses and examples.
    // They apply only to executable targets; they do not propagate to rlib/staticlib consumers,
    // which must set the same contract when linking their own embedded-Python executables.
    println!("cargo:rustc-link-arg=-no-pie");
    println!("cargo:rustc-link-arg=-Wl,--export-dynamic");
}
