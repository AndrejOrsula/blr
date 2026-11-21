//! Rotation-mode-aware keyframing contract. Live cases run in isolated Blender processes with
//! `bash scripts/run_live_tests.sh --only rotation_keyframes`.

#[cfg(test)]
mod tests {
    use blr::prelude::{
        BlResult, BlendProject, BlenderSession, Object, Object_rotation_mode, PyObjectBase, bpy,
    };
    use blr::raw::blr_sys::bpy::types::ObjectMethods;
    use blr::{BlError, ModeAwareKeyframeTransformOutcome, ObjectExt};
    use pyo3::prelude::{PyAnyMethods, PyModule, Python};
    use pyo3::types::PyDict;

    type CurveKey = (f64, f64);
    type ActionCurve = (String, usize, Vec<CurveKey>);

    fn action_curves(py: Python<'_>, object: &Object) -> BlResult<Vec<ActionCurve>> {
        let animation = object.bind(py).getattr("animation_data")?;
        if animation.is_none() {
            return Ok(Vec::new());
        }
        let action = animation.getattr("action")?;
        if action.is_none() {
            return Ok(Vec::new());
        }
        let slot = animation.getattr("action_slot")?;
        let mut curves = Vec::new();
        for layer in action.getattr("layers")?.try_iter()? {
            for strip in layer?.getattr("strips")?.try_iter()? {
                let channelbag = strip?.call_method1("channelbag", (&slot,))?;
                if channelbag.is_none() {
                    continue;
                }
                for curve in channelbag.getattr("fcurves")?.try_iter()? {
                    let curve = curve?;
                    let path = curve.getattr("data_path")?.extract()?;
                    let index = curve.getattr("array_index")?.extract()?;
                    let mut keys = Vec::new();
                    for point in curve.getattr("keyframe_points")?.try_iter()? {
                        let point = point?;
                        keys.push((
                            point.getattr("co")?.get_item(0)?.extract()?,
                            point.getattr("co")?.get_item(1)?.extract()?,
                        ));
                    }
                    curves.push((path, index, keys));
                }
            }
        }
        Ok(curves)
    }

    fn set_mode(py: Python<'_>, object: &Object, mode: Object_rotation_mode) -> BlResult<()> {
        object.set_rotation_mode(py, &mode)?;
        Ok(())
    }

    fn direct_keyframe(py: Python<'_>, object: &Object, path: &str, frame: i32) -> BlResult<()> {
        use pyo3::prelude::PyDictMethods;

        let kwargs = PyDict::new(py);
        kwargs.set_item("data_path", path)?;
        kwargs.set_item("frame", frame)?;
        object
            .bind(py)
            .call_method("keyframe_insert", (), Some(&kwargs))?;
        Ok(())
    }

    fn world_matrix(py: Python<'_>, object: &Object) -> BlResult<Vec<f64>> {
        let mut values = Vec::with_capacity(16);
        for row in object.bind(py).getattr("matrix_world")?.try_iter()? {
            for value in row?.try_iter()? {
                values.push(value?.extract::<f64>()?);
            }
        }
        Ok(values)
    }

    fn assert_mode_aware_outcome(
        outcome: ModeAwareKeyframeTransformOutcome,
        expected_mode: Object_rotation_mode,
    ) {
        assert_eq!(outcome.rotation_mode, expected_mode);
        assert!(outcome.all_inserted(), "unexpected outcome: {outcome:?}");
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    #[expect(
        clippy::float_cmp,
        reason = "keyed values and integral frames must round-trip unchanged through Blender"
    )]
    #[expect(
        clippy::too_many_lines,
        reason = "one live fixture checks transform, frame, and curve invariants across all eight modes without duplicating Blender setup"
    )]
    fn keys_the_active_rotation_path_at_the_explicit_frame_for_every_mode() -> BlResult<()> {
        use blr::SceneExt;
        use blr::raw::blr_sys::bpy::types::SceneMethods;

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let scene = bpy::context::scene(py)?.expect("context scene");
            scene.set_frame(access, 4)?;

            let modes = [
                (Object_rotation_mode::Xyz, "rotation_euler"),
                (Object_rotation_mode::Xzy, "rotation_euler"),
                (Object_rotation_mode::Yxz, "rotation_euler"),
                (Object_rotation_mode::Yzx, "rotation_euler"),
                (Object_rotation_mode::Zxy, "rotation_euler"),
                (Object_rotation_mode::Zyx, "rotation_euler"),
                (Object_rotation_mode::Quaternion, "rotation_quaternion"),
                (Object_rotation_mode::AxisAngle, "rotation_axis_angle"),
            ];

            for (index, (mode, selected_path)) in (0_u8..).zip(modes) {
                let object =
                    Object::try_new_empty(access, [f64::from(index), 2.0, -3.0], [0.0; 3])?;
                set_mode(py, &object, mode)?;
                object.set_location(py, &[f64::from(index) + 0.25, -1.5, 2.75])?;
                object.set_scale(py, &[1.25, 0.75, 2.0])?;
                match mode {
                    Object_rotation_mode::Quaternion => {
                        object.set_rotation_quaternion(py, &[2.0, 0.25, -0.5, 0.75])?;
                    }
                    Object_rotation_mode::AxisAngle => {
                        object.set_rotation_axis_angle(py, &[1.2, 2.0, -0.5, 0.25])?;
                    }
                    _ => object.set_rotation_euler(py, &[0.31, -0.47, 0.22])?,
                }

                // A pre-existing curve on a different rotation path must survive unchanged.
                assert!(
                    object.insert_keyframe(access, "rotation_euler", Some(2))?,
                    "pre-existing rotation_euler keyframe insertion failed"
                );
                let before_location = object.location(py)?;
                let before_scale = object.scale(py)?;
                let before_euler = object.rotation_euler(py)?;
                let before_quaternion = object.rotation_quaternion(py)?;
                let before_axis_angle = object.rotation_axis_angle(py)?;

                let outcome = object.keyframe_transform_for_rotation_mode(access, Some(12))?;
                assert_mode_aware_outcome(outcome, mode);
                assert_eq!(
                    scene.frame_current(py)?,
                    4,
                    "explicit frame must not evaluate"
                );
                assert_eq!(object.rotation_mode(py)?, mode, "rotation mode changed");
                assert_eq!(object.location(py)?, before_location);
                assert_eq!(object.scale(py)?, before_scale);
                assert_eq!(object.rotation_euler(py)?, before_euler);
                assert_eq!(object.rotation_quaternion(py)?, before_quaternion);
                assert_eq!(object.rotation_axis_angle(py)?, before_axis_angle);

                let curves = action_curves(py, &object)?;
                for path in ["location", selected_path, "scale"] {
                    assert!(
                        curves.iter().any(|(curve_path, _, keys)| {
                            curve_path == path && keys.iter().any(|(frame, _)| *frame == 12.0)
                        }),
                        "missing {path} key at frame 12 for {mode:?}: {curves:?}"
                    );
                }
                assert!(
                    curves.iter().any(|(path, _, keys)| {
                        path == "rotation_euler" && keys.iter().any(|(frame, _)| *frame == 2.0)
                    }),
                    "pre-existing rotation_euler curve was lost: {curves:?}"
                );
                let selected_values: &[f64] = match selected_path {
                    "rotation_quaternion" => &before_quaternion,
                    "rotation_axis_angle" => &before_axis_angle,
                    _ => &before_euler,
                };
                for (path, values) in [
                    ("location", &before_location[..]),
                    (selected_path, selected_values),
                    ("scale", &before_scale[..]),
                ] {
                    for (array_index, expected) in values.iter().enumerate() {
                        let curve = curves
                            .iter()
                            .find(|(curve_path, index, _)| {
                                curve_path == path && *index == array_index
                            })
                            .unwrap_or_else(|| {
                                panic!("missing {path}[{array_index}] curve: {curves:?}")
                            });
                        let (_, _, keys) = curve;
                        let actual = keys
                            .iter()
                            .find(|(key_frame, _)| *key_frame == 12.0)
                            .unwrap_or_else(|| panic!("missing frame 12 in {curve:?}"))
                            .1;
                        assert_eq!(
                            actual, *expected,
                            "unexpected value for {path}[{array_index}]"
                        );
                    }
                }
            }
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn rejects_invalid_stored_values_before_any_curve_is_created() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;

            let quaternion = Object::try_new_empty(access, [0.0; 3], [0.0; 3])?;
            set_mode(py, &quaternion, Object_rotation_mode::Quaternion)?;
            quaternion.set_rotation_quaternion(py, &[0.0; 4])?;
            let error = quaternion
                .keyframe_transform_for_rotation_mode(access, Some(7))
                .expect_err("zero quaternion must be rejected");
            assert!(
                matches!(error, BlError::ValueError(message) if message.contains("zero")),
                "zero quaternion error must be a value error mentioning zero"
            );
            assert_eq!(action_curves(py, &quaternion)?, Vec::new());

            let axis_angle = Object::try_new_empty(access, [0.0; 3], [0.0; 3])?;
            set_mode(py, &axis_angle, Object_rotation_mode::AxisAngle)?;
            axis_angle.set_rotation_axis_angle(py, &[1.0, 0.0, 0.0, 0.0])?;
            let error = axis_angle
                .keyframe_transform_for_rotation_mode(access, Some(7))
                .expect_err("nonzero angle with zero axis must be rejected");
            assert!(
                matches!(error, BlError::ValueError(message) if message.contains("axis")),
                "zero axis error must be a value error mentioning axis"
            );
            assert_eq!(action_curves(py, &axis_angle)?, Vec::new());

            let identity = Object::try_new_empty(access, [0.0; 3], [0.0; 3])?;
            set_mode(py, &identity, Object_rotation_mode::AxisAngle)?;
            identity.set_rotation_axis_angle(py, &[0.0, 0.0, 0.0, 0.0])?;
            assert!(
                identity
                    .keyframe_transform_for_rotation_mode(access, Some(7))?
                    .all_inserted(),
                "zero-angle axis-angle identity must key all transform channels"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    #[allow(
        clippy::float_cmp,
        reason = "both objects evaluate identical keys, so Blender must yield identical floats"
    )]
    fn evaluated_midpoints_match_blenders_direct_keyframe_oracle() -> BlResult<()> {
        use blr::SceneExt;

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let scene = bpy::context::scene(py)?.expect("context scene");

            for (start, end) in [
                ([1.0, 0.0, 0.0, 0.0], [0.5, 0.5, 0.5, 0.5]),
                ([1.0, 0.0, 0.0, 0.0], [-1.0, 0.0, 0.0, 0.0]),
            ] {
                let actual = Object::try_new_empty(access, [0.0; 3], [0.0; 3])?;
                let oracle = Object::try_new_empty(access, [0.0; 3], [0.0; 3])?;
                set_mode(py, &actual, Object_rotation_mode::Quaternion)?;
                set_mode(py, &oracle, Object_rotation_mode::Quaternion)?;
                for (frame, quaternion) in [(1, start), (9, end)] {
                    actual.set_rotation_quaternion(py, &quaternion)?;
                    oracle.set_rotation_quaternion(py, &quaternion)?;
                    actual.keyframe_transform_for_rotation_mode(access, Some(frame))?;
                    direct_keyframe(py, &oracle, "location", frame)?;
                    direct_keyframe(py, &oracle, "rotation_quaternion", frame)?;
                    direct_keyframe(py, &oracle, "scale", frame)?;
                }
                scene.set_frame(access, 5)?;
                let actual_rotation = actual.rotation_quaternion(py)?;
                let oracle_rotation = oracle.rotation_quaternion(py)?;
                assert_eq!(
                    actual_rotation, oracle_rotation,
                    "helper midpoint must match Blender's direct keyframe evaluation for {start:?} -> {end:?}"
                );
            }

            let actual = Object::try_new_empty(access, [0.0; 3], [0.0; 3])?;
            let oracle = Object::try_new_empty(access, [0.0; 3], [0.0; 3])?;
            set_mode(py, &actual, Object_rotation_mode::AxisAngle)?;
            set_mode(py, &oracle, Object_rotation_mode::AxisAngle)?;
            for (frame, axis_angle) in [(1, [0.35, 2.0, 1.0, -0.5]), (9, [1.6, -1.0, 0.25, 3.0])] {
                actual.set_rotation_axis_angle(py, &axis_angle)?;
                oracle.set_rotation_axis_angle(py, &axis_angle)?;
                actual.keyframe_transform_for_rotation_mode(access, Some(frame))?;
                direct_keyframe(py, &oracle, "location", frame)?;
                direct_keyframe(py, &oracle, "rotation_axis_angle", frame)?;
                direct_keyframe(py, &oracle, "scale", frame)?;
            }
            scene.set_frame(access, 5)?;
            assert_eq!(
                actual.rotation_axis_angle(py)?,
                oracle.rotation_axis_angle(py)?,
                "axis-angle midpoint values must match Blender's direct keyframe evaluation"
            );
            let actual_matrix = world_matrix(py, &actual)?;
            let oracle_matrix = world_matrix(py, &oracle)?;
            for (index, (actual, oracle)) in actual_matrix.iter().zip(&oracle_matrix).enumerate() {
                assert!(
                    (actual - oracle).abs() < 1.0e-7,
                    "axis-angle midpoint matrix element {index} differs: {actual} vs {oracle}"
                );
            }
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    #[expect(
        clippy::float_cmp,
        reason = "keyframe frames are integral values that Blender stores exactly"
    )]
    fn one_object_reselects_rotation_path_after_each_mode_change() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let object = Object::try_new_empty(access, [0.0; 3], [0.0; 3])?;

            // Preserve an existing quaternion curve while Euler is active for the first insert.
            assert!(
                object.insert_keyframe(access, "rotation_quaternion", Some(20))?,
                "pre-existing quaternion keyframe insertion failed"
            );
            let sequence = [
                (Object_rotation_mode::Xzy, "rotation_euler", 1),
                (Object_rotation_mode::Quaternion, "rotation_quaternion", 2),
                (Object_rotation_mode::AxisAngle, "rotation_axis_angle", 3),
                (Object_rotation_mode::Zyx, "rotation_euler", 4),
            ];
            for (mode, path, frame) in sequence {
                set_mode(py, &object, mode)?;
                match mode {
                    Object_rotation_mode::Quaternion => {
                        object.set_rotation_quaternion(py, &[1.25, 0.25, -0.5, 0.75])?;
                    }
                    Object_rotation_mode::AxisAngle => {
                        object.set_rotation_axis_angle(py, &[0.8, 1.5, -0.25, 0.5])?;
                    }
                    _ => object.set_rotation_euler(py, &[0.2, -0.4, 0.6])?,
                }
                let outcome = object.keyframe_transform_for_rotation_mode(access, Some(frame))?;
                assert_mode_aware_outcome(outcome, mode);
                let curves = action_curves(py, &object)?;
                assert!(
                    curves.iter().any(|(curve_path, _, keys)| {
                        curve_path == path
                            && keys
                                .iter()
                                .any(|(key_frame, _)| *key_frame == f64::from(frame))
                    }),
                    "mode {mode:?} must key {path} at {frame}: {curves:?}"
                );
            }

            let curves = action_curves(py, &object)?;
            for path in [
                "rotation_euler",
                "rotation_quaternion",
                "rotation_axis_angle",
            ] {
                assert!(
                    curves.iter().any(|(curve_path, _, _)| curve_path == path),
                    "rotation path was lost while changing mode: {path}; curves: {curves:?}"
                );
            }
            assert!(
                curves.iter().any(|(path, _, keys)| {
                    path == "rotation_quaternion" && keys.iter().any(|(frame, _)| *frame == 20.0)
                }),
                "pre-existing quaternion key was lost: {curves:?}"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn dispatched_failure_reports_prior_call_and_keeps_only_prior_curve() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let object = Object::try_new_empty(access, [0.0; 3], [0.0; 3])?;
            set_mode(py, &object, Object_rotation_mode::Quaternion)?;

            let object_type = py.import("bpy")?.getattr("types")?.getattr("Object")?;
            let original = object_type.getattr("keyframe_insert")?;
            let patch = PyModule::from_code(
                py,
                c"def injected(self, *args, **kwargs):\n    if kwargs.get('data_path') == 'rotation_quaternion':\n        raise RuntimeError('injected rotation keyframe failure')\n    return _original(self, *args, **kwargs)\n",
                c"<rotation_keyframes>",
                c"_blr_rotation_keyframe_failure",
            )?;
            patch.setattr("_original", &original)?;
            object_type.setattr("keyframe_insert", patch.getattr("injected")?)?;

            let result = object.keyframe_transform_for_rotation_mode(access, Some(6));
            object_type.setattr("keyframe_insert", original)?;
            assert!(
                matches!(
                    result,
                    Err(BlError::PartialMutation {
                        operation: "Object::keyframe_transform_for_rotation_mode",
                        completed_steps: 1,
                        source,
                        ..
                    }) if matches!(&*source, BlError::PyError(error) if error.to_string().contains("injected rotation keyframe failure"))
                ),
                "injected rotation failure must report one completed keyframe step"
            );
            let curves = action_curves(py, &object)?;
            assert!(
                curves.iter().any(|(path, _, _)| path == "location"),
                "location curve from the completed keyframe step must remain"
            );
            assert!(
                curves
                    .iter()
                    .all(|(path, _, _)| path != "rotation_quaternion"),
                "failed quaternion keyframe insertion must leave no quaternion curve"
            );
            assert!(
                curves.iter().all(|(path, _, _)| path != "scale"),
                "scale curve must not be inserted after quaternion failure"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--only rotation_keyframes` in the bpy container"]
    fn legacy_transform_keyframes_report_partial_failure_after_prior_key() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let object = Object::try_new_empty(access, [0.0; 3], [0.0; 3])?;

            let object_type = py.import("bpy")?.getattr("types")?.getattr("Object")?;
            let original = object_type.getattr("keyframe_insert")?;
            let patch = PyModule::from_code(
                py,
                c"def injected(self, *args, **kwargs):\n    result = _original(self, *args, **kwargs)\n    if kwargs.get('data_path') == 'rotation_euler':\n        raise RuntimeError('injected legacy rotation keyframe failure after insertion')\n    return result\n",
                c"<legacy_rotation_keyframes>",
                c"_blr_legacy_rotation_keyframe_failure",
            )?;
            patch.setattr("_original", &original)?;
            object_type.setattr("keyframe_insert", patch.getattr("injected")?)?;

            let result = object.keyframe_transform(access, Some(9));
            object_type.setattr("keyframe_insert", original)?;
            assert!(
                matches!(
                    result,
                    Err(BlError::PartialMutation {
                        operation: "Object::keyframe_transform",
                        completed_steps: 1,
                        source,
                    }) if matches!(&*source, BlError::PyError(error)
                        if error.to_string().contains("injected legacy rotation keyframe failure after insertion"))
                ),
                "injected legacy rotation failure must report one completed keyframe step"
            );

            let curves = action_curves(py, &object)?;
            assert!(
                curves.iter().any(|(path, _, _)| path == "location"),
                "legacy keyframe failure must preserve the prior location curve"
            );
            assert!(
                curves.iter().any(|(path, _, _)| path == "rotation_euler"),
                "legacy keyframe failure after insertion must preserve the Euler curve"
            );
            assert!(
                curves.iter().all(|(path, _, _)| path != "scale"),
                "legacy keyframe failure must prevent later scale insertion"
            );
            Ok(())
        })
    }

    #[test]
    fn mode_aware_outcome_preserves_false_channel_results() {
        let outcome = ModeAwareKeyframeTransformOutcome {
            rotation_mode: Object_rotation_mode::Quaternion,
            location: true,
            rotation: false,
            scale: true,
        };
        assert!(
            !outcome.all_inserted(),
            "a false rotation result must make the combined outcome incomplete"
        );
        assert!(outcome.location, "location result must remain true");
        assert!(!outcome.rotation, "rotation result must remain false");
        assert!(outcome.scale, "scale result must remain true");
    }
}
