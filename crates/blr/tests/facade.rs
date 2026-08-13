//! Compile/runtime guard for stable, convenience, and explicit raw facade tiers.

use blr::prelude::*;

fn assert_prelude_traits<T: ObjectExt + ObjectPhysicsExt>() {}

fn raw_bpy_path(py: blr::raw::pyo3::Python<'_>) -> blr::BlResult<Option<blr::Object>> {
    blr::raw::bpy::context_manifest::active_object(py)
}

#[test]
fn facade_tiers_remain_reachable() {
    // Stable named module.
    let _ = std::any::type_name::<blr::types::Object>();

    // Existing convenience root and prelude paths.
    let _ = std::any::type_name::<blr::Object>();
    assert_prelude_traits::<Object>();

    // New explicit raw grouping plus retained root compatibility aliases.
    let _ = std::any::type_name::<blr::raw::blr_sys::bpy::types::Object>();
    let _ = std::any::type_name::<blr::raw::pyo3::Python<'static>>();
    let _ = std::any::type_name::<blr::blr_sys::bpy::types::Object>();
    let _ = std::any::type_name::<blr::pyo3::Python<'static>>();
    let _ = raw_bpy_path;
}
