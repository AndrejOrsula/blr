//! Live round-trip for pose bones — run one-test-per-process in the bpy container
//! (`bpy` is thread-bound). Compile-verified locally with `--no-run`.

#[cfg(test)]
mod tests {
    use blr::prelude::*;
    use blr::{Object, nalgebra::UnitQuaternion};
    use pyo3::prelude::*;

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn pose_bones_round_trip() {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let armature = Object::new_armature(access, [0.0; 3], [0.0; 3]).expect("armature");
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
            assert_eq!(armature.pose_bones(access).expect("pose bones").len(), 1);
            assert!(
                armature
                    .pose_bone(access, "Nope")
                    .expect("missing")
                    .is_none()
            );
            let root = armature
                .pose_bone(access, "root")
                .expect("root lookup")
                .expect("root exists");

            // Location round-trips (generated PoseBoneMethods).
            root.set_location(py, &[1.0, 0.0, 0.0])
                .expect("set location");
            let loc = root.location(py).expect("location");
            for (got, want) in loc.iter().zip([1.0, 0.0, 0.0].iter()) {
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
        });
    }
}
