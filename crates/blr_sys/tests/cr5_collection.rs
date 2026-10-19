//! CR5 (collection-protocol ergonomics) compile-only check.
//!
//! These functions are never executed; they exist purely to prove at compile time
//! that a homogeneous RNA collection property binds to the generic, typed
//! `PyCollection<Element>` wrapper and exposes the ergonomic accessors
//! (`len`/`get`/`get_by_key`/`iter`), with the element statically typed as the
//! collection's element newtype. `BlendData.objects` (keyed collection of
//! `Object`) and `Object.modifiers` (polymorphic collection of `Modifier`, 83
//! subtypes) are real cases from the pinned RNA schema.
#![cfg(feature = "python")]
#![expect(unused, reason = "compile-only schema checks are never called")]

// The generic collection wrapper is re-exported at the crate root (next to the
// `PyObjectBase`/`PyTypeMarker` infrastructure).
use blr_sys::PyCollection;
// Bringing the `*Methods` traits into scope makes the collection getters callable
// (they are default-bodied trait methods on the external-IR path).
use blr_sys::bpy::types::{BlendData, BlendDataMethods, Modifier, Object, ObjectMethods};

/// `BlendData.objects` is a keyed collection of `Object`: exercise the full
/// ergonomic surface — length, integer indexing, string-keyed lookup, and
/// iteration — with the element typed as `Object` throughout.
fn cr5_keyed_collection(py: ::pyo3::marker::Python<'_>, data: &BlendData) -> ::pyo3::PyResult<()> {
    // The getter returns the typed wrapper, NOT a plain `Vec<Object>`.
    let objects: PyCollection<Object> = data.objects(py)?;

    let _len: usize = objects.len(py)?; // __len__
    let _empty: bool = objects.is_empty(py)?;
    let _first: ::std::option::Option<Object> = objects.get(py, 0)?; // int __getitem__
    let _cube: ::std::option::Option<Object> = objects.get_by_key(py, "Cube")?; // str __getitem__
    let _all: ::std::vec::Vec<Object> = objects.iter(py)?; // __iter__, element-typed

    Ok(())
}

/// `Object.modifiers` is a polymorphic collection of the base `Modifier` newtype;
/// iteration yields base newtypes (each CR4-downcastable to a concrete subtype).
fn cr5_polymorphic_collection(
    py: ::pyo3::marker::Python<'_>,
    obj: &Object,
) -> ::pyo3::PyResult<()> {
    let modifiers: PyCollection<Modifier> = obj.modifiers(py)?;

    let _len: usize = modifiers.len(py)?;
    let _by_index: ::std::option::Option<Modifier> = modifiers.get(py, 0)?;
    let _by_key: ::std::option::Option<Modifier> = modifiers.get_by_key(py, "Subdivision")?;
    let _all: ::std::vec::Vec<Modifier> = modifiers.iter(py)?;

    Ok(())
}
