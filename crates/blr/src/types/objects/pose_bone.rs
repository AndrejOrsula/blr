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
//! let session = BlenderSession::initialize().unwrap();
//! let _blend = BlendProject::empty(&session).unwrap();
//! session
//!     .with_python(|access| {
//!         let armature = Object::new_armature(access, [0.0; 3], [0.0; 3])?;
//!         armature.add_bones(
//!             access,
//!             &[BoneSpec {
//!                 name: "root".into(),
//!                 head: [0.0; 3],
//!                 tail: [0.0, 1.0, 0.0],
//!                 ..Default::default()
//!             }],
//!         )?;
//!         let root = armature
//!             .pose_bone(access, "root")?
//!             .expect("root pose bone");
//!         // `set_location` is an explicit generated-layer operation.
//!         let py = access.raw_python();
//!         root.set_location(py, &[1.0, 0.0, 0.0])?;
//!         root.set_rotation(access, UnitQuaternion::from_euler_angles(0.0, 0.0, 1.0))?;
//!         Ok(())
//!     })
//!     .unwrap();
//! ```
use nalgebra::{Unit, UnitQuaternion, Vector3};

use crate::runtime::SessionAccess;
use crate::{error::BlError, math, result::Result};

// Re-exported (publicly) so callers can name the pose types and use the generated pose methods;
// the `pub use` also brings them into scope for use within this module.
use blr_sys::bpy::types::PoseBone_rotation_mode;
pub use blr_sys::bpy::types::{Pose, PoseBone, PoseBoneMethods, PoseMethods};

fn checked_axis_angle([angle, x, y, z]: [f64; 4]) -> Result<(f64, Unit<Vector3<f64>>)> {
    if ![angle, x, y, z].iter().all(|value| value.is_finite()) {
        return Err(BlError::ValueError(
            "pose-bone axis-angle values must be finite".to_owned(),
        ));
    }

    // Scale before normalizing so very large but finite axes cannot overflow while computing
    // their length. A zero scale is the only zero-axis case.
    let scale = x.abs().max(y.abs()).max(z.abs());
    if scale == 0.0 {
        return Err(BlError::ValueError(
            "pose-bone axis-angle axis must be non-zero".to_owned(),
        ));
    }
    let scaled = Vector3::new(x / scale, y / scale, z / scale);
    Ok((angle, Unit::new_normalize(scaled)))
}

/// Rotation ergonomics for the generated [`PoseBone`] newtype (a `nalgebra` quaternion, matching
/// [`crate::ObjectExt::rotate_quaternion`]). Location/scale are the generated
/// [`PoseBoneMethods::set_location`]/[`PoseBoneMethods::set_scale`].
pub trait PoseBoneExt: Sized {
    /// Sets this pose bone's rotation from `rotation` — switches `rotation_mode` to `QUATERNION`,
    /// then sets `rotation_quaternion`.
    fn set_rotation(
        &self,
        access: SessionAccess<'_, '_>,
        rotation: UnitQuaternion<f64>,
    ) -> Result<()>;

    /// This pose bone's current rotation as a quaternion, read from whichever representation is live
    /// for its `rotation_mode`: `rotation_quaternion` (QUATERNION), `rotation_axis_angle`
    /// (AXIS_ANGLE), or `rotation_euler` (XYZ Euler). A bone in one of the five non-XYZ Euler orders
    /// yields [`BlError::ValueError`] (read `rotation_euler` directly for that order).
    fn rotation(&self, access: SessionAccess<'_, '_>) -> Result<UnitQuaternion<f64>>;
}

impl PoseBoneExt for PoseBone {
    fn set_rotation(
        &self,
        access: SessionAccess<'_, '_>,
        rotation: UnitQuaternion<f64>,
    ) -> Result<()> {
        let py = access.raw_python();
        let result = self.set_rotation_mode(py, &PoseBone_rotation_mode::Quaternion);
        crate::types::objects::mesh_geometry::invalidate_after_dispatch(result)?;
        let result = self.set_rotation_quaternion(py, &math::quat_to_wxyz(&rotation));
        crate::types::objects::mesh_geometry::invalidate_after_dispatch(result)?;
        Ok(())
    }

    fn rotation(&self, access: SessionAccess<'_, '_>) -> Result<UnitQuaternion<f64>> {
        let py = access.raw_python();
        // Read the representation that is actually live for the bone's mode. Reading
        // `rotation_quaternion` unconditionally returns a stale/identity value for a bone in an
        // Euler or axis-angle mode — Blender only keeps `rotation_quaternion` current in QUATERNION
        // mode.
        match self.rotation_mode(py)? {
            PoseBone_rotation_mode::Quaternion => {
                Ok(math::quat_from_wxyz(self.rotation_quaternion(py)?))
            }
            PoseBone_rotation_mode::AxisAngle => {
                let (angle, axis) = checked_axis_angle(self.rotation_axis_angle(py)?)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_angle_validation_rejects_zero_and_non_finite_inputs() {
        assert!(matches!(
            checked_axis_angle([1.0, 0.0, 0.0, 0.0]),
            Err(BlError::ValueError(_))
        ));
        assert!(matches!(
            checked_axis_angle([f64::NAN, 1.0, 0.0, 0.0]),
            Err(BlError::ValueError(_))
        ));
        assert!(matches!(
            checked_axis_angle([1.0, f64::INFINITY, 0.0, 0.0]),
            Err(BlError::ValueError(_))
        ));
        let (_, axis) = checked_axis_angle([1.0, f64::MAX, 0.0, 0.0]).expect("finite axis");
        assert!((axis.as_ref().x - 1.0).abs() < f64::EPSILON);
    }
}
