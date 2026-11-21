//! Live regression test for `ObjectExt::rotate_quaternion` — run one-test-per-process in the bpy
//! container (`bpy` is thread-bound). Compile-verified locally with `--no-run`.
//!
//! Regression for A2: before the fix, `rotate_quaternion` omitted the `set_rotation_mode` call,
//! so Blender silently discarded the write (the object's mode remained XYZ Euler and the stored
//! `rotation_quaternion` value was unchanged).

#[cfg(test)]
mod tests {
    use blr::nalgebra::{Quaternion, UnitQuaternion};
    use blr::prelude::{
        BlendProject, BlenderSession, Light_type, Object, Object_mode, ObjectExt, ParentTransform,
        PyObjectBase, bpy,
    };
    use blr::raw::blr_sys::bpy::types::ObjectMethods;
    use blr::{BlError, BlResult};
    use pyo3::types::PyAnyMethods;
    use pyo3::{Python, intern};
    use std::collections::BTreeSet;
    use std::f64::consts::FRAC_PI_2;

    #[derive(Debug, Eq, PartialEq)]
    struct ContextOracle {
        selected: BTreeSet<i64>,
        active: Option<i64>,
    }

    fn object_session_uid(py: Python<'_>, object: &Object) -> BlResult<i64> {
        Ok(object
            .bind(py)
            .getattr(intern!(py, "session_uid"))?
            .extract()?)
    }

    fn context_oracle(py: Python<'_>) -> BlResult<ContextOracle> {
        let selected = bpy::context_manifest::selected_objects(py)?
            .iter()
            .map(|object| object_session_uid(py, object))
            .collect::<BlResult<BTreeSet<_>>>()?;
        let active = bpy::context_manifest::active_object(py)?
            .as_ref()
            .map(|object| object_session_uid(py, object))
            .transpose()?;
        Ok(ContextOracle { selected, active })
    }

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
            let obj = Object::try_new_mesh(access, [0.0; 3], [0.0; 3]).expect("new mesh object");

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
            let q = UnitQuaternion::from_euler_angles(0.0, 0.0, FRAC_PI_2);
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
    #[allow(
        clippy::float_cmp,
        reason = "a rejected preflight must leave Blender's stored transform floats bit-identical"
    )]
    fn transform_preflight_rejects_non_finite_and_overflow_without_mutation() -> BlResult<()> {
        Python::initialize();
        Python::try_attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let object = Object::try_new_empty(access, [1.0, 2.0, 3.0], [0.2, -0.3, 0.4])?;
            object.set_scale(py, &[2.0, 1.5, 0.75])?;

            let initial_location = object.location(py)?;
            let initial_euler = object.rotation_euler(py)?;
            let initial_scale = object.scale(py)?;
            let initial_mode = object.rotation_mode(py)?;

            assert!(
                matches!(
                    object.translate(access, [f64::NAN, 0.0, 0.0]),
                    Err(BlError::ValueError(_))
                ),
                "non-finite translation must be rejected"
            );
            assert!(
                matches!(
                    object.rotate_euler(access, [0.0, f64::INFINITY, 0.0]),
                    Err(BlError::ValueError(_))
                ),
                "non-finite Euler rotation must be rejected"
            );
            assert!(
                matches!(
                    object.resize(access, [1.0, f64::NAN, 1.0]),
                    Err(BlError::ValueError(_))
                ),
                "non-finite resize must be rejected"
            );

            assert_eq!(object.location(py)?, initial_location);
            assert_eq!(object.rotation_euler(py)?, initial_euler);
            assert_eq!(object.rotation_mode(py)?, initial_mode);
            assert_eq!(object.scale(py)?, initial_scale);

            assert!(
                matches!(
                    object.resize(access, [f64::MAX, 1.0, 1.0]),
                    Err(BlError::ValueError(_))
                ),
                "overflowing resize must be rejected"
            );
            assert_eq!(
                object.scale(py)?,
                initial_scale,
                "overflow preflight must leave object scale unchanged"
            );
            Ok(())
        })
        .expect("initialized test interpreter should be attachable")
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    #[allow(
        clippy::float_cmp,
        reason = "unchanged floats after rejection and exact ±f32::MAX results are the contract"
    )]
    fn transform_preflight_checks_computed_blender_float_range() -> BlResult<()> {
        use blr::MeshGeometryExt;

        Python::initialize();
        Python::try_attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let object = Object::try_new_mesh(access, [0.0; 3], [0.0; 3])?;
            object.set_scale(py, &[2.0, 1.0, 1.0])?;
            object
                .bind(py)
                .setattr(intern!(py, "rotation_mode"), "QUATERNION")?;

            let max = f64::from(f32::MAX);
            let twice_max = 2.0 * max;
            let initial_location = object.location(py)?;
            let initial_scale = object.scale(py)?;
            let initial_mode = object.rotation_mode(py)?;
            let initial_quaternion = object.rotation_quaternion(py)?;

            // A rejected preflight must not invalidate an outstanding evaluated-mesh lease.
            let depsgraph = bpy::evaluated_depsgraph_get(py)?;
            let mut evaluated = object.evaluated_mesh(access, &depsgraph)?;
            for delta in [twice_max, -twice_max] {
                assert!(
                    matches!(
                        object.translate(access, [delta, 0.0, 0.0]),
                        Err(BlError::ValueError(_))
                    ),
                    "out-of-range translation must be rejected"
                );
                assert_eq!(object.location(py)?, initial_location);
            }
            for delta in [twice_max, -twice_max] {
                assert!(
                    matches!(
                        object.rotate_euler(access, [delta, 0.0, 0.0]),
                        Err(BlError::ValueError(_))
                    ),
                    "out-of-range Euler rotation must be rejected"
                );
                assert_eq!(object.rotation_mode(py)?, initial_mode);
                assert_eq!(object.rotation_quaternion(py)?, initial_quaternion);
            }
            for factor in [twice_max, -twice_max] {
                assert!(
                    matches!(
                        object.resize(access, [factor, 1.0, 1.0]),
                        Err(BlError::ValueError(_))
                    ),
                    "out-of-range resize must be rejected"
                );
                assert_eq!(object.scale(py)?, initial_scale);
            }
            evaluated.positions(access)?;
            evaluated.close(access)?;

            // Raw deltas and factors can exceed f32::MAX when the computed setter value is in range.
            object.set_location(py, &[-max, 0.0, 0.0])?;
            object.translate(access, [twice_max, 0.0, 0.0])?;
            assert_eq!(object.location(py)?, [max, 0.0, 0.0]);
            object.translate(access, [-twice_max, 0.0, 0.0])?;
            assert_eq!(object.location(py)?, [-max, 0.0, 0.0]);

            object
                .bind(py)
                .setattr(intern!(py, "rotation_mode"), "XYZ")?;
            object.set_rotation_euler(py, &[-max, 0.0, 0.0])?;
            object.rotate_euler(access, [twice_max, 0.0, 0.0])?;
            assert_eq!(object.rotation_euler(py)?, [max, 0.0, 0.0]);
            object.rotate_euler(access, [-twice_max, 0.0, 0.0])?;
            assert_eq!(object.rotation_euler(py)?, [-max, 0.0, 0.0]);

            object.set_scale(py, &[0.5, 1.0, 1.0])?;
            object.resize(access, [twice_max, 1.0, 1.0])?;
            assert_eq!(object.scale(py)?, [max, 1.0, 1.0]);
            object.set_scale(py, &[0.5, 1.0, 1.0])?;
            object.resize(access, [-twice_max, 1.0, 1.0])?;
            assert_eq!(object.scale(py)?, [-max, 1.0, 1.0]);
            Ok(())
        })
        .expect("initialized test interpreter should be attachable")
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn invalid_object_constructors_preserve_edit_mode_and_data() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let object = Object::try_new_mesh(access, [0.0; 3], [0.0; 3])?;
            object.set_mode(access, Object_mode::Edit)?;

            let data = py.import("bpy")?.getattr("data")?;
            let object_count = data.getattr("objects")?.len()?;
            let mesh_count = data.getattr("meshes")?.len()?;
            let before = context_oracle(py)?;
            let reject_without_mode_change =
                |label: &str, result: BlResult<Object>| -> BlResult<()> {
                    assert!(matches!(result, Err(BlError::ValueError(_))), "{label}");
                    let mode: String = object.bind(py).getattr(intern!(py, "mode"))?.extract()?;
                    assert_eq!(mode, "EDIT", "{label} must preserve Edit mode");
                    assert_eq!(data.getattr("objects")?.len()?, object_count, "{label}");
                    assert_eq!(data.getattr("meshes")?.len()?, mesh_count, "{label}");
                    assert_eq!(context_oracle(py)?, before, "{label}");
                    Ok(())
                };
            reject_without_mode_change(
                "empty NaN location",
                Object::try_new_empty(access, [f64::NAN, 0.0, 0.0], [0.0; 3]),
            )?;
            reject_without_mode_change(
                "camera infinite rotation",
                Object::try_new_camera(access, [0.0; 3], [0.0, f64::INFINITY, 0.0]),
            )?;
            reject_without_mode_change(
                "light out-of-range location",
                Object::try_new_light(access, Light_type::Point, [f64::MAX, 0.0, 0.0], [0.0; 3]),
            )?;
            reject_without_mode_change(
                "mesh negative-infinite rotation",
                Object::try_new_mesh(access, [0.0; 3], [0.0, f64::NEG_INFINITY, 0.0]),
            )?;
            reject_without_mode_change(
                "pointcloud out-of-range location",
                Object::try_new_pointcloud(access, [-f64::MAX, 0.0, 0.0], [0.0; 3]),
            )?;
            reject_without_mode_change(
                "text NaN rotation",
                Object::try_new_text(access, [0.0; 3], [0.0, f64::NAN, 0.0]),
            )?;
            reject_without_mode_change(
                "volume out-of-range location",
                Object::try_new_volume(access, [f64::MAX, 0.0, 0.0], [0.0; 3]),
            )?;
            object.set_mode(access, Object_mode::Object)?;
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn rotate_quaternion_composes_from_every_active_rotation_mode() -> BlResult<()> {
        Python::initialize();
        Python::try_attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let initial_euler = [0.31, -0.47, 0.22];
            let delta = UnitQuaternion::from_euler_angles(0.4, 0.7, -0.2);
            let initial_quaternion = py
                .import("mathutils")?
                .getattr("Euler")?
                .call1((initial_euler, "XZY"))?
                .call_method0("to_quaternion")?;
            let initial_wxyz = [
                initial_quaternion.get_item(0)?.extract::<f64>()?,
                initial_quaternion.get_item(1)?.extract::<f64>()?,
                initial_quaternion.get_item(2)?.extract::<f64>()?,
                initial_quaternion.get_item(3)?.extract::<f64>()?,
            ];
            let current = UnitQuaternion::from_quaternion(Quaternion::new(
                initial_wxyz[0],
                initial_wxyz[1],
                initial_wxyz[2],
                initial_wxyz[3],
            ));
            let expected_rotation = current * delta;
            let expected_quaternion = expected_rotation.quaternion();
            let expected_wxyz = [
                expected_quaternion.w,
                expected_quaternion.i,
                expected_quaternion.j,
                expected_quaternion.k,
            ];
            let mut mismatches = Vec::new();

            for mode in ["XZY", "AXIS_ANGLE", "QUATERNION"] {
                let object = Object::try_new_empty(access, [0.0; 3], [0.0; 3])?;
                let expected = Object::try_new_empty(access, [0.0; 3], [0.0; 3])?;
                object
                    .bind(py)
                    .setattr(intern!(py, "rotation_mode"), mode)?;
                match mode {
                    "XZY" => object
                        .bind(py)
                        .setattr(intern!(py, "rotation_euler"), initial_euler)?,
                    "AXIS_ANGLE" => {
                        let axis_angle = initial_quaternion.call_method0("to_axis_angle")?;
                        let axis: [f64; 3] = axis_angle.get_item(0)?.extract()?;
                        let angle: f64 = axis_angle.get_item(1)?.extract()?;
                        object.bind(py).setattr(
                            intern!(py, "rotation_axis_angle"),
                            [angle, axis[0], axis[1], axis[2]],
                        )?;
                    }
                    "QUATERNION" => object
                        .bind(py)
                        .setattr(intern!(py, "rotation_quaternion"), initial_wxyz)?,
                    _ => unreachable!(),
                }
                expected
                    .bind(py)
                    .setattr(intern!(py, "rotation_mode"), "QUATERNION")?;
                expected
                    .bind(py)
                    .setattr(intern!(py, "rotation_quaternion"), expected_wxyz)?;

                object.rotate_quaternion(access, delta)?;
                py.import("bpy")?
                    .getattr("context")?
                    .getattr("view_layer")?
                    .call_method0("update")?;
                let actual_matrix = world_matrix(py, &object)?;
                let expected_matrix = world_matrix(py, &expected)?;
                let max_error = actual_matrix
                    .iter()
                    .zip(&expected_matrix)
                    .map(|(actual, expected)| (actual - expected).abs())
                    .fold(0.0_f64, f64::max);
                if max_error >= 1.0e-6 {
                    mismatches.push(format!("{mode}: matrix max error {max_error}"));
                }
            }

            assert_eq!(mismatches.len(), 0, "{mismatches:?}");
            Ok(())
        })
        .expect("initialized test interpreter should be attachable")
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn rotate_euler_converts_alternate_mode_before_component_addition() -> BlResult<()> {
        Python::initialize();
        Python::try_attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let object = Object::try_new_empty(access, [0.0; 3], [0.0; 3])?;
            let expected = Object::try_new_empty(access, [0.0; 3], [0.0; 3])?;
            let initial = [0.31, -0.47, 0.22];
            let increment = [0.4, 0.7, -0.2];

            object
                .bind(py)
                .setattr(intern!(py, "rotation_mode"), "XZY")?;
            object
                .bind(py)
                .setattr(intern!(py, "rotation_euler"), initial)?;

            // Convert the active XZY orientation without changing it, then add the increment in
            // XYZ components. This distinguishes component addition from quaternion composition.
            let xyz: [f64; 3] = py
                .import("mathutils")?
                .getattr("Euler")?
                .call1((initial, "XZY"))?
                .call_method1("to_quaternion", ())?
                .call_method1("to_euler", ("XYZ",))?
                .extract()?;
            expected.bind(py).setattr(
                intern!(py, "rotation_euler"),
                [
                    xyz[0] + increment[0],
                    xyz[1] + increment[1],
                    xyz[2] + increment[2],
                ],
            )?;

            object.rotate_euler(access, increment)?;
            py.import("bpy")?
                .getattr("context")?
                .getattr("view_layer")?
                .call_method0("update")?;

            let mode: String = object
                .bind(py)
                .getattr(intern!(py, "rotation_mode"))?
                .extract()?;
            assert_eq!(mode, "XYZ");

            let actual_matrix = world_matrix(py, &object)?;
            let expected_matrix = world_matrix(py, &expected)?;
            for (index, (actual, expected)) in
                actual_matrix.iter().zip(&expected_matrix).enumerate()
            {
                assert!(
                    (actual - expected).abs() < 1.0e-6,
                    "matrix element {index} differs: {actual} vs {expected}"
                );
            }
            Ok(())
        })
        .expect("initialized test interpreter should be attachable")
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn rotate_euler_converts_quaternion_and_axis_angle_before_component_addition() -> BlResult<()> {
        Python::initialize();
        Python::try_attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let initial = [0.31, -0.47, 0.22];
            let increment = [0.4, 0.7, -0.2];
            let initial_quaternion = py
                .import("mathutils")?
                .getattr("Euler")?
                .call1((initial, "XZY"))?
                .call_method0("to_quaternion")?;
            let xyz: [f64; 3] = initial_quaternion
                .call_method1("to_euler", ("XYZ",))?
                .extract()?;

            for mode in ["QUATERNION", "AXIS_ANGLE"] {
                let object = Object::try_new_empty(access, [0.0; 3], [0.0; 3])?;
                let expected = Object::try_new_empty(access, [0.0; 3], [0.0; 3])?;
                object
                    .bind(py)
                    .setattr(intern!(py, "rotation_mode"), mode)?;
                if mode == "QUATERNION" {
                    let quaternion: [f64; 4] = [
                        initial_quaternion.get_item(0)?.extract()?,
                        initial_quaternion.get_item(1)?.extract()?,
                        initial_quaternion.get_item(2)?.extract()?,
                        initial_quaternion.get_item(3)?.extract()?,
                    ];
                    object
                        .bind(py)
                        .setattr(intern!(py, "rotation_quaternion"), quaternion)?;
                } else {
                    let axis_angle = initial_quaternion.call_method0("to_axis_angle")?;
                    let axis: [f64; 3] = axis_angle.get_item(0)?.extract()?;
                    let angle: f64 = axis_angle.get_item(1)?.extract()?;
                    object.bind(py).setattr(
                        intern!(py, "rotation_axis_angle"),
                        [angle, axis[0], axis[1], axis[2]],
                    )?;
                }
                expected.bind(py).setattr(
                    intern!(py, "rotation_euler"),
                    [
                        xyz[0] + increment[0],
                        xyz[1] + increment[1],
                        xyz[2] + increment[2],
                    ],
                )?;

                object.rotate_euler(access, increment)?;
                py.import("bpy")?
                    .getattr("context")?
                    .getattr("view_layer")?
                    .call_method0("update")?;
                assert_eq!(
                    object
                        .bind(py)
                        .getattr(intern!(py, "rotation_mode"))?
                        .extract::<String>()?,
                    "XYZ"
                );
                let actual_matrix = world_matrix(py, &object)?;
                let expected_matrix = world_matrix(py, &expected)?;
                for (index, (actual, expected)) in
                    actual_matrix.iter().zip(&expected_matrix).enumerate()
                {
                    assert!(
                        (actual - expected).abs() < 1.0e-6,
                        "mode {mode}, matrix element {index} differs: {actual} vs {expected}"
                    );
                }
            }
            Ok(())
        })
        .expect("initialized test interpreter should be attachable")
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn keep_transform_reparent_restores_world_matrix() -> BlResult<()> {
        Python::initialize();
        Python::try_attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let first_parent = Object::try_new_empty(access, [5.0, -2.0, 1.0], [0.2, 0.1, -0.3])?;
            let second_parent = Object::try_new_empty(access, [-4.0, 3.0, 2.0], [-0.4, 0.3, 0.2])?;
            let child = Object::try_new_empty(access, [1.0, 2.0, 3.0], [0.3, -0.2, 0.5])?;
            child.set_scale(py, &[1.5, 0.75, 2.0])?;

            child.parent_to(access, &first_parent, ParentTransform::KeepWorld)?;
            let before = world_matrix(py, &child)?;
            child.parent_to(access, &second_parent, ParentTransform::KeepWorld)?;
            let after = world_matrix(py, &child)?;

            assert_eq!(before.len(), 16);
            assert_eq!(after.len(), 16);
            // `parent_to` evaluates the view layer, so both matrices are recomposed from Blender's
            // single-precision location, rotation and scale.
            for (index, (before, after)) in before.iter().zip(&after).enumerate() {
                assert!(
                    (before - after).abs() < 1.0e-6,
                    "world matrix element {index} changed: {before} -> {after}"
                );
            }
            let actual_parent = child.parent(py)?.expect("child parent");
            assert!(
                actual_parent.bind(py).is(second_parent.bind(py).as_any()),
                "child must reference the second parent"
            );
            Ok(())
        })
        .expect("initialized test interpreter should be attachable")
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn keep_transform_reparent_after_unevaluated_parent_translation_preserves_world_matrix()
    -> BlResult<()> {
        Python::initialize();
        Python::try_attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let parent = Object::try_new_empty(access, [1.0, 2.0, 3.0], [0.1, -0.2, 0.3])?;
            let child = Object::try_new_empty(access, [-2.0, 1.5, 0.5], [-0.3, 0.2, 0.4])?;
            child.set_scale(py, &[1.5, 0.75, 2.0])?;
            // Evaluate the scene first, so that only the parent's move below is unevaluated and
            // the baseline already contains the child's scale.
            py.import("bpy")?
                .getattr("context")?
                .getattr("view_layer")?
                .call_method0("update")?;
            let before = world_matrix(py, &child)?;

            // Deliberately do not update the view layer between moving the parent and parenting.
            parent.translate(access, [4.0, -3.0, 2.0])?;
            child.parent_to(access, &parent, ParentTransform::KeepWorld)?;
            py.import("bpy")?
                .getattr("context")?
                .getattr("view_layer")?
                .call_method0("update")?;
            let after = world_matrix(py, &child)?;

            for (index, (before, after)) in before.iter().zip(&after).enumerate() {
                assert!(
                    (before - after).abs() < 1.0e-6,
                    "world matrix element {index} changed: {before} -> {after}"
                );
            }
            Ok(())
        })
        .expect("initialized test interpreter should be attachable")
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn parenting_to_descendant_is_rejected_without_changing_parents() -> BlResult<()> {
        Python::initialize();
        Python::try_attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let a = Object::try_new_empty(access, [0.0; 3], [0.0; 3])?;
            let a_child = Object::try_new_empty(access, [1.0; 3], [0.0; 3])?;
            a_child.parent_to(access, &a, ParentTransform::KeepWorld)?;
            let a_parent_before = a.parent(py)?;
            let child_parent_before = a_child.parent(py)?;

            assert!(
                a.parent_to(access, &a_child, ParentTransform::KeepWorld)
                    .is_err(),
                "parenting to a descendant must be rejected"
            );

            assert_eq!(a.parent(py)?.is_some(), a_parent_before.is_some());
            assert_eq!(a_child.parent(py)?.is_some(), child_parent_before.is_some());
            let actual_child_parent = a_child.parent(py)?.expect("child parent");
            assert!(
                actual_child_parent.bind(py).is(a.bind(py).as_any()),
                "rejected parenting must preserve the child parent"
            );
            Ok(())
        })
        .expect("initialized test interpreter should be attachable")
    }
}
