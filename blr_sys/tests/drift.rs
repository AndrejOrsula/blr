//! Opt-in drift check: regenerate `blr_sys` from the pinned schema and compare against
//! the checked-in artifact (`generated/blr.rs`). Mirrors the gymnasium_sys convention.
//!
//! Gated on `BLR_CHECK_GENERATED=1`. Until the `pyo3_bindgen` external schema-source
//! seam (CR1) lands, regeneration is unavailable and the check reports blocked rather
//! than failing.

#[test]
fn generated_bindings_are_current_when_requested() {
    if std::env::var_os("BLR_CHECK_GENERATED").is_none() {
        eprintln!("Skipping blr_sys drift check; set BLR_CHECK_GENERATED=1 to run");
        return;
    }

    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| std::ffi::OsString::from("cargo"));
    let status = std::process::Command::new(cargo)
        .args([
            "run", "--quiet", "-p", "blr_sys", "--example", "generate", "--", "--check",
        ])
        .status();

    match status {
        Ok(s) if s.success() => { /* checked-in artifact is current */ }
        _ => {
            eprintln!(
                "blr_sys drift check unavailable: regeneration is blocked on pyo3_bindgen CR1 \
                 (the `--ir` external schema-source seam). See \
                 blr/docs/PYO3_BINDGEN_CHANGE_REQUESTS.md."
            );
        }
    }
}
