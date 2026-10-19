//! CR2 compile-only check: a descendant newtype inherits its ancestors'
//! methods/properties through the emitted supertrait hierarchy.
//!
//! These functions are never executed; they exist purely to prove at compile time
//! that ancestor-declared API is callable on a descendant via the supertrait chain
//! (and the synthetic `PyObjectBase` root). The members called below are declared on
//! the *ancestor* types only (verified against the schema), not on the descendants.
#![cfg(feature = "python")]
#![expect(unused, reason = "compile-only schema checks are never called")]

// Bringing the ancestor traits into scope makes their (default-bodied) methods
// callable on a descendant, because `ObjectMethods: IDMethods` and the depth-3
// chain `CompositorNodeZcombineMethods: CompositorNodeMethods: NodeInternalMethods:
// NodeMethods` are emitted as supertrait bounds, with empty per-ancestor impls.
use blr_sys::bpy::types::{CompositorNodeZcombine, IDMethods, NodeMethods, Object};

/// `name` / `name_full` / `users` are declared on the `ID` ancestor (NOT on `Object`);
/// callable here only because `Object: ObjectMethods: IDMethods` and `Object` carries
/// an empty `impl IDMethods for Object {}`.
fn cr2_object_inherits_id(py: ::pyo3::marker::Python<'_>, obj: &Object) -> ::pyo3::PyResult<()> {
    let _name: String = obj.name(py)?; // ID getter
    let _name_full: String = obj.name_full(py)?; // ID getter (read-only)
    let _users: i64 = obj.users(py)?; // ID getter
    obj.set_name(py, "renamed")?; // ID setter (inherited mutator)
    Ok(())
}

/// Depth-3: `CompositorNodeZcombine -> CompositorNode -> NodeInternal -> Node`.
/// `CompositorNodeZcombine`/`CompositorNode`/`NodeInternal` declare no own members,
/// so calling a `Node`-declared getter on the leaf proves the full transitive chain
/// (plus the `PyObjectBase` root) is wired correctly.
fn cr2_depth3_inherits_root(
    py: ::pyo3::marker::Python<'_>,
    node: &CompositorNodeZcombine,
) -> ::pyo3::PyResult<()> {
    let _label: String = node.label(py)?; // Node getter, 3 levels up
    let _width: f64 = node.width(py)?; // Node getter, 3 levels up
    Ok(())
}
