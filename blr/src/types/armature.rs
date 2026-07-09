//! Armature / bone ergonomics — the `BoneSpec` skeleton descriptor and the generated
//! armature type surface. The armature *methods* live on [`crate::ObjectExt`]
//! (`new_armature` / `create_bones` / `bones` / `bone`) because bones are created in the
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
//!     armature.create_bones(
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

/// A rest-pose bone to create via [`crate::ObjectExt::create_bones`]. `head`/`tail` are in
/// armature-local space; `parent` is another bone's name, resolved within the armature.
#[derive(Clone, Debug, Default)]
pub struct BoneSpec {
    /// The bone's name (unique within the armature).
    pub name: String,
    /// The bone's head (root end) in armature-local space.
    pub head: [f64; 3],
    /// The bone's tail (tip end) in armature-local space.
    pub tail: [f64; 3],
    /// The name of this bone's parent, if any.
    pub parent: Option<String>,
    /// The bone's roll (rotation about its own axis), in radians.
    pub roll: f64,
}
