//! CR3 (transitive upcast) + CR4 (checked downcast) compile-only checks.
//!
//! These functions are never executed; they exist purely to prove at compile time
//! that the generic upcast/downcast surface emitted on the external-IR path is
//! shaped and typed correctly. `SpotLight` is a real multi-level case from the
//! pinned RNA schema: `base_classes = [Light, ID]` (its direct base is `Light`,
//! NOT `ID`), so it exercises the FULL transitive closure, not just the direct edge.
#![cfg(feature = "python")]
#![expect(unused, reason = "compile-only schema checks are never called")]

// `PyObjectBase` carries the checked-downcast default methods (CR4); bringing it
// into scope makes `try_downcast`/`downcast` callable on any newtype.
use blr_sys::PyObjectBase;
use blr_sys::bpy::types::{ID, Light, SpotLight};

/// CR3: `SpotLight` upcasts via `AsRef` to BOTH its direct base (`Light`) and its
/// grandbase (`ID`). `ID` is reachable only because the transitive closure is
/// emitted (per-direct-edge-only would miss `AsRef<ID>`, since `SpotLight`'s direct
/// base is `Light`, not `ID`).
fn cr3_asref_transitive(spot: &SpotLight) {
    let _direct: &Light = spot.as_ref(); // AsRef<Light> (direct base)
    let _grand: &ID = spot.as_ref(); // AsRef<ID>   (grandbase)
}

/// CR3: `From<SpotLight>` for the direct base (owned, infallible widening).
fn cr3_from_direct_base(spot: SpotLight) -> Light {
    Light::from(spot)
}

/// CR3: `From<SpotLight>` for the grandbase via `.into()`.
fn cr3_from_grand_base(spot: SpotLight) -> ID {
    spot.into()
}

/// CR3: a descendant reference coerces where an `AsRef<grandbase>` bound is
/// expected (the ergonomic "pass a concrete object where a base is wanted" case).
fn takes_as_ref_id(value: impl AsRef<ID>) {
    let _id: &ID = value.as_ref();
}
fn cr3_coerce_into_asref_bound(spot: &SpotLight) {
    takes_as_ref_id(spot); // `&SpotLight: AsRef<ID>` via the std blanket over `&T`
}

/// CR4: a base value (`ID`) downcasts to a concrete subtype (`SpotLight`); the call
/// typechecks and returns `PyResult<Option<SpotLight>>`.
fn cr4_try_downcast(
    py: ::pyo3::marker::Python<'_>,
    base: &ID,
) -> ::pyo3::PyResult<Option<SpotLight>> {
    base.try_downcast::<SpotLight>(py)
}

/// CR4: the erroring variant, called on a different base (`Light`), returns
/// `PyResult<SpotLight>`.
fn cr4_downcast(py: ::pyo3::marker::Python<'_>, base: &Light) -> ::pyo3::PyResult<SpotLight> {
    base.downcast::<SpotLight>(py)
}
