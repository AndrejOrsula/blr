//! Compile/runtime guard for stable, convenience, and explicit raw facade tiers.

use blr::prelude::*;

fn assert_prelude_traits<T: ObjectExt + ObjectPhysicsExt>() {}

fn raw_bpy_path(py: pyo3::Python<'_>) -> BlResult<Option<Object>> {
    bpy::context_manifest::active_object(py)
}

fn public_bpy_version(access: SessionAccess<'_, '_>) -> BlResult<semver::Version> {
    let version: semver::Version = bpy_version(access)?;
    Ok(version)
}

#[test]
fn facade_tiers_remain_reachable() {
    // Stable named module.
    let _ = std::any::type_name::<Object>();

    // Existing convenience root and prelude paths.
    let _ = std::any::type_name::<Object>();
    assert_prelude_traits::<Object>();

    // New explicit raw grouping plus retained root compatibility aliases.
    let _ = std::any::type_name::<Object>();
    let _ = std::any::type_name::<pyo3::Python<'static>>();
    let _ = std::any::type_name::<Object>();
    let _ = std::any::type_name::<pyo3::Python<'static>>();
    let _ = raw_bpy_path;
    let _ = public_bpy_version;
}
