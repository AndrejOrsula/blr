//! Object keyframe operations and channel-qualified outcomes.
//!
//! [`keyframe_transform`] is intentionally Euler-only: it inserts `location`, `rotation_euler`,
//! and `scale` in that order without inspecting `rotation_mode`. Objects using `QUATERNION` or
//! `AXIS_ANGLE` rotation must use the public
//! [`crate::types::objects::ObjectExt::insert_keyframe`] method with `rotation_quaternion` or
//! `rotation_axis_angle` explicitly.

use blr_sys::PyObjectBase;
use blr_sys::bpy::types::{Object, Object_rotation_mode};
use pyo3::intern;
use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods};

use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;

use super::{KeyframeTransformOutcome, ModeAwareKeyframeTransformOutcome};
use crate::types::objects::mesh_geometry;
use crate::utils::transaction;

pub(super) fn insert_keyframe(
    object: &Object,
    access: SessionAccess<'_, '_>,
    data_path: &str,
    frame: Option<i32>,
) -> Result<bool> {
    let py = access.checked_python()?;
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "data_path"), data_path)?;
    if let Some(frame) = frame {
        kwargs.set_item(intern!(py, "frame"), frame)?;
    }
    let inserted = mesh_geometry::fenced(|| {
        object
            .bind(py)
            .call_method(intern!(py, "keyframe_insert"), (), Some(&kwargs))
    });
    let inserted = inserted?;
    access.ensure_live()?;
    Ok(inserted.extract()?)
}

pub(super) fn delete_keyframe(
    object: &Object,
    access: SessionAccess<'_, '_>,
    data_path: &str,
    frame: Option<i32>,
) -> Result<bool> {
    let py = access.checked_python()?;
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "data_path"), data_path)?;
    if let Some(frame) = frame {
        kwargs.set_item(intern!(py, "frame"), frame)?;
    }
    let deleted = mesh_geometry::fenced(|| {
        object
            .bind(py)
            .call_method(intern!(py, "keyframe_delete"), (), Some(&kwargs))
    });
    let deleted = deleted?;
    access.ensure_live()?;
    Ok(deleted.extract()?)
}

pub(super) fn keyframe_transform(
    object: &Object,
    access: SessionAccess<'_, '_>,
    frame: Option<i32>,
) -> Result<KeyframeTransformOutcome> {
    keyframe_transform_with(|data_path| insert_keyframe(object, access, data_path, frame))
}

fn keyframe_transform_with(
    mut insert: impl FnMut(&'static str) -> Result<bool>,
) -> Result<KeyframeTransformOutcome> {
    transaction::run("Object::keyframe_transform", |runner| {
        let location = runner.non_restorable_step(|| insert("location"))?;
        let rotation_euler = runner.non_restorable_step(|| insert("rotation_euler"))?;
        let scale = runner.non_restorable_step(|| insert("scale"))?;
        Ok(KeyframeTransformOutcome {
            location,
            rotation_euler,
            scale,
        })
    })
}

/// Inserts stored transform values on the rotation channel selected by the object's current mode.
/// All values are read and validated before the first keyframe dispatch; the values are not
/// evaluated at `frame` or normalized before insertion.
pub(super) fn keyframe_transform_for_rotation_mode(
    object: &Object,
    access: SessionAccess<'_, '_>,
    frame: Option<i32>,
) -> Result<ModeAwareKeyframeTransformOutcome> {
    let (rotation_mode, rotation_path) = preflight_transform(object, access)?;

    transaction::run("Object::keyframe_transform_for_rotation_mode", |runner| {
        let location =
            runner.non_restorable_step(|| insert_keyframe(object, access, "location", frame))?;
        let rotation =
            runner.non_restorable_step(|| insert_keyframe(object, access, rotation_path, frame))?;
        let scale =
            runner.non_restorable_step(|| insert_keyframe(object, access, "scale", frame))?;
        Ok(ModeAwareKeyframeTransformOutcome {
            rotation_mode,
            location,
            rotation,
            scale,
        })
    })
}

fn preflight_transform(
    object: &Object,
    access: SessionAccess<'_, '_>,
) -> Result<(Object_rotation_mode, &'static str)> {
    let py = access.checked_python()?;
    let object = object.bind(py);
    let rotation_mode = object
        .getattr(intern!(py, "rotation_mode"))?
        .extract::<Object_rotation_mode>()?;
    let location = object
        .getattr(intern!(py, "location"))?
        .extract::<[f64; 3]>()?;
    let scale = object
        .getattr(intern!(py, "scale"))?
        .extract::<[f64; 3]>()?;
    validate_finite("location", &location)?;
    validate_finite("scale", &scale)?;

    let rotation_path = match rotation_mode {
        Object_rotation_mode::Quaternion => {
            let quaternion = object
                .getattr(intern!(py, "rotation_quaternion"))?
                .extract::<[f64; 4]>()?;
            validate_quaternion(&quaternion)?;
            "rotation_quaternion"
        }
        Object_rotation_mode::AxisAngle => {
            let axis_angle = object
                .getattr(intern!(py, "rotation_axis_angle"))?
                .extract::<[f64; 4]>()?;
            validate_axis_angle(&axis_angle)?;
            "rotation_axis_angle"
        }
        Object_rotation_mode::Xyz
        | Object_rotation_mode::Xzy
        | Object_rotation_mode::Yxz
        | Object_rotation_mode::Yzx
        | Object_rotation_mode::Zxy
        | Object_rotation_mode::Zyx => {
            let euler = object
                .getattr(intern!(py, "rotation_euler"))?
                .extract::<[f64; 3]>()?;
            validate_finite("rotation_euler", &euler)?;
            "rotation_euler"
        }
    };
    Ok((rotation_mode, rotation_path))
}

fn validate_finite<const N: usize>(name: &str, values: &[f64; N]) -> Result<()> {
    if values.iter().all(|value| value.is_finite()) {
        Ok(())
    } else {
        Err(BlError::ValueError(format!(
            "{name} components must all be finite"
        )))
    }
}

fn validate_quaternion(quaternion: &[f64; 4]) -> Result<()> {
    validate_finite("rotation_quaternion", quaternion)?;
    if quaternion.iter().all(|component| *component == 0.0) {
        return Err(BlError::ValueError(
            "rotation_quaternion must not be all zero".to_owned(),
        ));
    }
    Ok(())
}

fn validate_axis_angle(axis_angle: &[f64; 4]) -> Result<()> {
    validate_finite("rotation_axis_angle", axis_angle)?;
    let [angle, x, y, z] = *axis_angle;
    if angle != 0.0 && x == 0.0 && y == 0.0 && z == 0.0 {
        return Err(BlError::ValueError(
            "nonzero rotation_axis_angle requires a nonzero axis".to_owned(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        keyframe_transform_with, validate_axis_angle, validate_finite, validate_quaternion,
    };
    use crate::error::BlError;
    use crate::utils::transaction;

    #[test]
    fn transform_preflight_accepts_finite_nonunit_and_identity_values() {
        assert!(
            validate_finite("location", &[1.0, -2.0, 3.0]).is_ok(),
            "finite location values are accepted"
        );
        assert!(
            validate_quaternion(&[2.0, 0.0, 0.0, 0.0]).is_ok(),
            "nonunit quaternion values are accepted"
        );
        assert!(
            validate_axis_angle(&[0.0, 0.0, 0.0, 0.0]).is_ok(),
            "zero angle accepts a zero axis"
        );
        assert!(
            validate_axis_angle(&[1.0, 2.0, 0.0, 0.0]).is_ok(),
            "nonzero angle accepts a nonzero axis"
        );
    }

    #[test]
    fn transform_preflight_rejects_nonfinite_components() {
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(
                matches!(
                    validate_finite("scale", &[1.0, value, 1.0]),
                    Err(BlError::ValueError(message)) if message.contains("scale")
                ),
                "nonfinite scale components are rejected"
            );
        }
        assert!(
            matches!(
                validate_quaternion(&[1.0, f64::NAN, 0.0, 0.0]),
                Err(BlError::ValueError(message)) if message.contains("rotation_quaternion")
            ),
            "nonfinite quaternion components are rejected"
        );
        assert!(
            matches!(
                validate_axis_angle(&[0.0, 0.0, 0.0, f64::INFINITY]),
                Err(BlError::ValueError(message)) if message.contains("rotation_axis_angle")
            ),
            "nonfinite axis angle components are rejected"
        );
    }

    #[test]
    fn transform_preflight_rejects_degenerate_rotation_values() {
        assert!(
            matches!(
                validate_quaternion(&[0.0; 4]),
                Err(BlError::ValueError(message)) if message.contains("all zero")
            ),
            "all zero quaternion values are rejected"
        );
        assert!(
            matches!(
                validate_axis_angle(&[0.5, 0.0, 0.0, 0.0]),
                Err(BlError::ValueError(message)) if message.contains("zero axis")
            ),
            "nonzero angle with zero axis is rejected"
        );
        assert!(
            validate_axis_angle(&[0.0, 0.0, 0.0, 0.0]).is_ok(),
            "zero angle accepts a zero axis"
        );
    }

    #[test]
    fn false_insertion_result_counts_as_a_completed_call() {
        let error = transaction::run("Object::keyframe_transform_for_rotation_mode", |runner| {
            let inserted = runner.non_restorable_step(|| Ok(false))?;
            assert!(
                !inserted,
                "false insertion result still counts as a completed call"
            );
            runner.non_restorable_step(|| {
                Err::<(), _>(BlError::ValueError("injected dispatch failure".to_owned()))
            })
        })
        .expect_err("second failed dispatch must be partial");
        assert!(
            matches!(
                error,
                BlError::PartialMutation {
                    completed_steps: 1,
                    source,
                    ..
                } if matches!(&*source, BlError::ValueError(message) if message.contains("injected dispatch failure"))
            ),
            "partial mutation preserves the failed dispatch cause"
        );
    }

    #[test]
    fn legacy_keyframe_failure_reports_confirmed_calls_and_preserves_cause() {
        let mut attempted = Vec::new();
        let mut mutated = Vec::new();
        let error = keyframe_transform_with(|data_path| {
            attempted.push(data_path);
            mutated.push(data_path);
            if data_path == "rotation_euler" {
                Err(BlError::ValueError(
                    "injected failure after uncertain rotation insertion".to_owned(),
                ))
            } else {
                Ok(true)
            }
        })
        .expect_err("the injected rotation failure must be returned");

        assert_eq!(attempted, ["location", "rotation_euler"]);
        assert_eq!(mutated, ["location", "rotation_euler"]);
        assert!(
            matches!(
                error,
                BlError::PartialMutation {
                    operation: "Object::keyframe_transform",
                    completed_steps: 1,
                    source,
                } if matches!(&*source, BlError::ValueError(message)
                    if message.contains("uncertain rotation insertion"))
            ),
            "partial mutation preserves the uncertain rotation failure"
        );
    }
}
