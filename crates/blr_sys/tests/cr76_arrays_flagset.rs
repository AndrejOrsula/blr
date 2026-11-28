//! Fixed-shape numeric arrays and flag enums as sets.
//! compile-only checks.
//!
//! These functions are never executed; they exist purely to prove at compile time
//! that the new annotations lower to the intended Rust shapes. All three are real
//! cases from the pinned RNA schema:
//!   * `Object.location`   — a fixed 3-vector  -> `[f64; 3]`        (fixed 1-D array)
//!   * `Bone.matrix_local` — a fixed 4x4 matrix -> `[[f64; 4]; 4]`  (fixed 2-D, row-major array)
//!   * `AssetShelf.bl_options` — an RNA flag enum -> `HashSet<AssetShelf_bl_options>` (flag set)
#![cfg(feature = "python")]
#![expect(unused, reason = "compile-only schema checks are never called")]

use pyo3::PyResult;
use pyo3::marker::Python;
use std::collections::HashSet;

// Bringing the `*Methods` traits into scope makes the (default-bodied, external-IR
// path) getters/setters callable on each newtype.
use blr_sys::bpy::types::{AssetShelf, AssetShelf_bl_options, Bone, Object};

/// Fixed 1-D array: `Object.location` is a fixed 3-element float array, so the getter
/// returns `[f64; 3]` (NOT an untyped `Vec`) and the setter takes `&[f64; 3]`.
fn cr7_one_dimensional_array(py: Python<'_>, obj: &Object) -> PyResult<()> {
    use blr_sys::bpy::types::ObjectMethods;

    let location: [f64; 3] = obj.location(py)?;
    obj.set_location(py, &location)?; // proves `&[f64; 3]: IntoPyObject`
    Ok(())
}

/// Fixed 2-D array: `Bone.matrix_local` is a fixed 4x4 float matrix, so the getter returns
/// `[[f64; 4]; 4]` (row-major: the outer index is the first RNA dimension).
fn cr7_two_dimensional_array(py: Python<'_>, bone: &Bone) -> PyResult<[[f64; 4]; 4]> {
    use blr_sys::bpy::types::BoneMethods;

    bone.matrix_local(py) // read-only property -> getter only
}

/// Flag enums as sets: `AssetShelf.bl_options` is an RNA flag enum (a Python
/// `set` of members), so it binds to `HashSet<AssetShelf_bl_options>`; the enum
/// itself is still a normal generated enum with the str-id round-trip.
fn cr6_flag_enum_as_set(py: Python<'_>, shelf: &AssetShelf) -> PyResult<()> {
    use blr_sys::bpy::types::AssetShelfMethods;

    let options: HashSet<AssetShelf_bl_options> = shelf.bl_options(py)?;
    shelf.set_bl_options(py, &options)?; // proves `&HashSet<Enum>: IntoPyObject`

    // The flag enum is a fully-fledged generated enum: a real variant plus the
    // String-ID round-trip both resolve.
    let mut built: HashSet<AssetShelf_bl_options> = HashSet::new();
    built.insert(AssetShelf_bl_options::NoAssetDrag);
    let _round_trip: PyResult<AssetShelf_bl_options> =
        AssetShelf_bl_options::from_py_name("NO_ASSET_DRAG");
    Ok(())
}
