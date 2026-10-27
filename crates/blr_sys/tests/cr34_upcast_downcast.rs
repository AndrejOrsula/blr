//! Compile-only checks for transitive upcasts and checked downcasts.
//!
//! These functions are never executed; they exist purely to prove at compile time
//! that the generic upcast/downcast surface emitted on the external-IR path is
//! shaped and typed correctly. `SpotLight` is a real multi-level case from the
//! pinned RNA schema: `base_classes = [Light, ID]` (its direct base is `Light`,
//! NOT `ID`), so it exercises the FULL transitive closure, not just the direct edge.
//!
//! The Cargo test selector `cr34_upcast_downcast` is a historical name retained for
//! command-line compatibility; it selects these transitive upcast and checked downcast
//! compile checks.
#![cfg(feature = "python")]
#![expect(unused, reason = "compile-only schema checks are never called")]

// `PyObjectBase` carries the checked-downcast default methods; the functions that
// exercise them import it locally.
use blr_sys::bpy::types::{ID, Light, SpotLight};
use pyo3::PyResult;
use pyo3::marker::Python;

/// `SpotLight` upcasts via `AsRef` to both its direct base (`Light`) and its
/// grandbase (`ID`). `ID` is reachable only because the transitive closure is
/// emitted (per-direct-edge-only would miss `AsRef<ID>`, since `SpotLight`'s direct
/// base is `Light`, not `ID`).
fn transitive_upcast_as_ref(spot: &SpotLight) {
    let _direct: &Light = spot.as_ref(); // AsRef<Light> (direct base)
    let _grand: &ID = spot.as_ref(); // AsRef<ID>   (grandbase)
}

/// `From<SpotLight>` for the direct base (owned, infallible widening).
fn transitive_upcast_from_direct_base(spot: SpotLight) -> Light {
    Light::from(spot)
}

/// `From<SpotLight>` for the grandbase via `.into()`.
fn transitive_upcast_from_grandbase(spot: SpotLight) -> ID {
    spot.into()
}

/// A descendant reference coerces where an `AsRef` bound for its grandbase is
/// expected (the ergonomic "pass a concrete object where a base is wanted" case).
fn takes_as_ref_grandbase(value: impl AsRef<ID>) {
    let _id: &ID = value.as_ref();
}
fn transitive_upcast_coerces_to_as_ref_bound(spot: &SpotLight) {
    takes_as_ref_grandbase(spot); // `&SpotLight: AsRef<ID>` via the std blanket over `&T`
}

/// A base value (`ID`) downcasts to a concrete subtype (`SpotLight`); the call
/// typechecks and returns `PyResult<Option<SpotLight>>`.
fn checked_downcast_optional(py: Python<'_>, base: &ID) -> PyResult<Option<SpotLight>> {
    use blr_sys::PyObjectBase;

    base.try_downcast::<SpotLight>(py)
}

/// The erroring variant, called on a different base (`Light`), returns
/// `PyResult<SpotLight>`.
fn checked_downcast_required(py: Python<'_>, base: &Light) -> PyResult<SpotLight> {
    use blr_sys::PyObjectBase;

    base.downcast::<SpotLight>(py)
}
