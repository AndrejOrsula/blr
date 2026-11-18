//! Compile/runtime guard for stable, convenience, and explicit raw facade tiers.
#![expect(
    unused_qualifications,
    clippy::absolute_paths,
    reason = "fully qualified paths assert that the root, prelude, and raw facade paths remain public"
)]

use blr::prelude::*;

fn assert_prelude_traits<T: ObjectExt + ObjectPhysicsExt>() {}

fn raw_bpy_path(py: pyo3::Python<'_>) -> BlResult<Option<Object>> {
    blr::raw::bpy::context_manifest::active_object(py)
}

fn public_bpy_version(access: SessionAccess<'_, '_>) -> BlResult<semver::Version> {
    let version: semver::Version = blr::bpy_version(access)?;
    Ok(version)
}

fn prelude_bpy_path(py: pyo3::Python<'_>) -> BlResult<Option<Object>> {
    blr::prelude::bpy::context_manifest::active_object(py)
}

fn prelude_bpy_version(access: SessionAccess<'_, '_>) -> BlResult<semver::Version> {
    let version: semver::Version = blr::prelude::bpy_version(access)?;
    Ok(version)
}

#[test]
fn facade_tiers_remain_reachable() {
    // Stable named module.
    let _ = std::any::type_name::<blr::types::Object>();

    // Existing convenience root and prelude paths.
    let _ = std::any::type_name::<blr::Object>();
    let _ = std::any::type_name::<blr::prelude::Object>();
    assert_prelude_traits::<Object>();

    // New explicit raw grouping plus retained root compatibility aliases.
    let _ = std::any::type_name::<blr::raw::pyo3::Python<'static>>();
    let _ = std::any::type_name::<blr::pyo3::Python<'static>>();
    let _ = raw_bpy_path;
    let _ = public_bpy_version;

    // Existing prelude paths remain available alongside the explicit raw/root paths.
    let _ = prelude_bpy_path;
    let _ = prelude_bpy_version;
}
