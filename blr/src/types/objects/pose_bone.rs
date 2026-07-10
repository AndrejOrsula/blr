//! Pose-bone ergonomics for the generated [`PoseBone`] newtype.
//!
//! Pose bones (`object.pose.bones`) carry the per-bone pose transform layered on the rest pose
//! (`object.data.bones`, the [`crate::ObjectExt::bones`] side). Fetch one with
//! [`crate::ObjectExt::pose_bone`], then transform it: [`PoseBoneExt`] offers a `nalgebra`-quaternion
//! rotation (matching [`crate::ObjectExt::rotate_quaternion`]), while location/scale use the
//! already-`f64` generated [`PoseBoneMethods`](blr_sys::bpy::types::PoseBoneMethods)
//! (`set_location`/`set_scale`, both `&[f64; 3]`).
//!
//! # Example
//!
//! ```no_run
//! use blr::prelude::*;
//! use blr::{nalgebra::UnitQuaternion, Object};
//!
//! pyo3::Python::initialize();
//! pyo3::Python::attach(|py| -> BlResult<()> {
//!     let _blend = BlendProject::empty(py)?;
//!     let armature = Object::new_armature(py, [0.0; 3], [0.0; 3])?;
//!     armature.add_bones(
//!         py,
//!         &[BoneSpec { name: "root".into(), head: [0.0; 3], tail: [0.0, 1.0, 0.0], ..Default::default() }],
//!     )?;
//!     let root = armature.pose_bone(py, "root")?.expect("root pose bone");
//!     root.set_location(py, &[1.0, 0.0, 0.0])?; // generated PoseBoneMethods
//!     root.set_rotation(py, UnitQuaternion::from_euler_angles(0.0, 0.0, 1.0))?;
//!     Ok(())
//! })
//! .unwrap();
//! ```
use nalgebra::UnitQuaternion;
use pyo3::prelude::*;

use crate::{math, result::Result};

// Re-exported (publicly) so callers can name the pose types and use the generated pose methods;
// the `pub use` also brings them into scope for use within this module.
use blr_sys::bpy::types::PoseBone_rotation_mode;
pub use blr_sys::bpy::types::{Pose, PoseBone, PoseBoneMethods, PoseMethods};

/// Rotation ergonomics for the generated [`PoseBone`] newtype (a `nalgebra` quaternion, matching
/// [`crate::ObjectExt::rotate_quaternion`]). Location/scale are the generated
/// [`PoseBoneMethods::set_location`]/[`PoseBoneMethods::set_scale`].
pub trait PoseBoneExt: Sized {
    /// Sets this pose bone's rotation from `rotation` — switches `rotation_mode` to `QUATERNION`,
    /// then sets `rotation_quaternion`.
    fn set_rotation(&self, py: Python, rotation: UnitQuaternion<f64>) -> Result<()>;

    /// This pose bone's current rotation as a quaternion (reads `rotation_quaternion`).
    fn rotation(&self, py: Python) -> Result<UnitQuaternion<f64>>;
}

impl PoseBoneExt for PoseBone {
    fn set_rotation(&self, py: Python, rotation: UnitQuaternion<f64>) -> Result<()> {
        self.set_rotation_mode(py, &PoseBone_rotation_mode::Quaternion)?;
        self.set_rotation_quaternion(py, &math::quat_to_wxyz(&rotation))?;
        Ok(())
    }

    fn rotation(&self, py: Python) -> Result<UnitQuaternion<f64>> {
        Ok(math::quat_from_wxyz(self.rotation_quaternion(py)?))
    }
}
