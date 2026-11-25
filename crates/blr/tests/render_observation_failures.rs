//! Native Blender failure-path coverage for E08 render observations.
//!
//! Run each ignored case in its own Blender process. Failures are injected at Python boundaries
//! used by the real render dispatch and RNA property setters, so assertions cover Rust cleanup
//! behavior rather than Blender handler logging.

use blr::observation::{ObservationPasses, RenderObservationOptions};
use blr::prelude::{
    BlError, BlendProject, BlenderSession, Object, PrimitiveUvs, PyObjectBase, bpy,
};
use blr::pyo3::intern;
use blr::pyo3::prelude::{Bound, PyAny, PyAnyMethods, PyModule, PyResult, Python};
use blr::raw::blr_sys::bpy::types::{SceneMethods, ViewLayerMethods};
use blr::types::{Scene, ViewLayer};
use blr::{SceneExt, ViewLayerExt, ViewLayerPasses};
use std::collections::HashSet;
use std::f64::consts::FRAC_PI_2;
use std::io::ErrorKind;

struct Fixture<'py> {
    session: BlenderSession,
    scene: Scene,
    layer: ViewLayer,
    render: Bound<'py, PyAny>,
    group: usize,
    groups: HashSet<usize>,
    passes: [bool; 3],
    filepath: String,
}

fn pointer(value: &Bound<'_, PyAny>) -> PyResult<usize> {
    value
        .call_method0(intern!(value.py(), "as_pointer"))?
        .extract()
}

fn groups(py: Python<'_>) -> PyResult<HashSet<usize>> {
    py.import(intern!(py, "bpy"))?
        .getattr(intern!(py, "data"))?
        .getattr(intern!(py, "node_groups"))?
        .try_iter()?
        .map(|group| pointer(&group?))
        .collect()
}

fn fixture(py: Python<'_>) -> PyResult<Fixture<'_>> {
    use blr::ObjectExt;
    let session = BlenderSession::from_attached(py).expect("attached session");
    let access = session.access(py).expect("session access");
    let _project = BlendProject::empty(&session).expect("factory reset");
    let scene = bpy::context::scene(py)?.expect("current scene");
    scene
        .set_render_engine(access, "CYCLES")
        .expect("Cycles engine");
    let render = scene.bind(py).getattr(intern!(py, "render"))?;
    let filepath = "//e08-failure-sentinel".to_owned();
    render.setattr(intern!(py, "filepath"), &filepath)?;
    render.setattr(intern!(py, "use_compositing"), false)?;
    render.setattr(intern!(py, "resolution_x"), 24)?;
    render.setattr(intern!(py, "resolution_y"), 16)?;
    render.setattr(intern!(py, "resolution_percentage"), 100)?;
    let cycles = scene.bind(py).getattr(intern!(py, "cycles"))?;
    cycles.setattr(intern!(py, "device"), "CPU")?;
    cycles.setattr(intern!(py, "samples"), 1)?;

    let group = py
        .import(intern!(py, "bpy"))?
        .getattr(intern!(py, "data"))?
        .getattr(intern!(py, "node_groups"))?
        .call_method1(
            intern!(py, "new"),
            ("E08 failure sentinel", "CompositorNodeTree"),
        )?;
    scene
        .bind(py)
        .setattr(intern!(py, "compositing_node_group"), &group)?;
    let group = pointer(&group)?;
    let layer = bpy::context::view_layer(py)?.expect("current view layer");
    layer
        .set_observation_passes(
            access,
            ViewLayerPasses {
                depth: true,
                normal: false,
                object_index: true,
            },
        )
        .expect("sentinel passes");
    let passes = [
        layer.use_pass_z(py).expect("depth flag"),
        layer.use_pass_normal(py).expect("normal flag"),
        layer.use_pass_object_index(py).expect("index flag"),
    ];
    let camera =
        Object::try_new_camera(access, [0.0, -6.0, 0.0], [FRAC_PI_2, 0.0, 0.0]).expect("camera");
    scene.set_camera(py, Some(camera)).expect("active camera");
    Ok(Fixture {
        session,
        scene,
        layer,
        render,
        group,
        groups: groups(py)?,
        passes,
        filepath,
    })
}

fn assert_restored(py: Python<'_>, f: &Fixture<'_>) -> PyResult<()> {
    assert_eq!(
        pointer(
            &f.scene
                .bind(py)
                .getattr(intern!(py, "compositing_node_group"))?
        )?,
        f.group,
        "render failure must restore the original compositing node group"
    );
    assert_eq!(
        [
            f.layer.use_pass_z(py).expect("depth"),
            f.layer.use_pass_normal(py).expect("normal"),
            f.layer.use_pass_object_index(py).expect("index"),
        ],
        f.passes,
        "render failure must restore the original observation pass flags"
    );
    assert!(
        !f.render
            .getattr(intern!(py, "use_compositing"))?
            .extract::<bool>()?,
        "render failure must restore compositing to its disabled state"
    );
    assert_eq!(
        f.render
            .getattr(intern!(py, "filepath"))?
            .extract::<String>()?,
        f.filepath,
        "render failure must restore the original render filepath"
    );
    assert_eq!(
        groups(py)?,
        f.groups,
        "render failure must remove its owned node group and preserve existing groups"
    );
    Ok(())
}

fn install_render_error(
    py: Python<'_>,
) -> PyResult<(Bound<'_, PyModule>, Bound<'_, PyAny>, Bound<'_, PyModule>)> {
    let bpy = py.import(intern!(py, "bpy"))?;
    let original_ops = bpy.getattr(intern!(py, "ops"))?;
    let module = PyModule::from_code(
        py,
        c"import types\ncalls = []\ndef injected(**kwargs):\n    calls.append(dict(kwargs))\n    raise RuntimeError('E08 injected render dispatch failure')\nops = types.SimpleNamespace(render=types.SimpleNamespace(render=injected))\n",
        c"blr_e08_render_failure.py", c"blr_e08_render_failure",
    )?;
    bpy.setattr(intern!(py, "ops"), module.getattr(intern!(py, "ops"))?)?;
    Ok((bpy, original_ops, module))
}

fn has_python_error(error: &BlError, text: &str) -> bool {
    match error {
        BlError::PyError(error) => error.to_string().contains(text),
        BlError::PrimaryAndCleanup { primary, cleanup } => {
            has_python_error(primary, text) || has_python_error(cleanup, text)
        }
        BlError::PartialMutation { source, .. } => has_python_error(source, text),
        BlError::BuilderUninitializedFieldError(_)
        | BlError::DependencyError(_)
        | BlError::IoError(_)
        | BlError::TypeError(_)
        | BlError::ResourceClosed { .. }
        | BlError::WrongOwner { .. }
        | BlError::StaleDocument { .. }
        | BlError::PrimaryAndValidation { .. }
        | BlError::OperatorOutcome(_)
        | BlError::OperatorAdapter(_)
        | BlError::ValueError(_)
        | _ => false,
    }
}

#[test]
#[ignore = "requires Blender 5.3.0; run in an isolated native test process"]
fn render_dispatch_failure_restores_exact_state_and_removes_owned_group() {
    Python::initialize();
    Python::attach(|py| {
        let f = fixture(py).expect("fixture");
        let (bpy, original_ops, module) = install_render_error(py).expect("render injection");
        let access = f.session.access(py).expect("session access");
        let error = f
            .scene
            .render_observation(access, &RenderObservationOptions::default())
            .expect_err("render dispatch must fail");
        bpy.setattr(intern!(py, "ops"), original_ops)
            .expect("restore ops namespace");
        assert!(
            has_python_error(&error, "E08 injected render dispatch failure"),
            "{error:?}"
        );
        assert_eq!(
            module
                .getattr(intern!(py, "calls"))
                .expect("calls")
                .len()
                .expect("count"),
            1
        );
        assert_restored(py, &f).expect("cleanup restores all state and removes temporary group");
    });
}

#[test]
#[ignore = "requires Blender 5.3.0; run in an isolated native test process"]
fn render_and_restore_failure_are_paired_and_safe_entry_is_invalidated() {
    Python::initialize();
    Python::attach(|py| -> PyResult<()> {
        let f = fixture(py).expect("fixture");
        let (bpy, original_ops, render_module) = install_render_error(py).expect("render injection");
        let render_type = f.render.get_type();
        let original_setattr = render_type.getattr(intern!(py, "__setattr__")).expect("RNA setter");
        let setter = PyModule::from_code(
            py,
            c"calls = []\ndef injected(self, name, value):\n    if name == 'use_compositing' and value is False:\n        calls.append(name)\n        raise RuntimeError('E08 injected compositing restore failure')\n    return original(self, name, value)\n",
            c"blr_e08_setter_failure.py", c"blr_e08_setter_failure",
        ).expect("setter injection");
        setter.setattr(intern!(py, "original"), &original_setattr).expect("retain setter");
        render_type.setattr(intern!(py, "__setattr__"), setter.getattr(intern!(py, "injected")).expect("injected setter"))
            .expect("install RNA setter");
        let access = f.session.access(py).expect("session access");
        let error = f.scene.render_observation(access, &RenderObservationOptions::default())
            .expect_err("both dispatch and cleanup must fail");
        render_type.setattr(intern!(py, "__setattr__"), original_setattr).expect("restore RNA setter");
        bpy.setattr(intern!(py, "ops"), original_ops)
            .expect("restore ops namespace");

        match &error {
            BlError::PrimaryAndCleanup { primary, cleanup } => {
                assert!(has_python_error(primary, "E08 injected render dispatch failure"), "{primary:?}");
                assert!(has_python_error(cleanup, "E08 injected compositing restore failure"), "{cleanup:?}");
            }
            other => panic!("expected paired errors, got {other:?}"),
        }
        assert_eq!(render_module.getattr(intern!(py, "calls")).expect("calls").len().expect("count"), 1);
        assert_eq!(
            setter.getattr(intern!(py, "calls")).expect("restore calls")
                .extract::<Vec<String>>().expect("restore call names"),
            ["use_compositing"],
            "cleanup must not retry failed restoration",
        );
        assert!(f.session.access(py).is_err(), "safe entry must be invalidated");

        assert_eq!(pointer(&f.scene.bind(py).getattr(intern!(py, "compositing_node_group"))?)?, f.group);
        assert_eq!(groups(py)?, f.groups);
        assert_eq!([
            f.layer.use_pass_z(py).expect("depth"),
            f.layer.use_pass_normal(py).expect("normal"),
            f.layer.use_pass_object_index(py).expect("index"),
        ], f.passes);
        assert!(
            f.render
                .getattr(intern!(py, "use_compositing"))?
                .extract::<bool>()?,
            "failed restoration must preserve the enabled compositing state"
        );
        assert_eq!(f.render.getattr(intern!(py, "filepath"))?.extract::<String>()?, f.filepath);
        Ok(())
    }).expect("paired failure assertions");
}

#[test]
#[ignore = "requires Blender 5.3.0; run in an isolated native test process"]
fn finished_render_without_exr_is_an_io_error_and_restores_state() {
    Python::initialize();
    Python::attach(|py| {
        let f = fixture(py).expect("fixture");
        let bpy = py.import(intern!(py, "bpy")).expect("bpy");
        let original_ops = bpy
            .getattr(intern!(py, "ops"))
            .expect("original ops namespace");
        let module = PyModule::from_code(
            py,
            c"import types\ncalls = []\ndef finished(**kwargs):\n    calls.append(dict(kwargs))\n    return {'FINISHED'}\nops = types.SimpleNamespace(render=types.SimpleNamespace(render=finished))\n",
            c"blr_e08_missing_output.py",
            c"blr_e08_missing_output",
        )
        .expect("successful dispatch shim");
        bpy.setattr(
            intern!(py, "ops"),
            module
                .getattr(intern!(py, "ops"))
                .expect("fake ops namespace"),
        )
        .expect("install no-output render");
        let access = f.session.access(py).expect("session access");
        let error = f
            .scene
            .render_observation(access, &RenderObservationOptions::default())
            .expect_err("missing EXR must not produce an empty success");
        bpy.setattr(intern!(py, "ops"), original_ops)
            .expect("restore ops namespace");

        assert!(
            matches!(&error, BlError::IoError(error) if error.kind() == ErrorKind::NotFound),
            "expected missing output path error, got {error:?}"
        );
        assert_eq!(
            module
                .getattr(intern!(py, "calls"))
                .expect("dispatch calls")
                .len()
                .expect("dispatch count"),
            1,
        );
        assert_restored(py, &f).expect("missing-output cleanup restores exact scene state");
        assert!(
            f.session.access(py).is_ok(),
            "safe session entry must remain usable"
        );
    });
}

#[test]
#[ignore = "requires Blender 5.3.0; run in an isolated native test process"]
fn object_index_change_during_render_rejects_observation_and_restores_state() {
    Python::initialize();
    Python::attach(|py| {
        let f = fixture(py).expect("fixture");
        let bpy = py.import(intern!(py, "bpy")).expect("bpy");
        let original_ops = bpy
            .getattr(intern!(py, "ops"))
            .expect("original ops namespace");
        let original_render = original_ops
            .getattr(intern!(py, "render"))
            .expect("render operators")
            .getattr(intern!(py, "render"))
            .expect("render operator");
        let camera = f
            .scene
            .bind(py)
            .getattr(intern!(py, "camera"))
            .expect("camera");
        let initial_index = camera
            .getattr(intern!(py, "pass_index"))
            .expect("initial pass index")
            .extract::<i32>()
            .expect("pass index value");
        let module = PyModule::from_code(
            py,
            c"import types\ncalls = []\ndef injected(**kwargs):\n    calls.append(dict(kwargs))\n    result = original_render(**kwargs)\n    scene.camera.pass_index += 1\n    return result\nops = types.SimpleNamespace(render=types.SimpleNamespace(render=injected))\n",
            c"blr_e08_object_index_change.py",
            c"blr_e08_object_index_change",
        )
        .expect("render mutation shim");
        module
            .setattr(intern!(py, "original_render"), original_render)
            .expect("retain original operator");
        module
            .setattr(intern!(py, "scene"), f.scene.bind(py))
            .expect("retain scene");
        bpy.setattr(
            intern!(py, "ops"),
            module
                .getattr(intern!(py, "ops"))
                .expect("injected ops namespace"),
        )
        .expect("install render mutation shim");

        let access = f.session.access(py).expect("session access");
        let options = RenderObservationOptions {
            passes: ObservationPasses {
                object_index: true,
                ..ObservationPasses::default()
            },
            ..RenderObservationOptions::default()
        };
        let error = f
            .scene
            .render_observation(access, &options)
            .expect_err("changed object mapping must reject the captured pixels");
        bpy.setattr(intern!(py, "ops"), original_ops)
            .expect("restore ops namespace");

        assert!(
            matches!(&error, BlError::ValueError(message) if message.contains("scene object membership or pass_index changed")),
            "unexpected error: {error:?}"
        );
        assert_eq!(
            module
                .getattr(intern!(py, "calls"))
                .expect("dispatch calls")
                .len()
                .expect("dispatch count"),
            1,
        );
        assert_eq!(
            camera
                .getattr(intern!(py, "pass_index"))
                .expect("changed pass index")
                .extract::<i32>()
                .expect("pass index value"),
            initial_index + 1,
            "the injected caller mutation is preserved",
        );
        assert_restored(py, &f).expect("capture cleanup restores its own state");
        assert!(
            f.session.access(py).is_ok(),
            "safe session entry must remain usable after a valid cleanup",
        );
    });
}

#[test]
#[ignore = "requires Blender 5.3.0; run in an isolated native test process"]
fn pixel_budget_preflight_preserves_held_evaluated_mesh() {
    use blr::{MeshGeometryExt, ObjectExt, ObjectPrimitivesExt};
    Python::initialize();
    Python::attach(|py| {
        let f = fixture(py).expect("fixture");
        let access = f.session.access(py).expect("session access");
        f.render
            .setattr(intern!(py, "resolution_x"), 48)
            .expect("set width");
        f.render
            .setattr(intern!(py, "resolution_y"), 32)
            .expect("set height");
        let cube = Object::try_new_mesh_primitive_cube(
            access,
            1.0,
            PrimitiveUvs::Generate,
            [0.0; 3],
            [0.0; 3],
            [1.0; 3],
        )
        .expect("cube");
        let depsgraph = bpy::evaluated_depsgraph_get(py).expect("depsgraph");
        let held = cube
            .evaluated_mesh(access, &depsgraph)
            .expect("held evaluated mesh");
        let before = held.positions(access).expect("initial positions");
        assert!(
            !before.is_empty(),
            "the held evaluated cube must expose positions before the failure"
        );

        let error = f
            .scene
            .render_observation(
                access,
                &RenderObservationOptions {
                    max_pixels: 1,
                    ..RenderObservationOptions::default()
                },
            )
            .expect_err("the 48x32 request exceeds the one-pixel budget");
        assert!(
            matches!(&error, BlError::ValueError(message) if message.contains("1536 pixels, limit is 1")),
            "unexpected error: {error:?}"
        );
        assert_eq!(
            held.positions(access)
                .expect("preflight must preserve the held evaluated mesh"),
            before,
        );
    });
}
