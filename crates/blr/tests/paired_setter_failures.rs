//! Injected second-write failures for paired setters — run one test per process in the bpy image.
//!
//! Blender's RNA setters accept or clamp ordinary out-of-range camera and rotation values, so
//! those values do not reliably exercise the second-write error path. These tests temporarily
//! wrap the actual Python `__setattr__` slot used by the generated setters, delegate normal writes,
//! and raise only for the selected second property.

#[cfg(test)]
mod tests {
    use blr::blr_sys::PyObjectBase;
    use blr::nalgebra::UnitQuaternion;
    use blr::prelude::{
        BlError, BlendProject, BlenderSession, BoneSpec, Object, ObjectExt, ParentTransform, bpy,
    };
    use pyo3::prelude::{Bound, PyResult, Python};
    use pyo3::types::{PyAny, PyAnyMethods, PyModule, PyType};

    fn assert_partial_error(error: BlError, operation: &str) {
        match error {
            BlError::PartialMutation {
                operation: got_operation,
                completed_steps,
                source,
            } => {
                assert_eq!(got_operation, operation);
                assert_eq!(completed_steps, 1);
                assert!(
                    matches!(&*source, BlError::PyError(_)),
                    "partial mutation should retain the Python setter error"
                );
                assert!(
                    source
                        .to_string()
                        .contains("injected second setter failure"),
                    "original Python error must be nested: {source:?}"
                );
            }
            other => panic!("expected PartialMutation, got {other:?}"),
        }
    }

    fn inject_setattr_failure<'py>(
        py: Python<'py>,
        object: &Bound<'py, PyAny>,
        failed_property: &str,
    ) -> PyResult<(Bound<'py, PyType>, Bound<'py, PyAny>, Bound<'py, PyModule>)> {
        let object_type = object.get_type();
        let original = object_type.getattr("__setattr__")?;
        let module = PyModule::from_code(
            py,
            c"calls = []
def injected(self, name, value):
    calls.append(name)
    if name == failed_property:
        raise RuntimeError('injected second setter failure')
    return original(self, name, value)
",
            c"blr_paired_setter_failure.py",
            c"blr_paired_setter_failure",
        )?;
        module.setattr("original", &original)?;
        module.setattr("failed_property", failed_property)?;
        object_type.setattr("__setattr__", module.getattr("injected")?)?;
        Ok((object_type, original, module))
    }

    fn restore_setattr(
        object_type: &Bound<'_, PyType>,
        original: &Bound<'_, PyAny>,
    ) -> PyResult<()> {
        object_type.setattr("__setattr__", original)
    }

    #[test]
    #[ignore = "requires live Blender 5.3.0; run one test per process in the bpy image"]
    #[allow(
        clippy::float_cmp,
        reason = "f32-representable camera values round-trip unchanged through Blender storage"
    )]
    fn camera_pairs_preserve_second_setter_errors_and_partial_values() {
        use blr::prelude::{CameraExt, CameraMethods};

        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let camera_object =
                Object::try_new_camera(access, [0.0; 3], [0.0; 3]).expect("camera object");
            let camera = camera_object.camera_data(access).expect("camera data");

            let old_clip_end = camera.clip_end(py).expect("clip end");
            let (camera_type, original, module) =
                inject_setattr_failure(py, camera.bind(py).as_any(), "clip_end")
                    .expect("install clip failure");
            let clip_result = camera.set_clip(access, 0.25, 120.0);
            restore_setattr(&camera_type, &original).expect("restore clip setter");
            let clip_error = clip_result.expect_err("second clip write must fail");
            assert_partial_error(clip_error, "Camera::set_clip");
            assert_eq!(camera.clip_start(py).expect("clip start"), 0.25);
            assert_eq!(camera.clip_end(py).expect("clip end"), old_clip_end);
            assert_eq!(
                module
                    .getattr("calls")
                    .expect("clip calls")
                    .extract::<Vec<String>>()
                    .expect("clip call names"),
                ["clip_start", "clip_end"]
            );

            let old_sensor_height = camera.sensor_height(py).expect("sensor height");
            let (camera_type, original, module) =
                inject_setattr_failure(py, camera.bind(py).as_any(), "sensor_height")
                    .expect("install sensor failure");
            let sensor_result = camera.set_sensor(access, 48.0, 30.0);
            restore_setattr(&camera_type, &original).expect("restore sensor setter");
            let sensor_error = sensor_result.expect_err("second sensor write must fail");
            assert_partial_error(sensor_error, "Camera::set_sensor");
            assert_eq!(camera.sensor_width(py).expect("sensor width"), 48.0);
            assert_eq!(
                camera.sensor_height(py).expect("sensor height"),
                old_sensor_height
            );
            assert_eq!(
                module
                    .getattr("calls")
                    .expect("sensor calls")
                    .extract::<Vec<String>>()
                    .expect("sensor call names"),
                ["sensor_width", "sensor_height"]
            );
        });
    }

    #[test]
    #[ignore = "requires live Blender 5.3.0; run one test per process in the bpy image"]
    #[allow(
        clippy::float_cmp,
        reason = "a failed quaternion write must leave the previously stored floats bit-identical"
    )]
    fn pose_rotation_preserves_second_setter_error_after_mode_change() {
        use blr::prelude::{PoseBoneExt, PoseBoneMethods};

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
                        head: [0.0; 3],
                        tail: [0.0, 1.0, 0.0],
                        ..Default::default()
                    }],
                )
                .expect("add bone");
            let root = armature
                .pose_bone(access, "root")
                .expect("pose bone lookup")
                .expect("root pose bone");
            let py_bone = root.bind(py);
            py_bone
                .setattr("rotation_mode", "XYZ")
                .expect("set starting mode");
            let original_quaternion = root.rotation_quaternion(py).expect("initial quaternion");

            let (bone_type, original, module) =
                inject_setattr_failure(py, py_bone.as_any(), "rotation_quaternion")
                    .expect("install quaternion failure");
            let rotation_result =
                root.set_rotation(access, UnitQuaternion::from_euler_angles(0.2, -0.3, 0.4));
            restore_setattr(&bone_type, &original).expect("restore pose setter");
            let rotation_error = rotation_result.expect_err("quaternion write must fail");
            assert_partial_error(rotation_error, "PoseBone::set_rotation");
            assert_eq!(
                root.rotation_mode(py).expect("rotation mode").as_py_name(),
                "QUATERNION"
            );
            assert_eq!(
                root.rotation_quaternion(py)
                    .expect("quaternion after failure"),
                original_quaternion,
                "failed second write must leave the previous quaternion value"
            );
            assert_eq!(
                module
                    .getattr("calls")
                    .expect("pose calls")
                    .extract::<Vec<String>>()
                    .expect("pose call names"),
                ["rotation_mode", "rotation_quaternion"]
            );
        });
    }

    #[test]
    #[ignore = "requires live Blender 5.3.0; run one test per process in the bpy image"]
    fn object_rotations_report_second_setter_errors_after_mode_change() {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");

            let euler_object =
                Object::try_new_empty(access, [0.0; 3], [0.0; 3]).expect("Euler object");
            euler_object
                .bind(py)
                .setattr("rotation_mode", "XZY")
                .expect("set starting Euler mode");
            let (object_type, original, module) =
                inject_setattr_failure(py, euler_object.bind(py).as_any(), "rotation_euler")
                    .expect("install Euler failure");
            let euler_result = euler_object.rotate_euler(access, [0.2, -0.3, 0.4]);
            restore_setattr(&object_type, &original).expect("restore Euler setter");
            assert_partial_error(
                euler_result.expect_err("second Euler write must fail"),
                "Object::rotate_euler",
            );
            assert_eq!(
                euler_object
                    .bind(py)
                    .getattr("rotation_mode")
                    .expect("Euler mode after failure")
                    .extract::<String>()
                    .expect("Euler mode string"),
                "XYZ"
            );
            assert_eq!(
                module
                    .getattr("calls")
                    .expect("Euler calls")
                    .extract::<Vec<String>>()
                    .expect("Euler call names"),
                ["rotation_mode", "rotation_euler"]
            );

            let quaternion_object =
                Object::try_new_empty(access, [0.0; 3], [0.0; 3]).expect("quaternion object");
            let (object_type, original, module) = inject_setattr_failure(
                py,
                quaternion_object.bind(py).as_any(),
                "rotation_quaternion",
            )
            .expect("install quaternion failure");
            let quaternion_result = quaternion_object
                .rotate_quaternion(access, UnitQuaternion::from_euler_angles(0.2, -0.3, 0.4));
            restore_setattr(&object_type, &original).expect("restore quaternion setter");
            assert_partial_error(
                quaternion_result.expect_err("second quaternion write must fail"),
                "Object::rotate_quaternion",
            );
            assert_eq!(
                quaternion_object
                    .bind(py)
                    .getattr("rotation_mode")
                    .expect("quaternion mode after failure")
                    .extract::<String>()
                    .expect("quaternion mode string"),
                "QUATERNION"
            );
            assert_eq!(
                module
                    .getattr("calls")
                    .expect("quaternion calls")
                    .extract::<Vec<String>>()
                    .expect("quaternion call names"),
                ["rotation_mode", "rotation_quaternion"]
            );
        });
    }

    #[test]
    #[ignore = "requires live Blender 5.3.0; run one test per process in the bpy image"]
    #[expect(
        clippy::too_many_lines,
        reason = "linear live-Blender scenario reads clearest as one sequence"
    )]
    fn parenting_reports_partial_setter_failures_and_invalidates_evaluated_meshes() {
        use blr::prelude::{MeshGeometryExt, ObjectMethods};

        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let parent = Object::try_new_empty(access, [0.0; 3], [0.0; 3]).expect("parent");

            let first_child =
                Object::try_new_empty(access, [0.0; 3], [0.0; 3]).expect("first child");
            let (object_type, original, module) =
                inject_setattr_failure(py, first_child.bind(py).as_any(), "parent")
                    .expect("install parent failure");
            let first_result = first_child.parent_to(access, &parent, ParentTransform::KeepWorld);
            restore_setattr(&object_type, &original).expect("restore parent setter");
            assert!(
                matches!(
                    first_result,
                    Err(BlError::PartialMutation {
                        operation: "Object::parent_to",
                        completed_steps: 0,
                        source,
                    }) if matches!(&*source, BlError::PyError(error)
                        if error.to_string().contains("injected second setter failure"))
                ),
                "first parent setter failure should report zero completed steps"
            );
            assert!(
                first_child
                    .parent(py)
                    .expect("parent after first failure")
                    .is_none(),
                "failed first parent setter should leave the child unparented"
            );
            assert_eq!(
                module
                    .getattr("calls")
                    .expect("first calls")
                    .extract::<Vec<String>>()
                    .expect("first call names"),
                ["parent"]
            );

            let second_child =
                Object::try_new_mesh(access, [0.0; 3], [0.0; 3]).expect("second child");
            let depsgraph = bpy::evaluated_depsgraph_get(py).expect("depsgraph");
            let mut evaluated = second_child
                .evaluated_mesh(access, &depsgraph)
                .expect("evaluated mesh");
            let (object_type, original, module) =
                inject_setattr_failure(py, second_child.bind(py).as_any(), "matrix_world")
                    .expect("install matrix failure");
            let second_result = second_child.parent_to(access, &parent, ParentTransform::KeepWorld);
            restore_setattr(&object_type, &original).expect("restore matrix setter");
            assert_partial_error(
                second_result.expect_err("matrix restore must fail"),
                "Object::parent_to",
            );
            assert!(
                second_child
                    .parent(py)
                    .expect("parent after matrix failure")
                    .is_some(),
                "the successful first setter must remain visible"
            );
            assert!(
                matches!(
                    evaluated.positions(access),
                    Err(BlError::ValueError(message)) if message.contains("invalidated")
                ),
                "parent mutation should invalidate the evaluated mesh"
            );
            assert!(
                evaluated.close(access).is_err(),
                "invalidated evaluated mesh should reject close"
            );
            assert_eq!(
                module
                    .getattr("calls")
                    .expect("second calls")
                    .extract::<Vec<String>>()
                    .expect("second call names"),
                ["parent", "matrix_world"]
            );

            let no_restore_child =
                Object::try_new_empty(access, [0.0; 3], [0.0; 3]).expect("no-restore child");
            let (object_type, original, module) =
                inject_setattr_failure(py, no_restore_child.bind(py).as_any(), "matrix_world")
                    .expect("install unused matrix failure");
            no_restore_child
                .parent_to(access, &parent, ParentTransform::Inherit)
                .expect("parent without transform restoration");
            restore_setattr(&object_type, &original).expect("restore unused matrix setter");
            assert!(
                no_restore_child
                    .parent(py)
                    .expect("parent without restoration")
                    .is_some(),
                "parenting without transform restoration should retain the parent"
            );
            assert_eq!(
                module
                    .getattr("calls")
                    .expect("no-restore calls")
                    .extract::<Vec<String>>()
                    .expect("no-restore call names"),
                ["parent"]
            );
        });
    }
}
