//! Armature / bone ergonomics — the `BoneSpec` skeleton descriptor and the generated
//! armature type surface. The armature *methods* live on [`crate::ObjectExt`]
//! (`new_armature` / `add_bones` / `bones` / `bone`) because bones are created in the
//! object's EDIT mode.
//!
//! # Example
//!
//! ```no_run
//! use blr::prelude::*;
//! use blr::Object;
//!
//! pyo3::Python::initialize();
//! pyo3::Python::attach(|py| -> BlResult<()> {
//!     let _blend = BlendProject::empty(py)?;
//!     let armature = Object::new_armature(py, [0.0; 3], [0.0; 3])?;
//!     armature.add_bones(
//!         py,
//!         &[
//!             BoneSpec {
//!                 name: "root".into(),
//!                 head: [0.0, 0.0, 0.0],
//!                 tail: [0.0, 1.0, 0.0],
//!                 ..Default::default()
//!             },
//!             BoneSpec {
//!                 name: "child".into(),
//!                 head: [0.0, 1.0, 0.0],
//!                 tail: [0.0, 2.0, 0.0],
//!                 parent: Some("root".into()),
//!                 ..Default::default()
//!             },
//!         ],
//!     )?;
//!     let _root = armature.bone(py, "root")?;
//!     Ok(())
//! })
//! .unwrap();
//! ```

// Re-exported (publicly) so callers can name the generated armature types and read bone data;
// the armature methods themselves are on `ObjectExt`.
pub use blr_sys::bpy::types::{Armature, Bone, BoneMethods, EditBone};

/// A rest-pose bone to create via [`crate::ObjectExt::add_bones`]. `head`/`tail` are in
/// armature-local space; `parent` is another bone's name, resolved within the armature.
///
/// # Default
///
/// `BoneSpec::default()` produces a unit-length bone along +Y (Blender's conventional bone
/// direction): `head = [0, 0, 0]`, `tail = [0, 1, 0]`. A zero-length bone (`head == tail`)
/// is rejected by [`crate::ObjectExt::add_bones`] because Blender silently discards it.
#[derive(Clone, Debug)]
pub struct BoneSpec {
    /// The bone's name (unique within the armature).
    pub name: String,
    /// The bone's head (root end) in armature-local space.
    pub head: [f64; 3],
    /// The bone's tail (tip end) in armature-local space. Must differ from `head`.
    pub tail: [f64; 3],
    /// The name of this bone's parent, if any.
    pub parent: Option<String>,
    /// The bone's roll (rotation about its own axis), in radians.
    pub roll: f64,
}

impl Default for BoneSpec {
    /// Returns a unit-length bone along +Y: `head = [0, 0, 0]`, `tail = [0, 1, 0]`.
    /// Blender silently deletes zero-length bones, so the default is intentionally non-degenerate.
    fn default() -> Self {
        Self {
            name: String::new(),
            head: [0.0, 0.0, 0.0],
            tail: [0.0, 1.0, 0.0],
            parent: None,
            roll: 0.0,
        }
    }
}

/// Returns `true` if `spec` would produce a zero-length bone that Blender would silently delete.
pub(crate) fn is_zero_length(spec: &BoneSpec) -> bool {
    const EPSILON: f64 = 1e-7;
    let [hx, hy, hz] = spec.head;
    let [tx, ty, tz] = spec.tail;
    let dx = tx - hx;
    let dy = ty - hy;
    let dz = tz - hz;
    dx * dx + dy * dy + dz * dz < EPSILON * EPSILON
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_bone_spec_is_not_zero_length() {
        let spec = BoneSpec::default();
        assert_ne!(
            spec.head, spec.tail,
            "BoneSpec::default() must have head != tail to avoid silent Blender deletion"
        );
        assert!(
            !is_zero_length(&spec),
            "BoneSpec::default() must not be zero-length"
        );
    }
}
