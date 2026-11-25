//! Live Blender regressions for temporary context override ordering.
use blr::{BlError, BlResult, BlendProject, BlenderSession, Object, TempOverride};
use pyo3::prelude::Python;
use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods};
use std::ffi::CString;

fn scene_name(py: Python<'_>) -> BlResult<String> {
    Ok(py
        .import("bpy")?
        .getattr("context")?
        .getattr("scene")?
        .getattr("name")?
        .extract()?)
}

#[test]
#[ignore = "requires a live bpy runtime; run with `--ignored` inside the Blender 5.3.0 container"]
fn explicit_close_rejects_out_of_order_and_restores_nested_scene_context() -> BlResult<()> {
    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py)?;
        let access = session.access(py)?;
        let scenes = py.import("bpy")?.getattr("data")?.getattr("scenes")?;
        let baseline = scene_name(py)?;
        let outer_scene = scenes.call_method1("new", ("blr_temp_override_outer",))?;

        let outer_overrides = PyDict::new(py);
        outer_overrides.set_item("scene", &outer_scene)?;
        let mut outer = TempOverride::try_new(access, &outer_overrides)?;
        assert_eq!(scene_name(py)?, "blr_temp_override_outer");

        let inner_overrides = PyDict::new(py);
        inner_overrides.set_item(
            "scene",
            py.import("bpy")?
                .getattr("data")?
                .getattr("scenes")?
                .call_method1("get", (baseline.as_str(),))?,
        )?;
        let mut inner = TempOverride::try_new(access, &inner_overrides)?;
        assert_eq!(scene_name(py)?, baseline);

        let Err(error) = outer.close(access) else {
            panic!("outer close must reject while inner override is active");
        };
        assert!(
            matches!(&error, BlError::ValueError(message) if message.contains("LIFO")),
            "expected LIFO error, got: {error:?}"
        );
        assert_eq!(scene_name(py)?, baseline);

        inner.close(access)?;
        assert_eq!(scene_name(py)?, "blr_temp_override_outer");
        outer.close(access)?;
        assert_eq!(scene_name(py)?, baseline);

        scenes.call_method1("remove", (&outer_scene,))?;
        Ok(())
    })
}

#[test]
#[ignore = "requires a live bpy runtime; run with `--ignored` inside the Blender 5.3.0 container"]
fn out_of_order_drop_defers_scene_restoration_until_inner_close() -> BlResult<()> {
    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py)?;
        let access = session.access(py)?;
        let scenes = py.import("bpy")?.getattr("data")?.getattr("scenes")?;
        let baseline = scene_name(py)?;
        let outer_scene = scenes.call_method1("new", ("blr_temp_override_deferred",))?;

        let outer_overrides = PyDict::new(py);
        outer_overrides.set_item("scene", &outer_scene)?;
        let outer = TempOverride::try_new(access, &outer_overrides)?;
        let inner_overrides = PyDict::new(py);
        inner_overrides.set_item("scene", scenes.call_method1("get", (baseline.as_str(),))?)?;
        TempOverride::with(access, &inner_overrides, |_| {
            drop(outer);
            assert_eq!(scene_name(py)?, baseline);
            Ok(())
        })?;
        assert_eq!(scene_name(py)?, baseline);
        scenes.call_method1("remove", (&outer_scene,))?;
        Ok(())
    })
}

#[test]
#[ignore = "requires a live bpy runtime; run with `--ignored` inside the Blender 5.3.0 container"]
#[expect(
    clippy::too_many_lines,
    reason = "the live regression keeps proxy injection, failed exit, access rejection, and restoration in order"
)]
#[allow(
    clippy::float_cmp,
    reason = "the location is read back unmodified; Clippy 1.92 lints float arrays inside assert_eq! and 1.99+ does not"
)]
fn retained_access_rejects_calls_after_override_exit_failure() -> BlResult<()> {
    use blr::domain::{OperatorArguments, OperatorId, OperatorRequest};
    use blr::runtime::{BlenderOperatorExecutor, OperatorExecutionError, OperatorExecutor};
    use blr::types::objects::ObjectExt;

    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py)?;
        let _project = BlendProject::empty(&session)?;
        let access = session.access(py)?;
        let bpy = py.import("bpy")?;
        let original_context = bpy.getattr("context")?;
        let kwargs = PyDict::new(py);
        kwargs.set_item("location", [1.0, 2.0, 3.0])?;
        bpy.getattr("ops")?
            .getattr("object")?
            .getattr("empty_add")?
            .call((), Some(&kwargs))?;
        let raw_object = original_context.getattr("object")?;
        raw_object.setattr("name", "BLR_override_exit_guard")?;
        let object = Object::from_name(access, "BLR_override_exit_guard")?;
        let initial_location = raw_object.getattr("location")?.extract::<[f32; 3]>()?;
        let code = CString::new(
            r"
import bpy
class _BlrFailingOverrideProxy:
    def __init__(self, context):
        self._context = context
        self.enter_calls = 0
        self.exit_calls = 0
    def __getattr__(self, name):
        return getattr(self._context, name)
    def temp_override(self, *args, **kwargs):
        self.enter_calls += 1
        manager = self._context.temp_override(*args, **kwargs)
        proxy = self
        class _Manager:
            def __enter__(self):
                return manager.__enter__()
            def __exit__(self, *exc):
                proxy.exit_calls += 1
                manager.__exit__(*exc)
                raise RuntimeError('injected override exit failure')
        return _Manager()
bpy.context = _BlrFailingOverrideProxy(bpy.context)
",
        )
        .expect("Python fixture must not contain NUL");
        py.run(code.as_c_str(), None, None)?;
        let proxy = bpy.getattr("context")?;
        let initial_scene = proxy.getattr("scene")?;
        let result = session.with_python(|access| {
            let overrides = PyDict::new(access.raw_python());
            let follow_up_overrides = PyDict::new(access.raw_python());
            let mut guard = TempOverride::try_new(access, &overrides)?;
            let exit_error = guard.close(access).expect_err("override exit error");
            assert!(
                exit_error
                    .to_string()
                    .contains("injected override exit failure"),
                "unexpected override exit error: {exit_error}"
            );

            let object_type = object.object_type(access);
            assert!(
                matches!(&object_type, Err(BlError::DependencyError(_))),
                "object_type after failed cleanup: {object_type:?}"
            );
            let translation = object.translate(access, [4.0, 5.0, 6.0]);
            assert!(
                matches!(&translation, Err(BlError::DependencyError(_))),
                "translate after failed cleanup: {translation:?}"
            );
            let request = OperatorRequest::new(
                OperatorId::new("test", "operation"),
                OperatorArguments::new(),
            );
            let mut executor = BlenderOperatorExecutor::new(access);
            let operator_result = OperatorExecutor::execute(&mut executor, &request);
            assert!(
                matches!(&operator_result, Err(OperatorExecutionError::Adapter(_))),
                "operator after failed cleanup: {operator_result:?}"
            );
            let follow_up_result = TempOverride::try_new(access, &follow_up_overrides);
            assert!(
                matches!(&follow_up_result, Err(BlError::DependencyError(_))),
                "override after failed cleanup: {follow_up_result:?}"
            );
            Ok(())
        });

        assert!(
            matches!(&result, Err(BlError::DependencyError(_))),
            "session invalidation after cleanup: {result:?}"
        );
        assert_eq!(proxy.getattr("enter_calls")?.extract::<usize>()?, 1);
        assert_eq!(proxy.getattr("exit_calls")?.extract::<usize>()?, 1);
        assert!(
            proxy.getattr("scene")?.is(&initial_scene),
            "failed override exit must restore scene identity"
        );
        assert_eq!(
            raw_object.getattr("location")?.extract::<[f32; 3]>()?,
            initial_location,
            "failed override exit must leave object location unchanged"
        );
        bpy.setattr("context", original_context)?;
        Ok(())
    })
}
