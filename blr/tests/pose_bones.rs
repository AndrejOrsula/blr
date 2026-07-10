//! Live round-trip for pose bones — run one-test-per-process in the bpy container
//! (`bpy` is thread-bound). Compile-verified locally with `--no-run`.

#[cfg(test)]
mod tests {
    use blr::prelude::*;
    use blr::{nalgebra::UnitQuaternion, Object};
    use pyo3::prelude::*;

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn pose_bones_round_trip() {
        Python::initialize();
        Python::attach(|py| {
            let _blend = BlendProject::empty(py).expect("factory reset");
            let armature = Object::new_armature(py, [0.0; 3], [0.0; 3]).expect("armature");
            armature
                .add_bones(
                    py,
                    &[BoneSpec {
                        name: "root".into(),
                        head: [0.0, 0.0, 0.0],
                        tail: [0.0, 1.0, 0.0],
                        ..Default::default()
                    }],
                )
                .expect("add bones");

            // Lookup + list.
            assert_eq!(armature.pose_bones(py).expect("pose bones").len(), 1);
            assert!(armature.pose_bone(py, "Nope").expect("missing").is_none());
            let root = armature
                .pose_bone(py, "root")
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
            root.set_rotation(py, q).expect("set rotation");
            let read = root.rotation(py).expect("rotation");
            assert!(
                read.angle_to(&q) < 1e-5,
                "rotation angle diff {}",
                read.angle_to(&q)
            );
        });
    }
}
