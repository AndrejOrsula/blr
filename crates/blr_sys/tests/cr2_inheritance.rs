//! Inheritance compile-only checks: a descendant newtype inherits its ancestors'
//! methods/properties through the emitted supertrait hierarchy.
//!
//! These functions are never executed; they exist purely to prove at compile time
//! that ancestor-declared API is callable on a descendant via the supertrait chain
//! (and the synthetic `PyObjectBase` root). The members called below are declared on
//! the *ancestor* types only (verified against the schema), not on the descendants.
//!
//! The Cargo test selector `cr2_inheritance` is a historical name retained for command-line
//! compatibility; it selects these inheritance compile checks.
#![cfg(feature = "python")]
#![expect(unused, reason = "compile-only schema checks are never called")]

// Bringing the ancestor traits into scope makes their (default-bodied) methods
// callable on a descendant, because `ObjectMethods: IDMethods` and the depth-3
// chain `CompositorNodeZcombineMethods: CompositorNodeMethods: NodeInternalMethods:
// NodeMethods` are emitted as supertrait bounds, with empty per-ancestor impls.
use blr_sys::bpy::types::{CompositorNodeZcombine, Object};
use pyo3::PyResult;
use pyo3::marker::Python;

/// `name` / `name_full` / `users` are declared on the `ID` ancestor (NOT on `Object`);
/// callable here only because `Object: ObjectMethods: IDMethods` and `Object` carries
/// an empty `impl IDMethods for Object {}`.
fn object_inherits_id_compile_check(py: Python<'_>, obj: &Object) -> PyResult<()> {
    use blr_sys::bpy::types::IDMethods;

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
fn depth_three_inherits_node_methods_compile_check(
    py: Python<'_>,
    node: &CompositorNodeZcombine,
) -> PyResult<()> {
    use blr_sys::bpy::types::NodeMethods;

    let _label: String = node.label(py)?; // Node getter, 3 levels up
    let _width: f64 = node.width(py)?; // Node getter, 3 levels up
    Ok(())
}
