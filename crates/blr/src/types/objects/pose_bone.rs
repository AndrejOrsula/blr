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
//! fn main() -> BlResult<()> {
//!     let session = BlenderSession::initialize()?;
//!     let _blend = BlendProject::empty(&session)?;
//!     session
//!         .with_python(|access| {
//!             let armature = Object::try_new_armature(access, [0.0; 3], [0.0; 3])?;
//!             armature.add_bones(
//!                 access,
//!                 &[BoneSpec {
//!                     name: "root".into(),
//!                     head: [0.0; 3],
//!                     tail: [0.0, 1.0, 0.0],
//!                     ..Default::default()
//!                 }],
//!             )?;
//!             let root = armature
//!                 .pose_bone(access, "root")?
//!                 .expect("root pose bone");
//!             // `set_location` is an explicit generated-layer operation.
//!             let py = access.raw_python();
//!             root.set_location(py, &[1.0, 0.0, 0.0])?;
//!             root.set_rotation(access, UnitQuaternion::from_euler_angles(0.0, 0.0, 1.0))?;
//!             Ok(())
//!         })?;
//!     Ok(())
//! }
//! ```
use nalgebra::{Unit, UnitQuaternion, Vector3};

use crate::error::BlError;
use crate::math;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::utils::transaction;

// Re-exported (publicly) so callers can name the pose types and use the generated pose methods;
// the `pub use` also brings them into scope for use within this module.
use crate::types::objects::mesh_geometry;
use blr_sys::bpy::types::PoseBone_rotation_mode;
pub use blr_sys::bpy::types::{Pose, PoseBone, PoseBoneMethods, PoseMethods};

fn checked_axis_angle([angle, x, y, z]: [f64; 4]) -> Result<(f64, Unit<Vector3<f64>>)> {
    if ![angle, x, y, z].iter().all(|value| value.is_finite()) {
        return Err(BlError::ValueError(
            "pose-bone axis-angle values must be finite".to_owned(),
        ));
    }

    // Scale before normalizing so very large but finite axes cannot overflow while computing
    // their length. A zero axis is valid for the identity rotation only.
    let scale = x.abs().max(y.abs()).max(z.abs());
    if scale == 0.0 {
        if angle == 0.0 {
            return Ok((angle, Unit::new_normalize(Vector3::x())));
        }
        return Err(BlError::ValueError(
            "nonzero pose-bone axis-angle rotation requires a nonzero axis".to_owned(),
        ));
    }
    let scaled = Vector3::new(x / scale, y / scale, z / scale);
    Ok((angle, Unit::new_normalize(scaled)))
}

fn checked_quaternion(wxyz: [f64; 4]) -> Result<UnitQuaternion<f64>> {
    if wxyz.iter().any(|component| !component.is_finite()) {
        return Err(BlError::ValueError(
            "pose-bone rotation_quaternion components must all be finite".to_owned(),
        ));
    }
    if wxyz.iter().all(|component| *component == 0.0) {
        return Err(BlError::ValueError(
            "pose-bone rotation_quaternion must not be all zero".to_owned(),
        ));
    }
    Ok(math::quat_from_wxyz(wxyz))
}

fn checked_rotation_wxyz(rotation: &UnitQuaternion<f64>) -> Result<[f64; 4]> {
    let wxyz = math::quat_to_wxyz(rotation);
    if wxyz.iter().any(|component| !component.is_finite()) {
        return Err(BlError::ValueError(
            "pose-bone rotation quaternion components must all be finite".to_owned(),
        ));
    }

    // `UnitQuaternion::new_unchecked` can construct a zero quaternion, so validate its norm
    // without squaring unscaled components (which could overflow for malformed finite input).
    let scale = wxyz
        .iter()
        .map(|component| component.abs())
        .fold(0.0_f64, f64::max);
    if scale == 0.0 {
        return Err(BlError::ValueError(
            "pose-bone rotation quaternion must have a non-zero norm".to_owned(),
        ));
    }
    let scaled = wxyz.map(|component| component / scale);
    let norm = scale * scaled[0].hypot(scaled[1]).hypot(scaled[2]).hypot(scaled[3]);
    if !norm.is_finite() || norm == 0.0 {
        return Err(BlError::ValueError(
            "pose-bone rotation quaternion norm must be finite and non-zero".to_owned(),
        ));
    }
    Ok(wxyz)
}

/// Rotation ergonomics for the generated [`PoseBone`] newtype.
///
/// Rotation takes a `nalgebra` quaternion, matching [`crate::ObjectExt::rotate_quaternion`].
/// Location/scale are the generated
/// [`PoseBoneMethods::set_location`]/[`PoseBoneMethods::set_scale`].
pub trait PoseBoneExt: Sized {
    /// Sets this pose bone's rotation from `rotation` — switches `rotation_mode` to `QUATERNION`,
    /// then sets `rotation_quaternion`.
    ///
    /// Each dispatched assignment invalidates evaluated-mesh reservations.
    ///
    /// # Errors
    ///
    /// Non-finite components or a non-finite or zero quaternion norm return [`BlError::ValueError`]
    /// before either assignment is dispatched. A failed assignment is reported as
    /// [`BlError::PartialMutation`] with the count of preceding successful assignments; earlier
    /// values remain assigned and are not rolled back. A leading fence failure before the first
    /// assignment is returned as an ordinary error.
    fn set_rotation(
        &self,
        access: SessionAccess<'_, '_>,
        rotation: UnitQuaternion<f64>,
    ) -> Result<()>;

    /// This pose bone's current rotation as a quaternion, read from whichever representation is live
    /// for its `rotation_mode`: `rotation_quaternion` (QUATERNION), `rotation_axis_angle`
    /// (`AXIS_ANGLE`), or `rotation_euler` (XYZ Euler).
    ///
    /// # Errors
    ///
    /// A bone in one of the five non-XYZ Euler orders yields [`BlError::ValueError`] (read
    /// `rotation_euler` directly for that order). Invalid quaternion or axis-angle components also
    /// yield [`BlError::ValueError`]. Python exceptions from reading `rotation_mode` or the live
    /// rotation property are propagated.
    fn rotation(&self, access: SessionAccess<'_, '_>) -> Result<UnitQuaternion<f64>>;
}

impl PoseBoneExt for PoseBone {
    fn set_rotation(
        &self,
        access: SessionAccess<'_, '_>,
        rotation: UnitQuaternion<f64>,
    ) -> Result<()> {
        let rotation_wxyz = checked_rotation_wxyz(&rotation)?;
        let py = access.checked_python()?;
        transaction::run("PoseBone::set_rotation", |runner| {
            runner.irreversible_dispatch(|| {
                mesh_geometry::fenced_outcome(|| {
                    self.set_rotation_mode(py, &PoseBone_rotation_mode::Quaternion)
                })
            })?;
            runner.irreversible_dispatch(|| {
                mesh_geometry::fenced_outcome(|| self.set_rotation_quaternion(py, &rotation_wxyz))
            })?;
            Ok(())
        })
    }

    fn rotation(&self, access: SessionAccess<'_, '_>) -> Result<UnitQuaternion<f64>> {
        let py = access.checked_python()?;
        // Read the representation that is actually live for the bone's mode. Reading
        // `rotation_quaternion` unconditionally returns a stale/identity value for a bone in an
        // Euler or axis-angle mode — Blender only keeps `rotation_quaternion` current in QUATERNION
        // mode.
        match self.rotation_mode(py)? {
            PoseBone_rotation_mode::Quaternion => checked_quaternion(self.rotation_quaternion(py)?),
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
    fn axis_angle_validation_accepts_zero_angle_identity_and_rejects_degenerate_rotations() {
        let (angle, axis) = checked_axis_angle([0.0, 0.0, 0.0, 0.0]).expect("identity");
        assert_eq!(
            UnitQuaternion::from_axis_angle(&axis, angle),
            UnitQuaternion::identity(),
            "zero-angle zero-axis pose rotation must be identity"
        );
        assert!(
            matches!(
                checked_axis_angle([1.0, 0.0, 0.0, 0.0]),
                Err(BlError::ValueError(_))
            ),
            "nonzero pose rotation must reject a zero axis"
        );
        assert!(
            matches!(
                checked_axis_angle([f64::NAN, 1.0, 0.0, 0.0]),
                Err(BlError::ValueError(_))
            ),
            "pose axis-angle validation must reject non-finite values"
        );
        assert!(
            matches!(
                checked_axis_angle([1.0, f64::INFINITY, 0.0, 0.0]),
                Err(BlError::ValueError(_))
            ),
            "pose axis-angle validation must reject infinite axes"
        );
        let (_, axis) = checked_axis_angle([1.0, f64::MAX, 0.0, 0.0]).expect("finite axis");
        assert!(
            (axis.as_ref().x - 1.0).abs() < f64::EPSILON,
            "large finite pose axes must normalize without overflow"
        );
    }

    #[test]
    fn quaternion_validation_rejects_zero_and_non_finite_inputs() {
        assert!(
            checked_quaternion([2.0, 0.0, 0.0, 0.0]).is_ok(),
            "finite nonzero pose quaternions must pass validation"
        );
        assert!(
            matches!(
                checked_quaternion([0.0; 4]),
                Err(BlError::ValueError(message)) if message.contains("all zero")
            ),
            "zero pose quaternions must be rejected"
        );
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(
                matches!(
                    checked_quaternion([1.0, value, 0.0, 0.0]),
                    Err(BlError::ValueError(message)) if message.contains("finite")
                ),
                "non-finite pose quaternion components must be rejected"
            );
        }
    }

    #[test]
    fn setter_quaternion_preflight_rejects_nonfinite_and_zero_norm() {
        assert!(
            checked_rotation_wxyz(&UnitQuaternion::identity()).is_ok(),
            "identity pose rotations must pass setter preflight"
        );
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(
                matches!(
                    checked_rotation_wxyz(&UnitQuaternion::new_unchecked(
                        nalgebra::Quaternion::new(value, 0.0, 0.0, 0.0)
                    )),
                    Err(BlError::ValueError(message)) if message.contains("finite")
                ),
                "non-finite pose setter rotations must be rejected"
            );
        }
        assert!(
            matches!(
                checked_rotation_wxyz(&UnitQuaternion::new_unchecked(nalgebra::Quaternion::new(
                    0.0, 0.0, 0.0, 0.0,
                ))),
                Err(BlError::ValueError(message)) if message.contains("non-zero")
            ),
            "zero-norm pose setter rotations must be rejected"
        );
        assert!(
            matches!(
                checked_rotation_wxyz(&UnitQuaternion::new_unchecked(nalgebra::Quaternion::new(
                    f64::MAX,
                    f64::MAX,
                    f64::MAX,
                    f64::MAX,
                ))),
                Err(BlError::ValueError(message)) if message.contains("norm")
            ),
            "overflowing pose setter rotation norms must be rejected"
        );
    }
}
