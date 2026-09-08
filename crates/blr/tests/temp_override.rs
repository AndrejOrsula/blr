//! Live Blender regressions for temporary context override ordering.
use blr::{BlError, BlResult, BlenderSession, TempOverride};
use pyo3::{prelude::*, types::PyDict};

fn scene_name(py: Python<'_>) -> BlResult<String> {
    Ok(py
        .import("bpy")?
        .getattr("context")?
        .getattr("scene")?
        .getattr("name")?
        .extract()?)
}

#[test]
#[ignore = "requires a live bpy runtime; run with `--ignored` inside the Blender 5.2 container"]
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
        let mut outer = TempOverride::new(access, &outer_overrides)?;
        assert_eq!(scene_name(py)?, "blr_temp_override_outer");

        let inner_overrides = PyDict::new(py);
        inner_overrides.set_item(
            "scene",
            py.import("bpy")?
                .getattr("data")?
                .getattr("scenes")?
                .call_method1("get", (baseline.as_str(),))?,
        )?;
        let mut inner = TempOverride::new(access, &inner_overrides)?;
        assert_eq!(scene_name(py)?, baseline);

        let error = match outer.close(access) {
            Err(error) => error,
            Ok(()) => panic!("outer close must reject while inner override is active"),
        };
        assert!(matches!(error, BlError::ValueError(message) if message.contains("LIFO")));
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
#[ignore = "requires a live bpy runtime; run with `--ignored` inside the Blender 5.2 container"]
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
        let outer = TempOverride::new(access, &outer_overrides)?;
        let inner_overrides = PyDict::new(py);
        inner_overrides.set_item("scene", scenes.call_method1("get", (baseline.as_str(),))?)?;
        let mut inner = TempOverride::new(access, &inner_overrides)?;
        drop(outer);
        assert_eq!(scene_name(py)?, baseline);

        inner.close(access)?;
        assert_eq!(scene_name(py)?, baseline);
        scenes.call_method1("remove", (&outer_scene,))?;
        Ok(())
    })
}
