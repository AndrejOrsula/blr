//! Pose-bone ergonomics for the generated [`PoseBone`] newtype.
//!
//! Pose bones (`object.pose.bones`) carry the per-bone pose transform layered on the rest pose
//! (`object.data.bones`, the [`crate::ObjectExt::bones`] side). Fetch one with
//! [`crate::ObjectExt::pose_bone`], then transform it: [`PoseBoneExt`] offers a `nalgebra`-quaternion
//! rotation (matching [`crate::ObjectExt::rotate_quaternion`]), while location/scale use the
//! already-`f64` generated [`PoseBoneMethods`]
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

use crate::{error::BlError, math, result::Result};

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

    /// This pose bone's current rotation as a quaternion, read from whichever representation is live
    /// for its `rotation_mode`: `rotation_quaternion` (QUATERNION), `rotation_axis_angle`
    /// (AXIS_ANGLE), or `rotation_euler` (XYZ Euler). A bone in one of the five non-XYZ Euler orders
    /// yields [`BlError::ValueError`] (read `rotation_euler` directly for that order).
    fn rotation(&self, py: Python) -> Result<UnitQuaternion<f64>>;
}

impl PoseBoneExt for PoseBone {
    fn set_rotation(&self, py: Python, rotation: UnitQuaternion<f64>) -> Result<()> {
        self.set_rotation_mode(py, &PoseBone_rotation_mode::Quaternion)?;
        self.set_rotation_quaternion(py, &math::quat_to_wxyz(&rotation))?;
        Ok(())
    }

    fn rotation(&self, py: Python) -> Result<UnitQuaternion<f64>> {
        // Read the representation that is actually live for the bone's mode. Reading
        // `rotation_quaternion` unconditionally returns a stale/identity value for a bone in an
        // Euler or axis-angle mode — Blender only keeps `rotation_quaternion` current in QUATERNION
        // mode.
        match self.rotation_mode(py)? {
            PoseBone_rotation_mode::Quaternion => {
                Ok(math::quat_from_wxyz(self.rotation_quaternion(py)?))
            }
            PoseBone_rotation_mode::AxisAngle => {
                let (angle, axis) = math::axis_angle_from(self.rotation_axis_angle(py)?);
                Ok(UnitQuaternion::from_axis_angle(&axis, angle))
            }
            PoseBone_rotation_mode::Xyz => Ok(UnitQuaternion::from_rotation_matrix(
                &math::euler_xyz_from(self.rotation_euler(py)?),
            )),
            other => Err(BlError::ValueError(format!(
                "rotation() reads QUATERNION, AXIS_ANGLE, or XYZ-Euler pose bones; this bone is in \
                 {other:?} mode — read `rotation_euler` directly for that Euler order"
            ))),
        }
    }
}
