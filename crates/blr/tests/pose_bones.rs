//! Live round-trip for pose bones — run one-test-per-process in the bpy container
//! (`bpy` is thread-bound). Compile-verified locally with `--no-run`.

#[cfg(test)]
mod tests {
    use blr::nalgebra::{Quaternion, UnitQuaternion};
    use blr::prelude::{BlError, BlendProject, BlenderSession, BoneSpec, Object};
    use pyo3::prelude::Python;
    use pyo3::types::PyAnyMethods;

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    #[expect(
        clippy::too_many_lines,
        reason = "linear live-Blender scenario reads clearest as one sequence"
    )]
    #[allow(
        clippy::float_cmp,
        reason = "a rejected rotation write must leave the stored values bit-identical"
    )]
    fn pose_bones_round_trip() {
        use blr::prelude::{ObjectExt, PoseBoneExt, PoseBoneMethods, PyObjectBase};

        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let armature = Object::try_new_armature(access, [0.0; 3], [0.0; 3]).expect("armature");
            armature
                .add_bones(
                    access,
                    &[BoneSpec {
                        name: "root".into(),
                        head: [0.0, 0.0, 0.0],
                        tail: [0.0, 1.0, 0.0],
                        ..Default::default()
                    }],
                )
                .expect("add bones");

            // Lookup + list.
            assert_eq!(
                armature.pose_bones(access).expect("pose bones").len(),
                1,
                "pose bone count"
            );
            assert!(
                armature
                    .pose_bone(access, "Nope")
                    .expect("missing")
                    .is_none(),
                "missing pose bone lookup should return none"
            );
            let root = armature
                .pose_bone(access, "root")
                .expect("root lookup")
                .expect("root exists");

            // Location round-trips (generated PoseBoneMethods).
            root.set_location(py, &[1.0, 0.0, 0.0])
                .expect("set location");
            let location = root.location(py).expect("location");
            for (got, want) in location.iter().zip([1.0, 0.0, 0.0].iter()) {
                assert!((got - want).abs() < 1e-6, "location: got {got} want {want}");
            }

            // Rotation round-trips via the nalgebra convenience (double-cover safe).
            let q = UnitQuaternion::from_euler_angles(0.1, 0.2, 0.3);
            root.set_rotation(access, q).expect("set rotation");
            let read = root.rotation(access).expect("rotation");
            assert!(
                read.angle_to(&q) < 1e-5,
                "rotation angle diff {}",
                read.angle_to(&q)
            );

            // Mode-aware read: put the bone in XYZ-Euler mode with a rotation distinct from the
            // quaternion above; `rotation()` must read `rotation_euler`, not the now-stale
            // `rotation_quaternion` (the old code returned the latter regardless of mode).
            let bound = root.bind(py);
            bound.setattr("rotation_mode", "XYZ").expect("set XYZ mode");
            bound
                .setattr("rotation_euler", [0.5f64, -0.3, 0.2])
                .expect("set euler");
            let want = UnitQuaternion::from_euler_angles(0.5, -0.3, 0.2);
            let read = root.rotation(access).expect("euler rotation");
            assert!(
                read.angle_to(&want) < 1e-5,
                "euler-mode rotation angle diff {} (did rotation() read rotation_euler?)",
                read.angle_to(&want)
            );

            // A non-XYZ Euler order is rejected rather than silently mis-read.
            bound.setattr("rotation_mode", "XZY").expect("set XZY mode");
            assert!(
                matches!(root.rotation(access), Err(BlError::ValueError(_))),
                "a non-XYZ Euler pose bone must yield BlError::ValueError"
            );

            // Invalid UnitQuaternion values can be built through `new_unchecked`. Reject them
            // before switching modes or changing the stored Euler rotation.
            bound
                .setattr("rotation_euler", [0.17f64, -0.28, 0.39])
                .expect("set preflight rotation");
            let mode_before: String = bound
                .getattr("rotation_mode")
                .expect("mode before preflight")
                .extract()
                .expect("mode string before preflight");
            let euler_before: [f64; 3] = bound
                .getattr("rotation_euler")
                .expect("euler before preflight")
                .extract()
                .expect("euler before preflight values");
            for rotation in [
                UnitQuaternion::new_unchecked(Quaternion::new(f64::NAN, 0.0, 0.0, 0.0)),
                UnitQuaternion::new_unchecked(Quaternion::new(0.0, 0.0, 0.0, 0.0)),
            ] {
                assert!(
                    matches!(
                        root.set_rotation(access, rotation),
                        Err(BlError::ValueError(_))
                    ),
                    "invalid rotation {rotation:?} must be rejected"
                );
                let mode_after: String = bound
                    .getattr("rotation_mode")
                    .expect("mode after rejected set")
                    .extract()
                    .expect("mode string after rejected set");
                let euler_after: [f64; 3] = bound
                    .getattr("rotation_euler")
                    .expect("euler after rejected set")
                    .extract()
                    .expect("euler after rejected set values");
                assert_eq!(
                    mode_after, mode_before,
                    "invalid input changed rotation mode"
                );
                assert_eq!(euler_after, euler_before, "invalid input changed rotation");
            }

            // A zero-angle, zero-axis value is the valid identity representation.
            bound
                .setattr("rotation_mode", "AXIS_ANGLE")
                .expect("set axis-angle mode");
            bound
                .setattr("rotation_axis_angle", [0.0f64; 4])
                .expect("set axis-angle identity");
            assert_eq!(
                root.rotation(access).expect("axis-angle identity"),
                UnitQuaternion::identity()
            );

            // A nonzero angle requires an axis, and invalid quaternion data must not silently
            // become identity through the compatibility conversion helper.
            bound
                .setattr("rotation_axis_angle", [0.5f64, 0.0, 0.0, 0.0])
                .expect("set degenerate axis-angle");
            assert!(
                matches!(
                    root.rotation(access),
                    Err(BlError::ValueError(message)) if message.contains("nonzero")
                ),
                "degenerate axis-angle rotation must be rejected"
            );
            bound
                .setattr("rotation_mode", "QUATERNION")
                .expect("set quaternion mode");
            bound
                .setattr("rotation_quaternion", [0.0f64; 4])
                .expect("set degenerate quaternion");
            assert!(
                matches!(
                    root.rotation(access),
                    Err(BlError::ValueError(message)) if message.contains("all zero")
                ),
                "zero quaternion rotation must be rejected"
            );
        });
    }
}
