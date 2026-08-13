//! Live regression test for `ObjectExt::rotate_quaternion` — run one-test-per-process in the bpy
//! container (`bpy` is thread-bound). Compile-verified locally with `--no-run`.
//!
//! Regression for A2: before the fix, `rotate_quaternion` omitted the `set_rotation_mode` call,
//! so Blender silently discarded the write (the object's mode remained XYZ Euler and the stored
//! `rotation_quaternion` value was unchanged).

#[cfg(test)]
mod tests {
    use blr::nalgebra::{Quaternion, UnitQuaternion};
    use blr::prelude::*;
    use blr::Object;
    use pyo3::{intern, prelude::*};

    fn world_matrix(py: Python<'_>, object: &Object) -> BlResult<Vec<f64>> {
        let mut values = Vec::with_capacity(16);
        for row in object
            .bind(py)
            .getattr(intern!(py, "matrix_world"))?
            .try_iter()?
        {
            for value in row?.try_iter()? {
                values.push(value?.extract::<f64>()?);
            }
        }
        Ok(values)
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn rotate_quaternion_sets_rotation_mode_and_rotation() {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let obj = Object::new_mesh(access, [0.0; 3], [0.0; 3]).expect("new mesh object");

            // New objects use XYZ Euler rotation by default — not QUATERNION.
            let initial_mode: String = obj
                .bind(py)
                .getattr(intern!(py, "rotation_mode"))
                .expect("rotation_mode attr")
                .extract()
                .expect("rotation_mode string");
            assert_ne!(
                initial_mode, "QUATERNION",
                "default rotation mode must not start as QUATERNION"
            );

            // Apply a 90-degree rotation about +Z.
            let q = UnitQuaternion::from_euler_angles(0.0, 0.0, std::f64::consts::FRAC_PI_2);
            obj.rotate_quaternion(access, q).expect("rotate_quaternion");

            // rotate_quaternion must switch the mode to QUATERNION so Blender honours the write.
            // Before the fix, the mode remained "XYZ" and the quaternion write was a silent no-op.
            let mode: String = obj
                .bind(py)
                .getattr(intern!(py, "rotation_mode"))
                .expect("rotation_mode after")
                .extract()
                .expect("mode string after");
            assert_eq!(
                mode, "QUATERNION",
                "rotate_quaternion must switch rotation_mode to QUATERNION"
            );

            // The stored quaternion must match the applied rotation within floating-point epsilon.
            // A fresh object starts at identity [1,0,0,0], so the result is identity * q = q.
            let stored = obj.rotation_quaternion(py).expect("rotation_quaternion");
            // Blender WXYZ layout: stored[0]=w, stored[1]=x, stored[2]=y, stored[3]=z.
            let stored_q = UnitQuaternion::from_quaternion(Quaternion::new(
                stored[0], stored[1], stored[2], stored[3],
            ));
            let angle_diff = stored_q.angle_to(&q);
            assert!(
                angle_diff < 1e-5,
                "stored quaternion must match the applied rotation (angle diff {angle_diff:.2e})"
            );
        });
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn keep_transform_reparent_restores_exact_world_matrix() -> BlResult<()> {
        Python::initialize();
        Python::try_attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let first_parent = Object::new_empty(access, [5.0, -2.0, 1.0], [0.2, 0.1, -0.3])?;
            let second_parent = Object::new_empty(access, [-4.0, 3.0, 2.0], [-0.4, 0.3, 0.2])?;
            let child = Object::new_empty(access, [1.0, 2.0, 3.0], [0.3, -0.2, 0.5])?;
            child.set_scale(py, &[1.5, 0.75, 2.0])?;

            child.parent_to(access, &first_parent, true)?;
            let before = world_matrix(py, &child)?;
            child.parent_to(access, &second_parent, true)?;
            let after = world_matrix(py, &child)?;

            assert_eq!(before.len(), 16);
            assert_eq!(after.len(), 16);
            for (index, (before, after)) in before.iter().zip(&after).enumerate() {
                assert!(
                    (before - after).abs() < 1.0e-9,
                    "world matrix element {index} changed: {before} -> {after}"
                );
            }
            let actual_parent = child.parent(py)?.expect("child parent");
            assert!(actual_parent.bind(py).is(second_parent.bind(py).as_any()));
            Ok(())
        })
        .expect("initialized test interpreter should be attachable")
    }
}
