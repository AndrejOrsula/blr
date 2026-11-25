//! Native parity check for the browser scene bridge: runs the bridge recipes in a real Blender
//! process and checks their scene output against the Python reference and repeated runs.

use blr::raw::pyo3::exceptions::{PyAssertionError, PyImportError};
use blr::raw::pyo3::prelude::{Bound, PyAny, PyResult, Python};
use blr::raw::pyo3::types::{PyAnyMethods, PyDict, PyDictMethods};
use blr::{BlError, BlResult};
use serde_json::Value;
use std::ffi::CString;
use std::{array, env};

const POSITION_TOLERANCE: f64 = 1.0e-5;
const COLOR_TOLERANCE: f64 = 1.0e-7;

fn main() -> BlResult<()> {
    let argument = env::args().nth(1);
    let cleanup_failure_only = argument.as_deref() == Some("--gui-cleanup-failure-only");
    let rust_load_only = argument.as_deref() == Some("--rust-load-reentrant-only");
    let shared_headless_only = argument.as_deref() == Some("--shared-headless-cleanup-only");
    let size = if cleanup_failure_only || rust_load_only || shared_headless_only {
        1.0
    } else {
        argument
            .unwrap_or_else(|| "1.0".to_owned())
            .parse::<f64>()
            .map_err(|error| BlError::ValueError(format!("invalid size: {error}")))?
    };

    // SAFETY: this example makes one serialized registration call before Python initialization.
    let registration = unsafe { blr_browser_scene_bridge::blr_browser_probe_register() };
    if registration != 0 {
        return Err(BlError::DependencyError(format!(
            "built-in module registration failed with status {registration}"
        )));
    }

    Python::initialize();
    Python::attach(|py| {
        run_registered_probe(
            py,
            size,
            cleanup_failure_only,
            rust_load_only,
            shared_headless_only,
        )
    })
    .map_err(Into::into)
}

#[expect(
    clippy::too_many_lines,
    reason = "one live probe runs every registered-module scenario in a fixed order"
)]
fn run_registered_probe(
    py: Python<'_>,
    size: f64,
    cleanup_failure_only: bool,
    rust_load_only: bool,
    shared_headless_only: bool,
) -> PyResult<()> {
    let bpy = py.import("bpy")?;
    let version = bpy
        .getattr("app")?
        .getattr("version")?
        .extract::<(u32, u32, u32)>()?;
    if version != (5, 3, 0) {
        return Err(PyImportError::new_err(format!(
            "qualified native launcher requires Blender 5.3.0; found {version:?}"
        )));
    }

    let module = py.import("_blr_browser_probe")?;
    let origin = module
        .getattr("__spec__")?
        .getattr("origin")?
        .extract::<String>()?;
    if origin != "built-in" {
        return Err(PyImportError::new_err(format!(
            "expected the registered built-in probe module; found origin {origin:?}"
        )));
    }
    println!("BLR_BROWSER_MODULE_ORIGIN {origin}");
    if shared_headless_only {
        exercise_shared_headless_cleanup(py, &module)?;
        println!(
            "BLR_PYTHON_SCENE_BRIDGE_SHARED_HEADLESS baseline-object=preserved retained-id=reported cleanup=uncertain"
        );
        return Ok(());
    }
    if rust_load_only {
        exercise_rust_operator_document_load(py, &module).map_err(|error| {
            PyAssertionError::new_err(format!(
                "Rust operator document-load regression failed: {error}"
            ))
        })?;
        println!(
            "BLR_GUI_SCENE_BRIDGE_RUST_LOAD operator-callback=invalidation-detected stale-cleanup=skipped loaded-user-object=preserved"
        );
        return Ok(());
    }
    if cleanup_failure_only {
        let expected_context = install_context_fixture(py)?;
        ensure_gui_cleanup_failure_is_typed_and_poisoning(py, &module, &expected_context)?;
        println!(
            "BLR_GUI_SCENE_BRIDGE_CLEANUP_FAILURE paired-diagnostic=preserved typed=uncertain poisoned=blocked baseline=restored"
        );
        return Ok(());
    }
    let before = inventory(py)?;
    let result = call_probe(&module, size)?;
    if result != (size, 8, 12, 12) {
        return Err(PyAssertionError::new_err(format!(
            "cube probe returned {result:?}, expected {:?}",
            (size, 8, 12, 12)
        )));
    }
    ensure_inventory_unchanged(py, &before)?;

    let before_invalid = inventory(py)?;
    if module.getattr("run_cube_probe")?.call1((0.0,)).is_ok() {
        return Err(PyAssertionError::new_err(
            "cube probe accepted an out-of-range size",
        ));
    }
    ensure_inventory_unchanged(py, &before_invalid)?;

    let before_repeat = inventory(py)?;
    let repeated = call_probe(&module, size)?;
    if repeated != result {
        return Err(PyAssertionError::new_err(format!(
            "repeated cube probe returned {repeated:?}, expected {result:?}"
        )));
    }
    ensure_inventory_unchanged(py, &before_repeat)?;

    let context_before_scene = install_context_fixture(py)?;

    let scene = r#"{"schema":"blr-scene-commands-v1","objects":[
      {"kind":"cube","name":"box","location":[2,0,0],"color":[0.2,0.4,0.8,1]},
      {"kind":"cube","name":"mirrored","location":[2,0,0],"scale":[-1,1,1]},
      {"kind":"uv_sphere","name":"ball","segments":8,"ring_count":4},
      {"kind":"cylinder","name":"tube","segments":8},
      {"kind":"cone","name":"tip","segments":8},
      {"kind":"torus","name":"ring","major_segments":8,"minor_segments":6},
      {"kind":"plane","name":"ground"}]}
    "#;
    let before_scene = inventory(py)?;
    let scene_output = module
        .getattr("run_scene")?
        .call1((scene,))?
        .extract::<String>()?;
    let parsed: Value = serde_json::from_str(&scene_output).map_err(|error| {
        PyAssertionError::new_err(format!("run_scene returned invalid JSON: {error}"))
    })?;
    if parsed["schema"] != "blr-scene-v1" {
        return Err(PyAssertionError::new_err(
            "run_scene returned wrong schema or object count",
        ));
    }
    let Some(objects) = parsed["objects"]
        .as_array()
        .filter(|objects| objects.len() == 7)
    else {
        return Err(PyAssertionError::new_err(
            "run_scene returned wrong schema or object count",
        ));
    };
    for object in objects {
        let positions = object["positions"]
            .as_array()
            .ok_or_else(|| PyAssertionError::new_err("missing positions"))?;
        let triangles = object["triangles"]
            .as_array()
            .ok_or_else(|| PyAssertionError::new_err("missing triangles"))?;
        if positions.is_empty() || triangles.is_empty() {
            return Err(PyAssertionError::new_err(
                "scene output must contain actual mesh geometry",
            ));
        }
        for triangle in triangles {
            for index in triangle
                .as_array()
                .ok_or_else(|| PyAssertionError::new_err("malformed triangle"))?
            {
                if index
                    .as_u64()
                    .and_then(|i| usize::try_from(i).ok())
                    .is_none_or(|i| i >= positions.len())
                {
                    return Err(PyAssertionError::new_err(
                        "triangle index outside position array",
                    ));
                }
            }
        }
    }
    ensure_translated_cube(&parsed["objects"][0])?;
    if parsed["objects"][0]["color"] != serde_json::json!([0.2, 0.4, 0.8, 1.0]) {
        return Err(PyAssertionError::new_err(
            "scene color metadata did not round-trip",
        ));
    }
    ensure_outward_winding(&parsed["objects"][0])?;
    ensure_outward_winding(&parsed["objects"][1])?;
    if parsed["objects"][4]["positions"].as_array().map(Vec::len) != Some(9)
        || parsed["objects"][4]["triangles"].as_array().map(Vec::len) != Some(14)
    {
        return Err(PyAssertionError::new_err(
            "zero-tip cone did not produce its expected n+1 vertices and 2n-2 triangles",
        ));
    }
    ensure_inventory_unchanged(py, &before_scene)?;
    ensure_context_unchanged(py, &context_before_scene)?;

    for invalid in [
        r#"{"schema":"blr-scene-commands-v1","objects":[{"kind":"cube","name":"x","unknown":1}]}"#,
        r#"{"schema":"blr-scene-commands-v1","objects":[{"kind":"cube","name":"x","name":"y"}]}"#,
        r#"{"schema":"blr-scene-commands-v1","objects":[{"kind":"cube","name":"x","size":0}]}"#,
        r#"{"schema":"blr-scene-commands-v1","objects":[{"kind":"torus","name":"far","major_radius":1000,"minor_radius":999,"scale":[1000,1000,1000]}]}"#,
    ] {
        let before_invalid = inventory(py)?;
        if module.getattr("run_scene")?.call1((invalid,)).is_ok() {
            return Err(PyAssertionError::new_err(
                "run_scene accepted malformed or out-of-bounds input",
            ));
        }
        ensure_inventory_unchanged(py, &before_invalid)?;
        ensure_context_unchanged(py, &context_before_scene)?;
    }
    let tiny_feature = r#"{"schema":"blr-scene-commands-v1","objects":[{"kind":"cube","name":"first"},{"kind":"cube","name":"collapsed","scale":[1e-50,1,1]}]}"#;
    let before_tiny_feature = inventory(py)?;
    if module.getattr("run_scene")?.call1((tiny_feature,)).is_ok() {
        return Err(PyAssertionError::new_err(
            "run_scene accepted a primitive feature below 0.0001 world units",
        ));
    }
    ensure_inventory_unchanged(py, &before_tiny_feature)?;
    ensure_context_unchanged(py, &context_before_scene)?;
    let too_many = serde_json::json!({
        "schema": "blr-scene-commands-v1",
        "objects": (0..65).map(|i| serde_json::json!({"kind":"cube","name":format!("cube-{i}")})).collect::<Vec<_>>()
    }).to_string();
    let before_too_many = inventory(py)?;
    if module.getattr("run_scene")?.call1((too_many,)).is_ok() {
        return Err(PyAssertionError::new_err(
            "run_scene accepted more than 64 objects",
        ));
    }
    ensure_inventory_unchanged(py, &before_too_many)?;
    ensure_context_unchanged(py, &context_before_scene)?;
    let oversized = format!("{} ", " ".repeat(262_144));
    let before_oversized = inventory(py)?;
    if module.getattr("run_scene")?.call1((oversized,)).is_ok() {
        return Err(PyAssertionError::new_err(
            "run_scene accepted command text over 256 KiB",
        ));
    }
    ensure_inventory_unchanged(py, &before_oversized)?;
    ensure_context_unchanged(py, &context_before_scene)?;
    let empty = r#"{"schema":"blr-scene-commands-v1","objects":[]}"#;
    let empty_result: Value = serde_json::from_str(
        &module
            .getattr("run_scene")?
            .call1((empty,))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!("empty scene returned invalid JSON: {error}"))
    })?;
    if empty_result["schema"] != "blr-scene-v1"
        || empty_result["objects"].as_array().map(Vec::len) != Some(0)
    {
        return Err(PyAssertionError::new_err(
            "empty scene did not return an empty v1 result",
        ));
    }
    ensure_context_unchanged(py, &context_before_scene)?;
    let before_repeated_scene = inventory(py)?;
    let repeated_scene = module
        .getattr("run_scene")?
        .call1((scene,))?
        .extract::<String>()?;
    let repeated_scene: Value = serde_json::from_str(&repeated_scene).map_err(|error| {
        PyAssertionError::new_err(format!("repeat returned invalid JSON: {error}"))
    })?;
    ensure_scene_equivalent(&parsed, &repeated_scene)?;
    ensure_inventory_unchanged(py, &before_repeated_scene)?;
    ensure_context_unchanged(py, &context_before_scene)?;

    exercise_gui_normalized_primitives(py, &module, &context_before_scene)?;
    exercise_gui_scene_lease(py, &module, &context_before_scene)?;
    exercise_python_scene_authoring(py, &module, &context_before_scene)?;
    exercise_reentrant_document_load(py, &module)?;
    let context_before_scene = install_context_fixture(py)?;

    let before_gui_failure = inventory(py)?;
    let gui_failing_batch = r#"{"schema":"blr-scene-commands-v1","objects":[
      {"kind":"cube","name":"gui-created-before-injected-failure"},
      {"kind":"cube","name":"gui-injected-failure"}]}
    "#;
    ensure_injected_second_cube_failure(py, &module, "create_gui_scene", gui_failing_batch)?;
    ensure_inventory_unchanged(py, &before_gui_failure)?;
    ensure_context_unchanged(py, &context_before_scene)?;

    let before_injected_failure = inventory(py)?;
    let failing_batch = r#"{"schema":"blr-scene-commands-v1","objects":[
      {"kind":"cube","name":"created-before-injected-failure"},
      {"kind":"cube","name":"injected-failure"}]}
    "#;
    ensure_injected_second_cube_failure(py, &module, "run_scene", failing_batch)?;
    ensure_inventory_unchanged(py, &before_injected_failure)?;
    ensure_context_unchanged(py, &context_before_scene)?;
    println!("BLR_BROWSER_PROBE_NATIVE {result:?}");
    println!(
        "BLR_SCENE_BRIDGE_NATIVE objects=7 geometry=actual-world-snapshot mirrored-winding=preserved cleanup=baseline-preserved context=identity-restored"
    );
    println!(
        "BLR_SCENE_BRIDGE_INJECTED_FAILURE cleanup=baseline-preserved context=identity-restored"
    );
    println!(
        "BLR_GUI_SCENE_BRIDGE_REENTRANT_LOAD nested-call=rejected invalidation=nonblocking stale-lease=not-published recovery=passed"
    );
    Ok(())
}

fn exercise_rust_operator_document_load(py: Python<'_>, module: &Bound<'_, PyAny>) -> PyResult<()> {
    let setup = PyDict::new(py);
    setup.set_item("bpy", py.import("bpy")?)?;
    setup.set_item("_blr_bridge_module", module)?;
    let source = CString::new(concat!(
        "import os, tempfile\n",
        "from bpy.app.handlers import persistent\n",
        "_blr_rust_load_test_dir = tempfile.mkdtemp(prefix='blr-rust-load-')\n",
        "_blr_rust_load_test_path = os.path.join(_blr_rust_load_test_dir, 'user.blend')\n",
        "_blr_rust_load_user_mesh = bpy.data.meshes.new('rust-load-user-mesh')\n",
        "_blr_rust_load_user = bpy.data.objects.new('rust-load-user-object', _blr_rust_load_user_mesh)\n",
        "bpy.context.collection.objects.link(_blr_rust_load_user)\n",
        "bpy.ops.wm.save_as_mainfile(filepath=_blr_rust_load_test_path)\n",
        "@persistent\n",
        "def _blr_rust_load_pre(*args):\n",
        "    _blr_bridge_module.invalidate_gui_scene()\n",
        "bpy.app.handlers.load_pre.append(_blr_rust_load_pre)\n",
    ))
    .expect("Rust document-load test source has no interior NUL");
    py.run(source.as_c_str(), Some(&setup), None)?;
    let lease: Value = serde_json::from_str(
        &module
            .getattr("create_gui_scene")?
            .call1((r#"{"schema":"blr-scene-commands-v1","objects":[]}"#,))?
            .extract::<String>()?,
    )
    .map_err(|error| PyAssertionError::new_err(format!("empty Rust lease was invalid: {error}")))?;
    setup.set_item("_blr_rust_load_old_bpy", py.import("bpy")?)?;
    let inject = CString::new(concat!(
        "import sys, types\n",
        "_blr_real_bpy = _blr_rust_load_old_bpy\n",
        "class _BlrRustLoadMeshOps:\n",
        "    def __getattr__(self, name):\n",
        "        operation = getattr(_blr_real_bpy.ops.mesh, name)\n",
        "        if name != 'primitive_cube_add':\n",
        "            return operation\n",
        "        def invoke(*args, **kwargs):\n",
        "            result = operation(*args, **kwargs)\n",
        "            _blr_real_bpy.ops.wm.open_mainfile(filepath=_blr_rust_load_test_path)\n",
        "            return result\n",
        "        return invoke\n",
        "class _BlrRustLoadOps:\n",
        "    def __getattr__(self, name):\n",
        "        if name == 'mesh':\n",
        "            return _BlrRustLoadMeshOps()\n",
        "        return getattr(_blr_real_bpy.ops, name)\n",
        "_blr_rust_load_proxy = types.ModuleType('bpy')\n",
        "_blr_rust_load_proxy.__getattr__ = lambda name: _BlrRustLoadOps() if name == 'ops' else getattr(_blr_real_bpy, name)\n",
        "sys.modules['bpy'] = _blr_rust_load_proxy\n",
    ))
    .expect("Rust load injection source has no interior NUL");
    py.run(inject.as_c_str(), Some(&setup), None)?;
    let command = r#"{"schema":"blr-scene-commands-v1","objects":[{"kind":"cube","name":"rust-load-staged"}]}"#;
    let creation = module.getattr("create_gui_scene")?.call1((command,));
    let failure = creation
        .as_ref()
        .err()
        .ok_or_else(|| PyAssertionError::new_err("Rust scene staged across a document load"))?;
    let runtime_uncertain = module.getattr("GuiRuntimeUncertainError")?;
    if !failure.is_instance(py, &runtime_uncertain)
        || !failure
            .to_string()
            .contains("document changed during Rust scene staging")
    {
        return Err(PyAssertionError::new_err(format!(
            "Rust document-load staging returned the wrong error: {failure}"
        )));
    }
    let cleanup = CString::new(concat!(
        "import sys, shutil\n",
        "sys.modules['bpy'] = _blr_rust_load_old_bpy\n",
        "_blr_rust_load_old_bpy.app.handlers.load_pre.remove(_blr_rust_load_pre)\n",
        "assert _blr_rust_load_old_bpy.data.objects.get('rust-load-user-object') is not None\n",
        "assert _blr_rust_load_old_bpy.data.objects.get('rust-load-staged') is None\n",
        "shutil.rmtree(_blr_rust_load_test_dir)\n",
    ))
    .expect("Rust document-load cleanup source has no interior NUL");
    py.run(cleanup.as_c_str(), Some(&setup), None)?;
    if lease["lease_token"].as_str().is_none() {
        return Err(PyAssertionError::new_err(
            "Rust empty-scene lease token missing",
        ));
    }
    Ok(())
}

fn exercise_shared_headless_cleanup(py: Python<'_>, module: &Bound<'_, PyAny>) -> PyResult<()> {
    let bpy = py.import("bpy")?;
    let data = bpy.getattr("data")?;
    let mesh = data
        .getattr("meshes")?
        .call_method1("new", ("headless-shared-original",))?;
    let object = data
        .getattr("objects")?
        .call_method1("new", ("headless-shared-sentinel", &mesh))?;
    bpy.getattr("context")?
        .getattr("collection")?
        .getattr("objects")?
        .call_method1("link", (&object,))?;
    let object_uid = object.getattr("session_uid")?.extract::<i64>()?;
    let source = concat!(
        "import bpy\n",
        "shared = bpy.data.meshes.new('headless-shared-created')\n",
        "shared.from_pydata([(0,0,0),(1,0,0),(0,1,0)], [], [(0,1,2)])\n",
        "bpy.data.objects['headless-shared-sentinel'].data = shared\n",
        "raise RuntimeError('headless shared failure')\n",
    );
    let execution = module.getattr("run_python_scene")?.call1((source,));
    let error = execution.err().ok_or_else(|| {
        PyAssertionError::new_err("headless Python failure unexpectedly cleaned shared data")
    })?;
    if !error
        .to_string()
        .contains("Python cleanup retained Blender IDs still referenced")
        || !error.to_string().contains("bpy.data.meshes#")
    {
        return Err(PyAssertionError::new_err(format!(
            "headless shared cleanup did not report retained data: {error}"
        )));
    }
    let current = data_object_by_name(py, "headless-shared-sentinel")?
        .ok_or_else(|| PyAssertionError::new_err("headless cleanup deleted baseline object"))?;
    if current.getattr("session_uid")?.extract::<i64>()? != object_uid
        || current
            .getattr("data")?
            .getattr("name")?
            .extract::<String>()?
            != "headless-shared-created"
        || current.getattr("data")?.getattr("vertices")?.len()? != 3
    {
        return Err(PyAssertionError::new_err(
            "headless cleanup changed baseline object identity or retained geometry",
        ));
    }
    Ok(())
}

fn exercise_reentrant_document_load(py: Python<'_>, module: &Bound<'_, PyAny>) -> PyResult<()> {
    let bpy = py.import("bpy")?;
    let setup = PyDict::new(py);
    setup.set_item("bpy", &bpy)?;
    setup.set_item("_blr_bridge_module", module)?;
    let setup_source = CString::new(concat!(
        "import os, tempfile\n",
        "from bpy.app.handlers import persistent\n",
        "_blr_bridge_test_dir = tempfile.mkdtemp(prefix='blr-reentrant-load-')\n",
        "_blr_bridge_test_path = os.path.join(_blr_bridge_test_dir, 'empty.blend')\n",
        "bpy.ops.wm.save_as_mainfile(filepath=_blr_bridge_test_path)\n",
        "@persistent\n",
        "def _blr_bridge_test_load_pre(*args):\n",
        "    _blr_bridge_module.invalidate_gui_scene()\n",
        "bpy.app.handlers.load_pre.append(_blr_bridge_test_load_pre)\n",
    ))
    .expect("test setup source has no interior NUL");
    py.run(setup_source.as_c_str(), Some(&setup), None)?;

    let first: Value = serde_json::from_str(
        &module
            .getattr("create_gui_scene")?
            .call1((r#"{"schema":"blr-scene-commands-v1","objects":[{"kind":"cube","name":"reentrant-old"}]}"#,))?
            .extract::<String>()?,
    )
    .map_err(|error| PyAssertionError::new_err(format!("reentrant fixture scene was invalid: {error}")))?;
    let old_token = first["lease_token"]
        .as_str()
        .ok_or_else(|| PyAssertionError::new_err("reentrant fixture lease token missing"))?;
    let source = format!(
        "import bpy, _blr_browser_probe\ntry:\n    _blr_browser_probe.create_gui_scene({:?})\nexcept RuntimeError as error:\n    assert 'already in progress' in str(error), str(error)\nelse:\n    raise AssertionError('nested GUI scene operation was not rejected')\nbpy.ops.wm.open_mainfile(filepath={:?})\n",
        r#"{"schema":"blr-scene-commands-v1","objects":[]}"#,
        setup
            .get_item("_blr_bridge_test_path")?
            .ok_or_else(|| PyAssertionError::new_err("document test path missing"))?
            .extract::<String>()?,
    );
    let result: Value = serde_json::from_str(
        &module
            .getattr("run_python_gui_scene")?
            .call1((source,))
            .map_err(|error| {
                PyAssertionError::new_err(format!("Python document-load call failed: {error}"))
            })?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!("document-load result was invalid: {error}"))
    })?;

    let teardown = CString::new(concat!(
        "bpy.app.handlers.load_pre.remove(_blr_bridge_test_load_pre)\n",
        "import shutil\n",
        "shutil.rmtree(_blr_bridge_test_dir)\n",
    ))
    .expect("test teardown source has no interior NUL");
    py.run(teardown.as_c_str(), Some(&setup), None)?;

    if result["schema"] != "blr-python-scene-v2"
        || result["relinquished"] != 0
        || result["ok"] != false
        || !result["scene"].is_null()
        || !result["lease_token"].is_null()
        || !result["traceback"]
            .as_str()
            .is_some_and(|text| text.contains("document changed"))
    {
        return Err(PyAssertionError::new_err(
            "document load during Python execution published a stale GUI lease",
        ));
    }
    if module
        .getattr("snapshot_gui_scene")?
        .call1((old_token,))
        .is_ok()
    {
        return Err(PyAssertionError::new_err(
            "document load left the previous GUI token active",
        ));
    }
    let recovered_json = module
        .getattr("create_gui_scene")?
        .call1((r#"{"schema":"blr-scene-commands-v1","objects":[]}"#,))
        .map_err(|error| {
            PyAssertionError::new_err(format!("post-load bridge recovery create failed: {error}"))
        })?
        .extract::<String>()?;
    let recovered: Value = serde_json::from_str(&recovered_json).map_err(|error| {
        PyAssertionError::new_err(format!("post-load scene was invalid: {error}"))
    })?;
    let recovered_token = recovered["lease_token"].as_str().ok_or_else(|| {
        PyAssertionError::new_err("post-load bridge recovery omitted lease token")
    })?;
    module
        .getattr("reset_gui_scene")?
        .call1((recovered_token,))
        .map_err(|error| {
            PyAssertionError::new_err(format!("post-load bridge recovery reset failed: {error}"))
        })?;
    Ok(())
}

#[expect(
    clippy::too_many_lines,
    reason = "linear live scenario injects the cleanup failure and checks typing and poisoning in sequence"
)]
fn ensure_gui_cleanup_failure_is_typed_and_poisoning(
    py: Python<'_>,
    module: &Bound<'_, PyAny>,
    expected_context: &(Vec<usize>, Option<usize>),
) -> PyResult<()> {
    let before = inventory(py)?;
    let command = r#"{"schema":"blr-scene-commands-v1","objects":[
      {"kind":"cube","name":"gui-cleanup-failed-owned"},
      {"kind":"cube","name":"gui-cleanup-failure-trigger"}]}
    "#;
    let original_bpy = py.import("bpy")?;
    let modules = py.import("sys")?.getattr("modules")?;
    let globals = PyDict::new(py);
    globals.set_item("_blr_cleanup_original_bpy", &original_bpy)?;
    let source = CString::new(concat!(
        "_blr_cleanup_add_calls = 0\n",
        "class _BlrCleanupMeshOpsProxy:\n",
        "    def __getattr__(self, name):\n",
        "        if name != 'primitive_cube_add':\n",
        "            return getattr(_blr_cleanup_original_bpy.ops.mesh, name)\n",
        "        def injected(*args, **kwargs):\n",
        "            global _blr_cleanup_add_calls\n",
        "            _blr_cleanup_add_calls += 1\n",
        "            if _blr_cleanup_add_calls == 2:\n",
        "                mesh = _blr_cleanup_original_bpy.data.meshes.new('gui-cleanup-failure-leak-mesh')\n",
        "                obj = _blr_cleanup_original_bpy.data.objects.new('gui-cleanup-failure-leak', mesh)\n",
        "                _blr_cleanup_original_bpy.context.collection.objects.link(obj)\n",
        "                raise RuntimeError('injected GUI primary failure')\n",
        "            return _blr_cleanup_original_bpy.ops.mesh.primitive_cube_add(*args, **kwargs)\n",
        "        return injected\n",
        "class _BlrCleanupOpsProxy:\n",
        "    def __getattr__(self, name):\n",
        "        if name == 'mesh':\n",
        "            return _BlrCleanupMeshOpsProxy()\n",
        "        return getattr(_blr_cleanup_original_bpy.ops, name)\n",
        "class _BlrCleanupBpyProxy:\n",
        "    @property\n",
        "    def ops(self):\n",
        "        return _BlrCleanupOpsProxy()\n",
        "    def __getattr__(self, name):\n",
        "        return getattr(_blr_cleanup_original_bpy, name)\n",
        "_blr_cleanup_bpy_proxy = _BlrCleanupBpyProxy()\n",
    ))
    .expect("cleanup-failure injection source has no interior NUL");
    py.run(source.as_c_str(), Some(&globals), None)?;
    let proxy = globals
        .get_item("_blr_cleanup_bpy_proxy")?
        .ok_or_else(|| PyAssertionError::new_err("failed to create cleanup-failure proxy"))?;
    modules.set_item("bpy", &proxy)?;
    let result = module.getattr("create_gui_scene")?.call1((command,));
    let restore = modules.set_item("bpy", &original_bpy);
    restore?;

    let error = result.err().ok_or_else(|| {
        PyAssertionError::new_err("GUI create succeeded despite injected cleanup failure")
    })?;
    let uncertainty_type = module.getattr("GuiRuntimeUncertainError")?;
    if !error.is_instance(py, &uncertainty_type) {
        return Err(PyAssertionError::new_err(format!(
            "uncertain GUI cleanup used the wrong exception type: {error}"
        )));
    }
    let diagnostic = error.to_string();
    if !diagnostic.contains("injected GUI primary failure")
        || !diagnostic.contains("baseline objects inventory changed after cleanup")
    {
        return Err(PyAssertionError::new_err(format!(
            "GUI cleanup error lost paired diagnostics: {diagnostic}"
        )));
    }

    for function in ["create_gui_scene", "snapshot_gui_scene", "reset_gui_scene"] {
        let blocked = if function == "create_gui_scene" {
            module.getattr(function)?.call1((command,))
        } else {
            module.getattr(function)?.call1(("gui-999999",))
        };
        let blocked_error = blocked.err().ok_or_else(|| {
            PyAssertionError::new_err(format!(
                "poisoned GUI bridge unexpectedly accepted {function}"
            ))
        })?;
        if !blocked_error.is_instance(py, &uncertainty_type) {
            return Err(PyAssertionError::new_err(format!(
                "poisoned {function} did not use GuiRuntimeUncertainError: {blocked_error}"
            )));
        }
    }
    let invalid_create = module.getattr("create_gui_scene")?.call1(("not-json",));
    let invalid_create_error = invalid_create.err().ok_or_else(|| {
        PyAssertionError::new_err("poisoned GUI bridge unexpectedly parsed invalid create input")
    })?;
    if !invalid_create_error.is_instance(py, &uncertainty_type) {
        return Err(PyAssertionError::new_err(format!(
            "poisoned invalid create did not use GuiRuntimeUncertainError: {invalid_create_error}"
        )));
    }

    if data_object_by_name(py, "gui-cleanup-failed-owned")?.is_some() {
        return Err(PyAssertionError::new_err(
            "GUI rollback left its owned object after the injected cleanup postcondition failure",
        ));
    }
    let leaked = data_object_by_name(py, "gui-cleanup-failure-leak")?
        .ok_or_else(|| PyAssertionError::new_err("injected cleanup mutation was not retained"))?;
    let leaked_mesh = leaked.getattr("data")?;
    let remove_kwargs = PyDict::new(py);
    remove_kwargs.set_item("do_unlink", true)?;
    original_bpy
        .getattr("data")?
        .getattr("objects")?
        .call_method("remove", (&leaked,), Some(&remove_kwargs))?;
    original_bpy
        .getattr("data")?
        .getattr("meshes")?
        .call_method1("remove", (&leaked_mesh,))?;
    ensure_inventory_unchanged(py, &before)?;
    if &context_identity(py)? != expected_context {
        return Err(PyAssertionError::new_err(
            "failed GUI rollback changed caller selection or active object",
        ));
    }
    Ok(())
}

fn ensure_injected_second_cube_failure(
    py: Python<'_>,
    module: &Bound<'_, PyAny>,
    function: &str,
    command: &str,
) -> PyResult<()> {
    let original_bpy = py.import("bpy")?;
    let modules = py.import("sys")?.getattr("modules")?;
    let globals = PyDict::new(py);
    globals.set_item("_blr_original_bpy", &original_bpy)?;
    let source = CString::new(concat!(
        "_blr_mesh_calls = 0\n",
        "class _BlrMeshOpsProxy:\n",
        "    def __getattr__(self, name):\n",
        "        if name != 'primitive_cube_add':\n",
        "            return getattr(_blr_original_bpy.ops.mesh, name)\n",
        "        def injected(*args, **kwargs):\n",
        "            global _blr_mesh_calls\n",
        "            _blr_mesh_calls += 1\n",
        "            if _blr_mesh_calls == 2:\n",
        "                raise RuntimeError('injected failure after first object')\n",
        "            return _blr_original_bpy.ops.mesh.primitive_cube_add(*args, **kwargs)\n",
        "        return injected\n",
        "class _BlrOpsProxy:\n",
        "    def __getattr__(self, name):\n",
        "        if name == 'mesh':\n",
        "            return _BlrMeshOpsProxy()\n",
        "        return getattr(_blr_original_bpy.ops, name)\n",
        "class _BlrBpyProxy:\n",
        "    @property\n",
        "    def ops(self):\n",
        "        return _BlrOpsProxy()\n",
        "    def __getattr__(self, name):\n",
        "        return getattr(_blr_original_bpy, name)\n",
        "_blr_bpy_proxy = _BlrBpyProxy()\n",
    ))
    .expect("injected Python source has no interior NUL");
    py.run(source.as_c_str(), Some(&globals), None)?;
    let proxy = globals
        .get_item("_blr_bpy_proxy")?
        .ok_or_else(|| PyAssertionError::new_err("failed to create Blender operator proxy"))?;
    modules.set_item("bpy", &proxy)?;
    let result = module.getattr(function)?.call1((command,));
    let restore = modules.set_item("bpy", &original_bpy);
    restore?;
    let calls = globals
        .get_item("_blr_mesh_calls")?
        .ok_or_else(|| PyAssertionError::new_err("operator proxy lost its call counter"))?
        .extract::<usize>()?;
    if calls != 2 {
        let result_detail = result
            .as_ref()
            .err()
            .map_or_else(|| "call succeeded".to_owned(), ToString::to_string);
        return Err(PyAssertionError::new_err(format!(
            "injected failure must follow exactly one cube creation; operator calls={calls}; result={result_detail}"
        )));
    }
    if result.is_ok() {
        return Err(PyAssertionError::new_err(
            "scene bridge did not propagate injected second-primitive failure",
        ));
    }
    Ok(())
}

#[expect(
    clippy::too_many_lines,
    reason = "one live scenario checks the normalized result of every primitive in sequence"
)]
fn exercise_gui_normalized_primitives(
    py: Python<'_>,
    module: &Bound<'_, PyAny>,
    expected_context: &(Vec<usize>, Option<usize>),
) -> PyResult<()> {
    let command = r#"{"schema":"blr-scene-commands-v1","objects":[
      {"kind":"cube","name":"normalized-cube","location":[1,0,0],"scale":[2,1,1],"color":[0.2,0.3,0.4,1]},
      {"kind":"plane","name":"normalized-plane"},
      {"kind":"uv_sphere","name":"normalized-sphere","segments":8,"ring_count":4,"radius":0.75},
      {"kind":"cylinder","name":"normalized-cylinder","segments":8,"radius":0.5,"depth":1.5},
      {"kind":"cone","name":"normalized-cone","segments":8,"radius1":0.75,"radius2":0.25,"depth":1.5},
      {"kind":"torus","name":"normalized-torus","major_segments":8,"minor_segments":6,"major_radius":1,"minor_radius":0.2,"location":[0,2,0],"scale":[1.5,1,1]}
    ]}"#;
    let headless: Value = serde_json::from_str(
        &module
            .getattr("run_scene")?
            .call1((command,))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!(
            "normalized primitive reference was invalid: {error}"
        ))
    })?;
    let before = inventory(py)?;
    let created: Value = serde_json::from_str(
        &module
            .getattr("create_gui_scene")?
            .call1((command,))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!(
            "normalized GUI primitive scene was invalid: {error}"
        ))
    })?;
    let objects = created["scene"]["objects"]
        .as_array()
        .ok_or_else(|| PyAssertionError::new_err("normalized GUI scene omitted objects"))?;
    if created["schema"] != "blr-gui-scene-v2"
        || created["relinquished"] != 0
        || created["scene"]["schema"] != "blr-scene-v1"
        || objects.len() != 6
    {
        return Err(PyAssertionError::new_err(
            "normalized GUI scene did not create all six primitive kinds",
        ));
    }
    for object in objects {
        if object["positions"].as_array().is_none_or(Vec::is_empty)
            || object["triangles"].as_array().is_none_or(Vec::is_empty)
        {
            return Err(PyAssertionError::new_err(format!(
                "normalized GUI primitive {} had no geometry",
                object["name"]
            )));
        }
    }
    if objects[0]["name"] != "normalized-cube"
        || objects[0]["color"] != serde_json::json!([0.2, 0.3, 0.4, 1.0])
        || objects[1]["name"] != "normalized-plane"
        || objects[1]["positions"].as_array().map(Vec::len) != Some(4)
    {
        return Err(PyAssertionError::new_err(
            "normalized GUI defaults, explicit name, or color changed",
        ));
    }
    ensure_scene_equivalent(&headless, &created["scene"])?;
    let token = created["lease_token"]
        .as_str()
        .ok_or_else(|| PyAssertionError::new_err("normalized GUI scene omitted lease token"))?;
    let snapshot: Value = serde_json::from_str(
        &module
            .getattr("snapshot_gui_scene")?
            .call1((token,))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!(
            "normalized GUI primitive snapshot was invalid: {error}"
        ))
    })?;
    if snapshot["schema"] != "blr-gui-scene-v1" || snapshot["lease_token"] != token {
        return Err(PyAssertionError::new_err(
            "normalized GUI primitive snapshot returned the wrong lease envelope",
        ));
    }
    ensure_scene_equivalent(&headless, &snapshot["scene"])?;
    let reset: Value = serde_json::from_str(
        &module
            .getattr("reset_gui_scene")?
            .call1((token,))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!("normalized GUI scene reset was invalid: {error}"))
    })?;
    if reset["schema"] != "blr-gui-reset-v2"
        || reset["removed"] != 6
        || reset["missing"] != 0
        || reset["relinquished"] != 0
    {
        return Err(PyAssertionError::new_err(
            "normalized GUI scene reset did not remove all six owned objects",
        ));
    }
    ensure_inventory_unchanged(py, &before)?;
    if &install_context_fixture(py)? != expected_context {
        return Err(PyAssertionError::new_err(
            "normalized GUI primitive checks could not restore caller context",
        ));
    }
    println!(
        "BLR_GUI_NORMALIZED_PRIMITIVES_NATIVE kinds=6 create=passed snapshot=passed reset=passed context=restored"
    );
    Ok(())
}

#[expect(
    clippy::too_many_lines,
    reason = "linear live scenario walks every GUI lease transition in order"
)]
fn exercise_gui_scene_lease(
    py: Python<'_>,
    module: &Bound<'_, PyAny>,
    expected_context: &(Vec<usize>, Option<usize>),
) -> PyResult<()> {
    let bpy = py.import("bpy")?;
    let bmesh = py.import("bmesh")?;
    let command = r#"{"schema":"blr-scene-commands-v1","objects":[{"kind":"cube","name":"blr-gui-lease-edit"}]}"#;
    let before = inventory(py)?;
    let created: Value = serde_json::from_str(
        &module
            .getattr("create_gui_scene")?
            .call1((command,))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!("GUI create returned invalid JSON: {error}"))
    })?;
    if created["schema"] != "blr-gui-scene-v2"
        || created["relinquished"] != 0
        || created["scene"]["schema"] != "blr-scene-v1"
        || created["scene"]["objects"].as_array().map(Vec::len) != Some(1)
        || created["missing"].as_array().map(Vec::len) != Some(0)
    {
        return Err(PyAssertionError::new_err(
            "GUI create returned the wrong envelope or scene shape",
        ));
    }
    let token = created["lease_token"]
        .as_str()
        .ok_or_else(|| PyAssertionError::new_err("GUI create omitted lease token"))?;
    if !token.starts_with("gui-") {
        return Err(PyAssertionError::new_err(
            "GUI token is not opaque lease text",
        ));
    }
    if module
        .getattr("create_gui_scene")?
        .call1(("not-json",))
        .is_ok()
    {
        return Err(PyAssertionError::new_err(
            "GUI bridge accepted malformed replacement input",
        ));
    }
    let object = data_object_by_name(py, "blr-gui-lease-edit")?
        .ok_or_else(|| PyAssertionError::new_err("GUI-created object is not named by recipe"))?;
    let context = bpy.getattr("context")?;
    let active = context
        .getattr("view_layer")?
        .getattr("objects")?
        .getattr("active")?;
    if active.as_ptr() != object.as_ptr()
        || context.getattr("selected_objects")?.try_iter()?.count() != 1
    {
        return Err(PyAssertionError::new_err(
            "GUI creation did not select and activate its created object",
        ));
    }

    let initial_positions = created["scene"]["objects"][0]["positions"].clone();
    let mesh = object.getattr("data")?;
    let created_object_uid = object.getattr("session_uid")?.extract::<i64>()?;
    let created_mesh_uid = mesh.getattr("session_uid")?.extract::<i64>()?;
    let mode_kwargs = PyDict::new(py);
    mode_kwargs.set_item("mode", "EDIT")?;
    bpy.getattr("ops")?
        .getattr("object")?
        .getattr("mode_set")?
        .call((), Some(&mode_kwargs))?;
    let edit_mesh = bmesh.call_method1("from_edit_mesh", (&mesh,))?;
    let vertices = edit_mesh.getattr("verts")?;
    vertices.call_method0("ensure_lookup_table")?;
    let vertex = vertices.get_item(0)?;
    let coordinate = vertex.getattr("co")?;
    let old_x = coordinate.getattr("x")?.extract::<f32>()?;
    coordinate.setattr("x", old_x + 0.25)?;
    bmesh.call_method1("update_edit_mesh", (&mesh,))?;

    let before_snapshot_context = context_identity(py)?;
    let edited: Value = serde_json::from_str(
        &module
            .getattr("snapshot_gui_scene")?
            .call1((token,))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!("GUI snapshot returned invalid JSON: {error}"))
    })?;
    if context_identity(py)? != before_snapshot_context
        || object.getattr("mode")?.extract::<String>()? != "EDIT"
    {
        return Err(PyAssertionError::new_err(
            "GUI snapshot changed selection or failed to restore Edit Mode",
        ));
    }
    if edited["schema"] != "blr-gui-scene-v1"
        || edited["lease_token"] != token
        || edited["missing"].as_array().map(Vec::len) != Some(0)
    {
        return Err(PyAssertionError::new_err(
            "GUI snapshot returned the wrong lease envelope",
        ));
    }
    let edited_positions = &edited["scene"]["objects"][0]["positions"];
    if edited_positions == &initial_positions {
        return Err(PyAssertionError::new_err(
            "GUI snapshot did not observe the Edit Mode vertex change",
        ));
    }
    let edit_mode_reset = module.getattr("reset_gui_scene")?.call1((token,));
    let edit_mode_error = edit_mode_reset.as_ref().err();
    if !edit_mode_error.is_some_and(|error| error.to_string().contains("exit Edit Mode")) {
        return Err(PyAssertionError::new_err(
            "GUI reset must reject Edit Mode before changing the active lease",
        ));
    }
    let uncertainty_type = module.getattr("GuiRuntimeUncertainError")?;
    if edit_mode_error.is_some_and(|error| error.is_instance(py, &uncertainty_type)) {
        return Err(PyAssertionError::new_err(
            "safe Edit Mode reset preflight used GuiRuntimeUncertainError",
        ));
    }
    mode_kwargs.set_item("mode", "OBJECT")?;
    bpy.getattr("ops")?
        .getattr("object")?
        .getattr("mode_set")?
        .call((), Some(&mode_kwargs))?;
    object.setattr("name", "blr-gui-edited-preserved")?;
    object.setattr("color", (0.15, 0.35, 0.55, 1.0))?;
    let failing_replacement = r#"{"schema":"blr-scene-commands-v1","objects":[
      {"kind":"cube","name":"stage-before-injected-failure"},
      {"kind":"cube","name":"stage-injected-failure"}]}
    "#;
    ensure_injected_second_cube_failure(py, module, "create_gui_scene", failing_replacement)?;
    let preserved: Value = serde_json::from_str(
        &module
            .getattr("snapshot_gui_scene")?
            .call1((token,))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!(
            "failed replacement snapshot was invalid JSON: {error}"
        ))
    })?;
    let preserved_object = data_object_by_name(py, "blr-gui-edited-preserved")?
        .ok_or_else(|| PyAssertionError::new_err("failed replacement removed the edited object"))?;
    let preserved_mesh = preserved_object.getattr("data")?;
    if preserved["scene"]["objects"][0]["name"] != "blr-gui-edited-preserved"
        || preserved["scene"]["objects"][0]["color"] != serde_json::json!([0.15, 0.35, 0.55, 1.0])
        || preserved["scene"]["objects"][0]["positions"] != *edited_positions
        || preserved_object.getattr("session_uid")?.extract::<i64>()? != created_object_uid
        || preserved_mesh.getattr("session_uid")?.extract::<i64>()? != created_mesh_uid
    {
        return Err(PyAssertionError::new_err(
            "failed Rust replacement changed the old lease object, mesh, edit, name, or color",
        ));
    }
    let reset: Value = serde_json::from_str(
        &module
            .getattr("reset_gui_scene")?
            .call1((token,))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!("GUI reset returned invalid JSON: {error}"))
    })?;
    if reset["schema"] != "blr-gui-reset-v2"
        || reset["removed"] != 1
        || reset["missing"] != 0
        || reset["relinquished"] != 0
    {
        return Err(PyAssertionError::new_err(
            "GUI reset did not report one removed lease object",
        ));
    }
    ensure_inventory_unchanged(py, &before)?;

    let replace_command = r#"{"schema":"blr-scene-commands-v1","objects":[{"kind":"cube","name":"blr-gui-lease-replace"}]}"#;
    let replacement_lease: Value = serde_json::from_str(
        &module
            .getattr("create_gui_scene")?
            .call1((replace_command,))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!("GUI create returned invalid JSON: {error}"))
    })?;
    let replacement_token = replacement_lease["lease_token"]
        .as_str()
        .ok_or_else(|| PyAssertionError::new_err("GUI create omitted lease token"))?;
    let leased = data_object_by_name(py, "blr-gui-lease-replace")?
        .ok_or_else(|| PyAssertionError::new_err("leased replacement test object missing"))?;
    let remove_kwargs = PyDict::new(py);
    remove_kwargs.set_item("do_unlink", true)?;
    bpy.getattr("data")?.getattr("objects")?.call_method(
        "remove",
        (&leased,),
        Some(&remove_kwargs),
    )?;
    let user_mesh = bpy
        .getattr("data")?
        .getattr("meshes")?
        .call_method1("new", ("blr-gui-user-replacement-mesh",))?;
    let user_object = bpy
        .getattr("data")?
        .getattr("objects")?
        .call_method1("new", ("blr-gui-lease-replace", &user_mesh))?;
    context
        .getattr("collection")?
        .getattr("objects")?
        .call_method1("link", (&user_object,))?;
    let user_uid = user_object.getattr("session_uid")?.extract::<i64>()?;
    let missing: Value = serde_json::from_str(
        &module
            .getattr("snapshot_gui_scene")?
            .call1((replacement_token,))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!("GUI snapshot returned invalid JSON: {error}"))
    })?;
    if missing["missing"].as_array().map(Vec::len) != Some(1)
        || missing["missing"][0] != "blr-gui-lease-replace"
    {
        return Err(PyAssertionError::new_err(
            "GUI snapshot adopted a same-name replacement object",
        ));
    }
    module
        .getattr("reset_gui_scene")?
        .call1((replacement_token,))?;
    let after_reset = data_object_by_name(py, "blr-gui-lease-replace")?
        .ok_or_else(|| PyAssertionError::new_err("GUI reset deleted a user replacement object"))?;
    if after_reset.getattr("session_uid")?.extract::<i64>()? != user_uid {
        return Err(PyAssertionError::new_err(
            "GUI reset rebound the name to a different object identity",
        ));
    }
    bpy.getattr("data")?.getattr("objects")?.call_method(
        "remove",
        (&user_object,),
        Some(&remove_kwargs),
    )?;
    bpy.getattr("data")?
        .getattr("meshes")?
        .call_method1("remove", (&user_mesh,))?;
    ensure_inventory_unchanged(py, &before)?;

    let invalidated_lease: Value = serde_json::from_str(
        &module
            .getattr("create_gui_scene")?
            .call1((command,))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!("GUI create returned invalid JSON: {error}"))
    })?;
    let invalidated_token = invalidated_lease["lease_token"]
        .as_str()
        .ok_or_else(|| PyAssertionError::new_err("GUI create omitted lease token"))?;
    let thread_globals = PyDict::new(py);
    thread_globals.set_item("_blr_gui_bridge_module", module)?;
    let thread_source = CString::new(concat!(
        "import threading\n",
        "_blr_gui_thread_errors = []\n",
        "def _blr_gui_invalidate_from_worker():\n",
        "    try:\n",
        "        _blr_gui_bridge_module.invalidate_gui_scene()\n",
        "    except RuntimeError as error:\n",
        "        _blr_gui_thread_errors.append(str(error))\n",
        "_blr_gui_worker = threading.Thread(target=_blr_gui_invalidate_from_worker)\n",
        "_blr_gui_worker.start()\n",
        "_blr_gui_worker.join()\n",
    ))
    .expect("owner-thread test source has no interior NUL");
    py.run(thread_source.as_c_str(), Some(&thread_globals), None)?;
    let worker_errors = thread_globals
        .get_item("_blr_gui_thread_errors")?
        .ok_or_else(|| PyAssertionError::new_err("worker thread did not capture its error"))?;
    if worker_errors.try_iter()?.count() != 1
        || !worker_errors
            .get_item(0)?
            .extract::<String>()?
            .contains("owner thread")
    {
        return Err(PyAssertionError::new_err(
            "GUI invalidation must reject calls from a non-owner Python thread",
        ));
    }
    module.getattr("invalidate_gui_scene")?.call0()?;
    for function in ["snapshot_gui_scene", "reset_gui_scene"] {
        let result = module.getattr(function)?.call1((invalidated_token,));
        let stale_error = result
            .as_ref()
            .err()
            .is_some_and(|error| error.to_string().contains("stale or inactive"));
        if !stale_error {
            return Err(PyAssertionError::new_err(format!(
                "document invalidation did not reject {function} with a stale-token error"
            )));
        }
    }
    let orphan = data_object_by_name(py, "blr-gui-lease-edit")?
        .ok_or_else(|| PyAssertionError::new_err("lease invalidation deleted scene IDs"))?;
    let orphan_mesh = orphan.getattr("data")?;
    bpy.getattr("data")?.getattr("objects")?.call_method(
        "remove",
        (&orphan,),
        Some(&remove_kwargs),
    )?;
    bpy.getattr("data")?
        .getattr("meshes")?
        .call_method1("remove", (&orphan_mesh,))?;
    ensure_inventory_unchanged(py, &before)?;
    if &install_context_fixture(py)? != expected_context {
        return Err(PyAssertionError::new_err(
            "GUI lifecycle fixture could not restore its caller's test selection",
        ));
    }
    println!(
        "BLR_GUI_SCENE_BRIDGE_NATIVE edit-snapshot=observed edit-mode=restored reset=exact missing-replacement=preserved invalidation=stale-token-rejected"
    );
    Ok(())
}

#[expect(
    clippy::too_many_lines,
    reason = "linear live scenario checks every Python authoring outcome in order"
)]
fn exercise_python_scene_authoring(
    py: Python<'_>,
    module: &Bound<'_, PyAny>,
    expected_context: &(Vec<usize>, Option<usize>),
) -> PyResult<()> {
    let bpy = py.import("bpy")?;
    let baseline = inventory(py)?;
    let mesh = bpy
        .getattr("data")?
        .getattr("meshes")?
        .call_method1("new", ("python-authoring-user-mesh",))?;
    let sentinel = bpy
        .getattr("data")?
        .getattr("objects")?
        .call_method1("new", ("python-authoring-user-object", &mesh))?;
    bpy.getattr("context")?
        .getattr("collection")?
        .getattr("objects")?
        .call_method1("link", (&sentinel,))?;
    let sentinel_uid = sentinel.getattr("session_uid")?.extract::<i64>()?;
    let sentinel_mesh_uid = mesh.getattr("session_uid")?.extract::<i64>()?;
    let after_sentinel = inventory(py)?;

    let source = "import bpy\nprint('python-out')\nimport sys\nprint('python-err', file=sys.stderr)\nbpy.ops.mesh.primitive_cube_add(size=1, enter_editmode=False, align='WORLD', location=(0,0,0))\nobj=bpy.context.object\nobj.name='python-simple'\nobj.color=(0.2,0.4,0.6,1.0)\nmaterial=bpy.data.materials.new('python-owned-material')\nobj.data.materials.append(material)\n";
    let initial: Value = serde_json::from_str(
        &module
            .getattr("run_python_gui_scene")?
            .call1((source,))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!("Python GUI result was invalid JSON: {error}"))
    })?;
    if initial["schema"] != "blr-python-scene-v2"
        || initial["relinquished"] != 0
        || initial["ok"] != true
        || initial["scene"]["objects"].as_array().map(Vec::len) != Some(1)
        || initial["stdout"] != "python-out\n"
        || initial["stderr"] != "python-err\n"
        || initial["scene"]["objects"][0]["color"] != serde_json::json!([0.2, 0.4, 0.6, 1.0])
    {
        return Err(PyAssertionError::new_err(
            "Python GUI execution did not return captured output and mesh color",
        ));
    }
    let mut token = initial["lease_token"]
        .as_str()
        .ok_or_else(|| PyAssertionError::new_err("Python GUI result omitted lease token"))?
        .to_owned();
    let material = bpy
        .getattr("data")?
        .getattr("materials")?
        .call_method1("get", ("python-owned-material",))?;
    if material.is_none() {
        return Err(PyAssertionError::new_err("Python-created material missing"));
    }
    let material_uid = material.getattr("session_uid")?.extract::<i64>()?;
    let generated = data_object_by_name(py, "python-simple")?
        .ok_or_else(|| PyAssertionError::new_err("Python-created GUI mesh missing"))?;
    generated.setattr("name", "python-edited-preserved")?;
    generated.setattr("color", (0.7, 0.1, 0.3, 1.0))?;
    let location = generated.getattr("location")?;
    location.set_item(0, location.get_item(0)?.extract::<f32>()? + 0.25)?;
    let generated_uid = generated.getattr("session_uid")?.extract::<i64>()?;
    let generated_mesh_uid = generated
        .getattr("data")?
        .getattr("session_uid")?
        .extract::<i64>()?;
    let edited_snapshot: Value = serde_json::from_str(
        &module
            .getattr("snapshot_gui_scene")?
            .call1((&token,))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!("edited Python snapshot was invalid JSON: {error}"))
    })?;
    if edited_snapshot["scene"]["objects"][0]["name"] != "python-edited-preserved"
        || edited_snapshot["scene"]["objects"][0]["color"]
            != serde_json::json!([0.7, 0.1, 0.3, 1.0])
        || edited_snapshot["scene"]["objects"][0]["positions"]
            == initial["scene"]["objects"][0]["positions"]
    {
        return Err(PyAssertionError::new_err(
            "GUI snapshot did not report the current object name, color, or transform",
        ));
    }
    let failing_rust_replacement = r#"{"schema":"blr-scene-commands-v1","objects":[
      {"kind":"cube","name":"python-stage-before-failure"},
      {"kind":"cube","name":"python-stage-injected-failure"}]}
    "#;
    ensure_injected_second_cube_failure(py, module, "create_gui_scene", failing_rust_replacement)?;
    let preserved_python: Value = serde_json::from_str(
        &module
            .getattr("snapshot_gui_scene")?
            .call1((&token,))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!(
            "failed Rust replacement snapshot was invalid: {error}"
        ))
    })?;
    let preserved_python_object =
        data_object_by_name(py, "python-edited-preserved")?.ok_or_else(|| {
            PyAssertionError::new_err("failed Rust replacement removed Python object")
        })?;
    let preserved_user_object = data_object_by_name(py, "python-authoring-user-object")?
        .ok_or_else(|| PyAssertionError::new_err("failed Rust replacement removed user object"))?;
    if preserved_python["lease_token"] != token
        || preserved_python["scene"]["objects"] != edited_snapshot["scene"]["objects"]
        || preserved_python_object
            .getattr("session_uid")?
            .extract::<i64>()?
            != generated_uid
        || preserved_python_object
            .getattr("data")?
            .getattr("session_uid")?
            .extract::<i64>()?
            != generated_mesh_uid
        || preserved_user_object
            .getattr("session_uid")?
            .extract::<i64>()?
            != sentinel_uid
        || preserved_user_object
            .getattr("data")?
            .getattr("session_uid")?
            .extract::<i64>()?
            != sentinel_mesh_uid
    {
        return Err(PyAssertionError::new_err(
            "failed Rust replacement changed the edited Python lease or user object/data identities",
        ));
    }
    let stable_scene = edited_snapshot["scene"].clone();
    let compile_failure: Value = serde_json::from_str(
        &module
            .getattr("run_python_gui_scene")?
            .call1(("if True print('bad')",))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!("Python syntax result was invalid JSON: {error}"))
    })?;
    if compile_failure["ok"] != false
        || compile_failure["lease_token"] != token
        || compile_failure["traceback"]
            .as_str()
            .is_none_or(|value| !value.contains("playground.py") || !value.contains("SyntaxError"))
    {
        return Err(PyAssertionError::new_err(
            "Python syntax error did not preserve the active GUI lease and source filename",
        ));
    }
    let system_exit: Value = serde_json::from_str(
        &module
            .getattr("run_python_gui_scene")?
            .call1(("print('before-exit')\nraise SystemExit('stop')",))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!("SystemExit result was invalid JSON: {error}"))
    })?;
    if system_exit["ok"] != false
        || system_exit["lease_token"] != token
        || system_exit["stdout"] != "before-exit\n"
        || system_exit["traceback"]
            .as_str()
            .is_none_or(|value| !value.contains("SystemExit: stop"))
    {
        return Err(PyAssertionError::new_err(
            "Python SystemExit did not become a recoverable failure preserving the lease",
        ));
    }
    let sys = py.import("sys")?;
    let modules = sys.getattr("modules")?;
    let traceback_module = modules.get_item("traceback")?;
    if traceback_module.is_none() {
        return Err(PyAssertionError::new_err(
            "traceback module was unavailable",
        ));
    }
    let original_stdout = sys.getattr("stdout")?;
    let original_stderr = sys.getattr("stderr")?;
    let poisoned_traceback: Value = serde_json::from_str(
        &module
            .getattr("run_python_gui_scene")?
            .call1((
                "import sys\nsys.modules['traceback'] = None\nsys.stdout = sys.stderr\nraise RuntimeError('traceback poisoned')",
            ))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!("traceback-poison result was invalid JSON: {error}"))
    })?;
    modules.set_item("traceback", traceback_module)?;
    if !sys.getattr("stdout")?.is(&original_stdout) || !sys.getattr("stderr")?.is(&original_stderr)
    {
        return Err(PyAssertionError::new_err(
            "Python bridge failed to restore stdout and stderr after traceback poisoning",
        ));
    }
    if poisoned_traceback["ok"] != false
        || poisoned_traceback["lease_token"] != token
        || poisoned_traceback["traceback"]
            .as_str()
            .is_none_or(|value| !value.contains("RuntimeError: traceback poisoned"))
    {
        return Err(PyAssertionError::new_err(
            "traceback module poisoning did not return a structured failure",
        ));
    }
    let oversized_python = " ".repeat(256 * 1024 + 1);
    let oversized_gui: Value = serde_json::from_str(
        &module
            .getattr("run_python_gui_scene")?
            .call1((&oversized_python,))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!("Python size result was invalid JSON: {error}"))
    })?;
    if oversized_gui["ok"] != false || oversized_gui["lease_token"] != token {
        return Err(PyAssertionError::new_err(
            "oversized Python source did not return a recoverable failure with the old token",
        ));
    }
    let partial_failure_source = "import bpy\nprint('partial-before-error')\nbpy.ops.mesh.primitive_cube_add(enter_editmode=False, align='WORLD')\nraise RuntimeError('partial failure')\n";
    let before_partial = inventory(py)?;
    let partial_failure: Value = serde_json::from_str(
        &module
            .getattr("run_python_gui_scene")?
            .call1((partial_failure_source,))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!("Python failure result was invalid JSON: {error}"))
    })?;
    if partial_failure["ok"] != false
        || partial_failure["lease_token"] != token
        || partial_failure["stdout"] != "partial-before-error\n"
        || partial_failure["traceback"]
            .as_str()
            .is_none_or(|value| !value.contains("RuntimeError: partial failure"))
    {
        return Err(PyAssertionError::new_err(
            "Python runtime failure did not report diagnostics and preserve the old token",
        ));
    }
    ensure_inventory_unchanged(py, &before_partial)?;

    let data = bpy.getattr("data")?;
    let before_camera_ids = sorted_uids(&data.getattr("cameras")?)?;
    let before_light_ids = sorted_uids(&data.getattr("lights")?)?;
    let before_collection_ids = sorted_uids(&data.getattr("collections")?)?;
    let nonmesh_source = concat!(
        "import bpy\n",
        "camera_data = bpy.data.cameras.new('bridge-camera-data')\n",
        "camera = bpy.data.objects.new('bridge-camera', camera_data)\n",
        "bpy.context.collection.objects.link(camera)\n",
        "light_data = bpy.data.lights.new('bridge-light-data', type='POINT')\n",
        "light = bpy.data.objects.new('bridge-light', light_data)\n",
        "bpy.context.collection.objects.link(light)\n",
        "bpy.data.collections.new('bridge-unused-collection')\n",
    );
    let nonmesh_failure: Value = serde_json::from_str(
        &module
            .getattr("run_python_gui_scene")?
            .call1((nonmesh_source,))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!("non-mesh Python result was invalid JSON: {error}"))
    })?;
    if nonmesh_failure["ok"] != false || nonmesh_failure["lease_token"] != token {
        return Err(PyAssertionError::new_err(
            "non-mesh Python creation did not fail while preserving the active lease",
        ));
    }
    ensure_inventory_unchanged(py, &before_partial)?;
    if sorted_uids(&data.getattr("cameras")?)? != before_camera_ids
        || sorted_uids(&data.getattr("lights")?)? != before_light_ids
        || sorted_uids(&data.getattr("collections")?)? != before_collection_ids
    {
        return Err(PyAssertionError::new_err(
            "failed Python scene leaked created camera, light, or collection IDs",
        ));
    }
    let after_failure_snapshot: Value = serde_json::from_str(
        &module
            .getattr("snapshot_gui_scene")?
            .call1((&token,))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!("old Python lease became unreadable: {error}"))
    })?;
    if after_failure_snapshot["scene"]["objects"] != stable_scene["objects"] {
        return Err(PyAssertionError::new_err(
            "failed Python execution changed the prior generated mesh snapshot",
        ));
    }

    let examples: [(&str, &str, &str, usize); 4] = [
        (
            "tower",
            include_str!("../../guest/examples/tower.py"),
            include_str!("commands/tower.json"),
            9,
        ),
        (
            "orbiting_ring",
            include_str!("../../guest/examples/orbiting_ring.py"),
            include_str!("commands/orbiting_ring.json"),
            10,
        ),
        (
            "mixed_primitives",
            include_str!("../../guest/examples/mixed_primitives.py"),
            include_str!("commands/mixed_primitives.json"),
            7,
        ),
        (
            "procedural_heightfield",
            include_str!("../../guest/examples/procedural_heightfield.py"),
            include_str!("commands/procedural_heightfield.json"),
            64,
        ),
    ];
    let mut max_position_delta = 0.0f64;
    let mut max_color_delta = 0.0f64;
    let mut max_bounds_delta = 0.0f64;
    let mut total_parity_vertices = 0usize;
    let mut total_parity_triangles = 0usize;
    let mut parity_rows = Vec::new();
    for (name, example, commands, expected_objects) in examples {
        let rust_scene: Value = serde_json::from_str(
            &module
                .getattr("run_scene")?
                .call1((commands,))?
                .extract::<String>()?,
        )
        .map_err(|error| {
            PyAssertionError::new_err(format!("{name} Rust reference scene was invalid: {error}"))
        })?;
        let headless_before = inventory(py)?;
        let headless_context = context_identity(py)?;
        let headless: Value = serde_json::from_str(
            &module
                .getattr("run_python_scene")?
                .call1((example,))?
                .extract::<String>()?,
        )
        .map_err(|error| {
            PyAssertionError::new_err(format!("{name} headless result was invalid JSON: {error}"))
        })?;
        if headless["ok"] != true
            || headless["lease_token"] != Value::Null
            || headless["scene"]["objects"].as_array().map(Vec::len) != Some(expected_objects)
        {
            return Err(PyAssertionError::new_err(format!(
                "{name} headless Python result had the wrong schema or object count"
            )));
        }
        let stats = ensure_python_scene_parity(name, &rust_scene, &headless["scene"])?;
        max_position_delta = max_position_delta.max(stats.max_position_delta);
        max_color_delta = max_color_delta.max(stats.max_color_delta);
        max_bounds_delta = max_bounds_delta.max(stats.max_bounds_delta);
        total_parity_vertices += stats.total_vertices;
        total_parity_triangles += stats.total_triangles;
        ensure_inventory_unchanged(py, &headless_before)?;
        if context_identity(py)? != headless_context {
            return Err(PyAssertionError::new_err(format!(
                "{name} headless Python run changed Blender selection or active object"
            )));
        }

        let gui: Value = serde_json::from_str(
            &module
                .getattr("run_python_gui_scene")?
                .call1((example,))?
                .extract::<String>()?,
        )
        .map_err(|error| {
            PyAssertionError::new_err(format!("{name} GUI result was invalid JSON: {error}"))
        })?;
        if gui["ok"] != true
            || gui["scene"]["objects"].as_array().map(Vec::len) != Some(expected_objects)
        {
            return Err(PyAssertionError::new_err(format!(
                "{name} GUI Python result had the wrong schema or object count"
            )));
        }
        let stats = ensure_python_scene_parity(name, &rust_scene, &gui["scene"])?;
        max_position_delta = max_position_delta.max(stats.max_position_delta);
        max_color_delta = max_color_delta.max(stats.max_color_delta);
        max_bounds_delta = max_bounds_delta.max(stats.max_bounds_delta);
        let example_token = gui["lease_token"]
            .as_str()
            .ok_or_else(|| {
                PyAssertionError::new_err("Python GUI result omitted replacement token")
            })?
            .to_owned();
        let example_snapshot: Value = serde_json::from_str(
            &module
                .getattr("snapshot_gui_scene")?
                .call1((&example_token,))?
                .extract::<String>()?,
        )
        .map_err(|error| {
            PyAssertionError::new_err(format!("{name} GUI snapshot was invalid JSON: {error}"))
        })?;
        let stats = ensure_python_scene_parity(name, &rust_scene, &example_snapshot["scene"])?;
        max_position_delta = max_position_delta.max(stats.max_position_delta);
        max_color_delta = max_color_delta.max(stats.max_color_delta);
        max_bounds_delta = max_bounds_delta.max(stats.max_bounds_delta);
        parity_rows.push(format!(
            "{name}:objects={expected_objects}:vertices={}:triangles={}",
            stats.total_vertices, stats.total_triangles
        ));
        let current_sentinel = data_object_by_name(py, "python-authoring-user-object")?
            .ok_or_else(|| PyAssertionError::new_err("Python run removed the user object"))?;
        if current_sentinel.getattr("session_uid")?.extract::<i64>()? != sentinel_uid
            || current_sentinel
                .getattr("data")?
                .getattr("session_uid")?
                .extract::<i64>()?
                != sentinel_mesh_uid
        {
            return Err(PyAssertionError::new_err(
                "Python replacement rebound the user object identity",
            ));
        }
        let material_uids = data
            .getattr("materials")?
            .try_iter()?
            .map(|material| material?.getattr("session_uid")?.extract::<i64>())
            .collect::<PyResult<Vec<i64>>>()?;
        if material_uids.contains(&material_uid) {
            return Err(PyAssertionError::new_err(
                "Python GUI lease replacement left its created material datablock",
            ));
        }
    }

    let empty_gui: Value = serde_json::from_str(
        &module
            .getattr("run_python_gui_scene")?
            .call1(("print('empty-gui')",))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!("empty GUI Python result was invalid JSON: {error}"))
    })?;
    if empty_gui["ok"] != true || empty_gui["scene"]["objects"].as_array().map(Vec::len) != Some(0)
    {
        return Err(PyAssertionError::new_err(
            "empty GUI Python scene did not create a valid empty lease",
        ));
    }
    let Some(lease_token) = empty_gui["lease_token"].as_str() else {
        return Err(PyAssertionError::new_err(
            "empty GUI Python scene did not create a valid empty lease",
        ));
    };
    lease_token.clone_into(&mut token);

    let empty: Value = serde_json::from_str(
        &module
            .getattr("run_python_scene")?
            .call1(("print('empty-scene')",))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!("empty Python result was invalid JSON: {error}"))
    })?;
    if empty["ok"] != true
        || empty["scene"]["objects"].as_array().map(Vec::len) != Some(0)
        || empty["stdout"] != "empty-scene\n"
    {
        return Err(PyAssertionError::new_err(
            "empty Python scene was not a valid result",
        ));
    }
    let oversized_headless: Value = serde_json::from_str(
        &module
            .getattr("run_python_scene")?
            .call1((&oversized_python,))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!("Python size result was invalid JSON: {error}"))
    })?;
    if oversized_headless["ok"] != false || oversized_headless["lease_token"] != Value::Null {
        return Err(PyAssertionError::new_err(
            "oversized headless Python source did not return a recoverable error envelope",
        ));
    }
    let bounded: Value = serde_json::from_str(
        &module
            .getattr("run_python_scene")?
            .call1(("print('é' * 100000)",))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!("bounded Python output was invalid JSON: {error}"))
    })?;
    if bounded["stdout"]
        .as_str()
        .is_none_or(|value| value.len() > 64 * 1024 || !value.contains("[output truncated]"))
    {
        return Err(PyAssertionError::new_err(
            "Python stdout was not bounded to 64 KiB",
        ));
    }

    let replacement: Value = serde_json::from_str(
        &module
            .getattr("create_gui_scene")?
            .call1((r#"{"schema":"blr-scene-commands-v1","objects":[{"kind":"cube","name":"python-authoring-user-object"}]}"#,))?
            .extract::<String>()?,
    )
    .map_err(|error| PyAssertionError::new_err(format!("Rust replacement result was invalid JSON: {error}")))?;
    if module
        .getattr("snapshot_gui_scene")?
        .call1((&token,))
        .is_ok()
    {
        return Err(PyAssertionError::new_err(
            "Rust replacement left the prior Python lease active",
        ));
    }
    let rust_token = replacement["lease_token"]
        .as_str()
        .ok_or_else(|| PyAssertionError::new_err("Rust replacement omitted lease token"))?
        .to_owned();
    if replacement["scene"]["objects"][0]["name"] == "python-authoring-user-object"
        || data_object_by_name(py, "python-authoring-user-object")?
            .ok_or_else(|| PyAssertionError::new_err("user sentinel missing after name collision"))?
            .getattr("session_uid")?
            .extract::<i64>()?
            != sentinel_uid
        || data_object_by_name(py, "python-authoring-user-object")?
            .ok_or_else(|| {
                PyAssertionError::new_err("user sentinel disappeared on Rust replacement")
            })?
            .getattr("data")?
            .getattr("session_uid")?
            .extract::<i64>()?
            != sentinel_mesh_uid
    {
        return Err(PyAssertionError::new_err(
            "Rust replacement did not report its actual name or changed the user identity",
        ));
    }
    let second_rust: Value = serde_json::from_str(
        &module
            .getattr("create_gui_scene")?
            .call1((r#"{"schema":"blr-scene-commands-v1","objects":[{"kind":"cube","name":"rust-second"}]}"#,))?
            .extract::<String>()?,
    )
    .map_err(|error| PyAssertionError::new_err(format!("second Rust replacement was invalid JSON: {error}")))?;
    if module
        .getattr("snapshot_gui_scene")?
        .call1((&rust_token,))
        .is_ok()
    {
        return Err(PyAssertionError::new_err(
            "Rust-to-Rust replacement left the old token active",
        ));
    }
    let rust_token = second_rust["lease_token"]
        .as_str()
        .ok_or_else(|| PyAssertionError::new_err("second Rust replacement omitted lease token"))?
        .to_owned();
    let python_replacement: Value = serde_json::from_str(
        &module
            .getattr("run_python_gui_scene")?
            .call1((source,))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!(
            "Python replacement result was invalid JSON: {error}"
        ))
    })?;
    if module
        .getattr("snapshot_gui_scene")?
        .call1((&rust_token,))
        .is_ok()
    {
        return Err(PyAssertionError::new_err(
            "Python replacement left the Rust lease active",
        ));
    }
    let final_token = python_replacement["lease_token"]
        .as_str()
        .ok_or_else(|| PyAssertionError::new_err("Python replacement omitted lease token"))?;
    module.getattr("reset_gui_scene")?.call1((final_token,))?;

    let shared_python: Value = serde_json::from_str(
        &module
            .getattr("run_python_gui_scene")?
            .call1((source,))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!("shared Python scene was invalid: {error}"))
    })?;
    shared_python["lease_token"]
        .as_str()
        .ok_or_else(|| PyAssertionError::new_err("shared Python lease token missing"))?;
    if shared_python["relinquished"] != 0 {
        return Err(PyAssertionError::new_err(
            "Python run without an active lease reported relinquished data",
        ));
    }
    let shared_generated = data_object_by_name(py, "python-simple")?
        .ok_or_else(|| PyAssertionError::new_err("shared Python generated object missing"))?;
    let shared_user = shared_generated.call_method0("copy")?;
    shared_user.setattr("name", "python-shared-alt-d-user")?;
    bpy.getattr("context")?
        .getattr("collection")?
        .getattr("objects")?
        .call_method1("link", (&shared_user,))?;
    let shared_user_uid = shared_user.getattr("session_uid")?.extract::<i64>()?;
    let shared_mesh_uid = shared_user
        .getattr("data")?
        .getattr("session_uid")?
        .extract::<i64>()?;
    let shared_material = data
        .getattr("materials")?
        .call_method1("get", ("python-owned-material",))?;
    let shared_material_uid = shared_material.getattr("session_uid")?.extract::<i64>()?;
    let mixed_replacement: Value = serde_json::from_str(
        &module
            .getattr("create_gui_scene")?
            .call1((r#"{"schema":"blr-scene-commands-v1","objects":[{"kind":"cube","name":"shared-mixed-replacement"}]}"#,))?
            .extract::<String>()?,
    )
    .map_err(|error| PyAssertionError::new_err(format!("shared mixed replacement was invalid: {error}")))?;
    if mixed_replacement["schema"] != "blr-gui-scene-v2" || mixed_replacement["relinquished"] != 2 {
        return Err(PyAssertionError::new_err(format!(
            "Python lease replacement did not relinquish the shared mesh and material: {}",
            mixed_replacement["relinquished"]
        )));
    }
    ensure_shared_user_survived(
        &data,
        "python-shared-alt-d-user",
        shared_user_uid,
        shared_mesh_uid,
        shared_material_uid,
    )?;
    let mixed_reset_token = mixed_replacement["lease_token"]
        .as_str()
        .ok_or_else(|| PyAssertionError::new_err("shared mixed replacement omitted lease token"))?;
    let mixed_reset: Value = serde_json::from_str(
        &module
            .getattr("reset_gui_scene")?
            .call1((mixed_reset_token,))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!("shared mixed reset was invalid: {error}"))
    })?;
    if mixed_reset["removed"] != 1 || mixed_reset["relinquished"] != 0 {
        return Err(PyAssertionError::new_err(
            "reset after a relinquishing replacement did not remove only the Rust lease",
        ));
    }
    ensure_shared_user_survived(
        &data,
        "python-shared-alt-d-user",
        shared_user_uid,
        shared_mesh_uid,
        shared_material_uid,
    )?;
    remove_shared_user(
        py,
        &data,
        "python-shared-alt-d-user",
        shared_user_uid,
        shared_mesh_uid,
        shared_material_uid,
    )?;

    let clear_python: Value = serde_json::from_str(
        &module
            .getattr("run_python_gui_scene")?
            .call1((source,))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!("shared Clear scene was invalid: {error}"))
    })?;
    let clear_generated = data_object_by_name(py, "python-simple")?
        .ok_or_else(|| PyAssertionError::new_err("shared Clear generated object missing"))?;
    let clear_user = clear_generated.call_method0("copy")?;
    clear_user.setattr("name", "python-shared-clear-user")?;
    bpy.getattr("context")?
        .getattr("collection")?
        .getattr("objects")?
        .call_method1("link", (&clear_user,))?;
    let clear_user_uid = clear_user.getattr("session_uid")?.extract::<i64>()?;
    let clear_mesh_uid = clear_user
        .getattr("data")?
        .getattr("session_uid")?
        .extract::<i64>()?;
    let clear_material = data
        .getattr("materials")?
        .call_method1("get", ("python-owned-material",))?;
    let clear_material_uid = clear_material.getattr("session_uid")?.extract::<i64>()?;
    if clear_python["relinquished"] != 0 {
        return Err(PyAssertionError::new_err(
            "Python run without an active lease reported relinquished data",
        ));
    }
    let clear_reset_token = clear_python["lease_token"]
        .as_str()
        .ok_or_else(|| PyAssertionError::new_err("shared Clear result omitted lease token"))?;
    let clear_reset: Value = serde_json::from_str(
        &module
            .getattr("reset_gui_scene")?
            .call1((clear_reset_token,))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!("shared Clear reset was invalid: {error}"))
    })?;
    if clear_reset["schema"] != "blr-gui-reset-v2"
        || clear_reset["removed"] != 1
        || clear_reset["relinquished"] != 2
    {
        return Err(PyAssertionError::new_err(format!(
            "Python lease reset did not relinquish the shared mesh and material: {clear_reset}"
        )));
    }
    ensure_shared_user_survived(
        &data,
        "python-shared-clear-user",
        clear_user_uid,
        clear_mesh_uid,
        clear_material_uid,
    )?;
    remove_shared_user(
        py,
        &data,
        "python-shared-clear-user",
        clear_user_uid,
        clear_mesh_uid,
        clear_material_uid,
    )?;
    ensure_gui_round_trip_after_relinquish(module)?;

    let current_sentinel = data_object_by_name(py, "python-authoring-user-object")?
        .ok_or_else(|| PyAssertionError::new_err("final replacement removed the user object"))?;
    if current_sentinel.getattr("session_uid")?.extract::<i64>()? != sentinel_uid {
        return Err(PyAssertionError::new_err(
            "final replacement changed user object identity",
        ));
    }
    let remove_kwargs = PyDict::new(py);
    remove_kwargs.set_item("do_unlink", true)?;
    bpy.getattr("data")?.getattr("objects")?.call_method(
        "remove",
        (&sentinel,),
        Some(&remove_kwargs),
    )?;
    bpy.getattr("data")?
        .getattr("meshes")?
        .call_method1("remove", (&mesh,))?;
    ensure_inventory_unchanged(py, &baseline)?;
    if &install_context_fixture(py)? != expected_context {
        return Err(PyAssertionError::new_err(
            "Python lease checks could not restore caller context",
        ));
    }
    println!(
        "BLR_PYTHON_SCENE_BRIDGE_NATIVE examples=4 headless=passed gui=passed parity=names+order+world-positions+triangles+colors+bounds max-position-delta={max_position_delta:.8e} max-bounds-delta={max_bounds_delta:.8e} max-color-delta={max_color_delta:.8e} position-tolerance={POSITION_TOLERANCE:.1e} color-tolerance={COLOR_TOLERANCE:.1e} totals=headless:{total_parity_vertices}v/{total_parity_triangles}t gui:{total_parity_vertices}v/{total_parity_triangles}t [{}, {}, {}, {}] replacement=mixed-language diagnostics=traceback+stdout+stderr output-limit=65536 user-id=preserved shared-alt-d=preserved relinquished=2 by=replace+reset poisoned=no",
        parity_rows[0], parity_rows[1], parity_rows[2], parity_rows[3]
    );
    let _ = after_sentinel;
    Ok(())
}

/// Relinquishing shared data is a certain outcome, so the bridge stays usable afterwards.
fn ensure_gui_round_trip_after_relinquish(module: &Bound<'_, PyAny>) -> PyResult<()> {
    let created: Value = serde_json::from_str(
        &module
            .getattr("create_gui_scene")?
            .call1((r#"{"schema":"blr-scene-commands-v1","objects":[{"kind":"cube","name":"after-relinquish"}]}"#,))?
            .extract::<String>()?,
    )
    .map_err(|error| PyAssertionError::new_err(format!("post-relinquish create was invalid: {error}")))?;
    let token = created["lease_token"].as_str().ok_or_else(|| {
        PyAssertionError::new_err("post-relinquish create omitted its lease token")
    })?;
    let reset: Value = serde_json::from_str(
        &module
            .getattr("reset_gui_scene")?
            .call1((token,))?
            .extract::<String>()?,
    )
    .map_err(|error| {
        PyAssertionError::new_err(format!("post-relinquish reset was invalid: {error}"))
    })?;
    if created["relinquished"] != 0 || reset["removed"] != 1 || reset["relinquished"] != 0 {
        return Err(PyAssertionError::new_err(
            "GUI calls after relinquishing shared data did not round-trip",
        ));
    }
    Ok(())
}

fn ensure_shared_user_survived(
    data: &Bound<'_, PyAny>,
    object_name: &str,
    object_uid: i64,
    mesh_uid: i64,
    material_uid: i64,
) -> PyResult<()> {
    let object = data
        .getattr("objects")?
        .call_method1("get", (object_name,))?;
    let mesh = data_id_by_session_uid(&data.getattr("meshes")?, mesh_uid)?
        .ok_or_else(|| PyAssertionError::new_err("shared mesh was deleted during lease cleanup"))?;
    let material =
        data_id_by_session_uid(&data.getattr("materials")?, material_uid)?.ok_or_else(|| {
            PyAssertionError::new_err("shared material was deleted during lease cleanup")
        })?;
    if object.is_none()
        || object.getattr("session_uid")?.extract::<i64>()? != object_uid
        || object
            .getattr("data")?
            .getattr("session_uid")?
            .extract::<i64>()?
            != mesh_uid
        || mesh.getattr("vertices")?.len()? == 0
        || material.getattr("session_uid")?.extract::<i64>()? != material_uid
    {
        return Err(PyAssertionError::new_err(format!(
            "shared user object {object_name:?}, mesh, or material identity changed"
        )));
    }
    Ok(())
}

fn remove_shared_user(
    py: Python<'_>,
    data: &Bound<'_, PyAny>,
    object_name: &str,
    object_uid: i64,
    mesh_uid: i64,
    material_uid: i64,
) -> PyResult<()> {
    let objects = data.getattr("objects")?;
    let object = objects.call_method1("get", (object_name,))?;
    if object.is_none() || object.getattr("session_uid")?.extract::<i64>()? != object_uid {
        return Err(PyAssertionError::new_err(
            "shared user object changed before cleanup",
        ));
    }
    let kwargs = PyDict::new(py);
    kwargs.set_item("do_unlink", true)?;
    objects.call_method("remove", (&object,), Some(&kwargs))?;
    let meshes = data.getattr("meshes")?;
    let mesh = data_id_by_session_uid(&meshes, mesh_uid)?
        .ok_or_else(|| PyAssertionError::new_err("shared mesh missing after user removal"))?;
    meshes.call_method1("remove", (&mesh,))?;
    let materials = data.getattr("materials")?;
    let material = data_id_by_session_uid(&materials, material_uid)?
        .ok_or_else(|| PyAssertionError::new_err("shared material missing after mesh removal"))?;
    materials.call_method1("remove", (&material,))?;
    Ok(())
}

fn data_id_by_session_uid<'py>(
    collection: &Bound<'py, PyAny>,
    session_uid: i64,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    for item in collection.try_iter()? {
        let item = item?;
        if item.getattr("session_uid")?.extract::<i64>()? == session_uid {
            return Ok(Some(item));
        }
    }
    Ok(None)
}

fn data_object_by_name<'py>(py: Python<'py>, name: &str) -> PyResult<Option<Bound<'py, PyAny>>> {
    let object = py
        .import("bpy")?
        .getattr("data")?
        .getattr("objects")?
        .call_method1("get", (name,))?;
    Ok((!object.is_none()).then_some(object))
}

fn install_context_fixture(py: Python<'_>) -> PyResult<(Vec<usize>, Option<usize>)> {
    let bpy = py.import("bpy")?;
    let data_objects = bpy.getattr("data")?.getattr("objects")?;
    let objects = data_objects.try_iter()?.collect::<PyResult<Vec<_>>>()?;
    if objects.len() < 2 {
        return Err(PyAssertionError::new_err(
            "Blender factory scene must provide two existing objects for context restoration",
        ));
    }
    let context = bpy.getattr("context")?;
    for object in context.getattr("selected_objects")?.try_iter()? {
        object?.call_method1("select_set", (false,))?;
    }
    objects[0].call_method1("select_set", (true,))?;
    objects[1].call_method1("select_set", (true,))?;
    let view_layer_objects = context.getattr("view_layer")?.getattr("objects")?;
    view_layer_objects.setattr("active", &objects[0])?;
    context_identity(py)
}

fn context_identity(py: Python<'_>) -> PyResult<(Vec<usize>, Option<usize>)> {
    let context = py.import("bpy")?.getattr("context")?;
    let mut selected = context
        .getattr("selected_objects")?
        .try_iter()?
        .map(|object| object.map(|object| object.as_ptr() as usize))
        .collect::<PyResult<Vec<_>>>()?;
    selected.sort_unstable();
    let active = context
        .getattr("view_layer")?
        .getattr("objects")?
        .getattr("active")?;
    Ok((
        selected,
        (!active.is_none()).then(|| active.as_ptr() as usize),
    ))
}

fn ensure_context_unchanged(
    py: Python<'_>,
    expected: &(Vec<usize>, Option<usize>),
) -> PyResult<()> {
    let actual = context_identity(py)?;
    if &actual != expected {
        return Err(PyAssertionError::new_err(format!(
            "scene recipe changed selected/active object identities: expected {expected:?}, actual {actual:?}"
        )));
    }
    Ok(())
}

fn call_probe(module: &Bound<'_, PyAny>, size: f64) -> PyResult<(f64, usize, usize, usize)> {
    module.getattr("run_cube_probe")?.call1((size,))?.extract()
}

fn inventory(py: Python<'_>) -> PyResult<(Vec<i64>, Vec<i64>, Vec<i64>)> {
    let data = py.import("bpy")?.getattr("data")?;
    let objects = sorted_uids(&data.getattr("objects")?)?;
    let meshes = sorted_uids(&data.getattr("meshes")?)?;
    let materials = sorted_uids(&data.getattr("materials")?)?;
    Ok((objects, meshes, materials))
}

fn sorted_uids(collection: &Bound<'_, PyAny>) -> PyResult<Vec<i64>> {
    let mut uids = collection
        .try_iter()?
        .map(|item| item?.getattr("session_uid")?.extract::<i64>())
        .collect::<PyResult<Vec<_>>>()?;
    uids.sort_unstable();
    Ok(uids)
}

fn ensure_inventory_unchanged(
    py: Python<'_>,
    expected: &(Vec<i64>, Vec<i64>, Vec<i64>),
) -> PyResult<()> {
    let actual = inventory(py)?;
    if &actual != expected {
        return Err(PyAssertionError::new_err(format!(
            "recipe changed Blender object/mesh/material inventory: before ({}, {}, {}), after ({}, {}, {})",
            expected.0.len(),
            expected.1.len(),
            expected.2.len(),
            actual.0.len(),
            actual.1.len(),
            actual.2.len()
        )));
    }
    Ok(())
}

#[expect(
    clippy::float_cmp,
    reason = "Repeated scene snapshots must preserve exact color-channel values."
)]
fn ensure_scene_equivalent(expected: &Value, actual: &Value) -> PyResult<()> {
    let expected_objects = scene_objects(expected, "expected repeated scene")?;
    let actual_objects = scene_objects(actual, "actual repeated scene")?;
    if scene_schema(expected, "expected repeated scene")?
        != scene_schema(actual, "actual repeated scene")?
        || expected_objects.len() != actual_objects.len()
    {
        return Err(PyAssertionError::new_err(
            "repeated scene changed schema or object count",
        ));
    }
    for (object_index, (expected_object, actual_object)) in
        expected_objects.iter().zip(actual_objects).enumerate()
    {
        let expected_name = scene_name(expected_object, "expected", object_index)?;
        let actual_name = scene_name(actual_object, "actual", object_index)?;
        if expected_name != actual_name {
            return Err(PyAssertionError::new_err(format!(
                "repeated scene changed object {object_index} field name: expected {expected_name:?}, actual {actual_name:?}"
            )));
        }
        let expected_color = scene_array(
            expected_object,
            "color",
            &format!("expected repeated scene object {object_index}"),
        )?;
        let actual_color = scene_array(
            actual_object,
            "color",
            &format!("actual repeated scene object {object_index}"),
        )?;
        if expected_color.len() != 4 || actual_color.len() != 4 {
            return Err(PyAssertionError::new_err(format!(
                "repeated scene object {object_index} color must have four channels"
            )));
        }
        for (channel, (expected_value, actual_value)) in
            expected_color.iter().zip(actual_color).enumerate()
        {
            let expected_value = scene_number(
                expected_value,
                &format!("expected repeated scene object {object_index} color channel {channel}"),
            )?;
            let actual_value = scene_number(
                actual_value,
                &format!("actual repeated scene object {object_index} color channel {channel}"),
            )?;
            if expected_value != actual_value {
                return Err(PyAssertionError::new_err(format!(
                    "repeated scene changed object {object_index} color channel {channel}: {expected_value} vs {actual_value}"
                )));
            }
        }
        let expected_triangles = canonical_triangles(&expected_object["triangles"])?;
        let actual_triangles = canonical_triangles(&actual_object["triangles"])?;
        if expected_triangles != actual_triangles {
            return Err(PyAssertionError::new_err(format!(
                "repeated scene changed object {object_index} triangle connectivity: expected {expected_triangles:?}, actual {actual_triangles:?}"
            )));
        }
        let expected_positions = scene_array(
            expected_object,
            "positions",
            &format!("expected repeated scene object {object_index}"),
        )?;
        let actual_positions = scene_array(
            actual_object,
            "positions",
            &format!("actual repeated scene object {object_index}"),
        )?;
        if expected_positions.len() != actual_positions.len() {
            return Err(PyAssertionError::new_err(format!(
                "repeated scene changed object {object_index} vertex count"
            )));
        }
        for (vertex_index, (expected_point, actual_point)) in
            expected_positions.iter().zip(actual_positions).enumerate()
        {
            let expected_point = scene_point3(
                expected_point,
                &format!("expected repeated scene object {object_index} vertex {vertex_index}"),
            )?;
            let actual_point = scene_point3(
                actual_point,
                &format!("actual repeated scene object {object_index} vertex {vertex_index}"),
            )?;
            for axis in 0..3 {
                let expected_value = expected_point[axis];
                let actual_value = actual_point[axis];
                if (expected_value - actual_value).abs() > POSITION_TOLERANCE {
                    return Err(PyAssertionError::new_err(format!(
                        "repeated scene changed object {object_index} vertex {vertex_index} axis {axis}: {expected_value} vs {actual_value}"
                    )));
                }
            }
        }
    }
    Ok(())
}

#[derive(Debug, PartialEq)]
struct SceneParity {
    max_position_delta: f64,
    max_color_delta: f64,
    max_bounds_delta: f64,
    total_vertices: usize,
    total_triangles: usize,
}

#[expect(
    clippy::too_many_lines,
    reason = "one check compares every Python and Rust scene measurement in sequence"
)]
fn ensure_python_scene_parity(
    name: &str,
    expected: &Value,
    actual: &Value,
) -> PyResult<SceneParity> {
    let expected_objects = scene_objects(expected, &format!("{name} Rust scene"))?;
    let actual_objects = scene_objects(actual, &format!("{name} Python scene"))?;
    if scene_schema(expected, &format!("{name} Rust scene"))? != "blr-scene-v1"
        || scene_schema(actual, &format!("{name} Python scene"))? != "blr-scene-v1"
        || expected_objects.len() != actual_objects.len()
    {
        return Err(PyAssertionError::new_err(format!(
            "{name} Rust/Python scene schema or object count differs"
        )));
    }
    let mut max_position_delta = 0.0f64;
    let mut max_color_delta = 0.0f64;
    let mut max_bounds_delta = 0.0f64;
    let mut total_vertices = 0usize;
    let mut total_triangles = 0usize;
    for (object_index, (reference, candidate)) in
        expected_objects.iter().zip(actual_objects).enumerate()
    {
        let reference_name = scene_name(reference, "Rust", object_index)?;
        let candidate_name = scene_name(candidate, "Python", object_index)?;
        if reference_name != candidate_name {
            return Err(PyAssertionError::new_err(format!(
                "{name} object order/name differs at {object_index}: {reference_name:?} vs {candidate_name:?}"
            )));
        }
        let reference_color = scene_array(
            reference,
            "color",
            &format!("{name} Rust object {object_index}"),
        )?;
        let candidate_color = scene_array(
            candidate,
            "color",
            &format!("{name} Python object {object_index}"),
        )?;
        if reference_color.len() != 4 || candidate_color.len() != 4 {
            return Err(PyAssertionError::new_err(format!(
                "{name} object {object_index} color does not have four channels"
            )));
        }
        for (channel, (reference_value, candidate_value)) in
            reference_color.iter().zip(candidate_color).enumerate()
        {
            let reference_value = scene_number(
                reference_value,
                &format!("{name} Rust object {object_index} color channel {channel}"),
            )?;
            let candidate_value = scene_number(
                candidate_value,
                &format!("{name} Python object {object_index} color channel {channel}"),
            )?;
            let delta = (reference_value - candidate_value).abs();
            max_color_delta = max_color_delta.max(delta);
            if delta > COLOR_TOLERANCE {
                return Err(PyAssertionError::new_err(format!(
                    "{name} object {object_index} color channel {channel} delta {delta} exceeds {COLOR_TOLERANCE}"
                )));
            }
        }
        let reference_triangles = canonical_triangles(&reference["triangles"])?;
        let candidate_triangles = canonical_triangles(&candidate["triangles"])?;
        if reference_triangles != candidate_triangles {
            return Err(PyAssertionError::new_err(format!(
                "{name} object {object_index} triangle connectivity differs"
            )));
        }
        let reference_positions = scene_array(
            reference,
            "positions",
            &format!("{name} Rust object {object_index}"),
        )?;
        let candidate_positions = scene_array(
            candidate,
            "positions",
            &format!("{name} Python object {object_index}"),
        )?;
        if reference_positions.len() != candidate_positions.len() {
            return Err(PyAssertionError::new_err(format!(
                "{name} object {object_index} vertex count differs"
            )));
        }
        total_vertices += reference_positions.len();
        total_triangles += reference_triangles.len();
        let mut reference_min = [f64::INFINITY; 3];
        let mut reference_max = [f64::NEG_INFINITY; 3];
        let mut candidate_min = [f64::INFINITY; 3];
        let mut candidate_max = [f64::NEG_INFINITY; 3];
        for (vertex_index, (reference_point, candidate_point)) in reference_positions
            .iter()
            .zip(candidate_positions)
            .enumerate()
        {
            let reference_point = scene_point3(
                reference_point,
                &format!("{name} Rust object {object_index} vertex {vertex_index}"),
            )?;
            let candidate_point = scene_point3(
                candidate_point,
                &format!("{name} Python object {object_index} vertex {vertex_index}"),
            )?;
            for axis in 0..3 {
                let reference_value = reference_point[axis];
                let candidate_value = candidate_point[axis];
                let delta = (reference_value - candidate_value).abs();
                max_position_delta = max_position_delta.max(delta);
                if delta > POSITION_TOLERANCE {
                    return Err(PyAssertionError::new_err(format!(
                        "{name} object {object_index} vertex {vertex_index} axis {axis} delta {delta} exceeds {POSITION_TOLERANCE}"
                    )));
                }
                reference_min[axis] = reference_min[axis].min(reference_value);
                reference_max[axis] = reference_max[axis].max(reference_value);
                candidate_min[axis] = candidate_min[axis].min(candidate_value);
                candidate_max[axis] = candidate_max[axis].max(candidate_value);
            }
        }
        for axis in 0..3 {
            for delta in [
                (reference_min[axis] - candidate_min[axis]).abs(),
                (reference_max[axis] - candidate_max[axis]).abs(),
            ] {
                max_bounds_delta = max_bounds_delta.max(delta);
                if delta > POSITION_TOLERANCE {
                    return Err(PyAssertionError::new_err(format!(
                        "{name} object {object_index} axis {axis} bound delta {delta} exceeds {POSITION_TOLERANCE}"
                    )));
                }
            }
        }
    }
    Ok(SceneParity {
        max_position_delta,
        max_color_delta,
        max_bounds_delta,
        total_vertices,
        total_triangles,
    })
}

fn scene_objects<'a>(scene: &'a Value, label: &str) -> PyResult<&'a [Value]> {
    scene["objects"]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| PyAssertionError::new_err(format!("{label} is missing its objects array")))
}

fn scene_schema<'a>(scene: &'a Value, label: &str) -> PyResult<&'a str> {
    scene["schema"]
        .as_str()
        .ok_or_else(|| PyAssertionError::new_err(format!("{label} is missing its schema string")))
}

fn scene_name<'a>(object: &'a Value, side: &str, object_index: usize) -> PyResult<&'a str> {
    object["name"].as_str().ok_or_else(|| {
        PyAssertionError::new_err(format!(
            "{side} scene object {object_index} is missing its name string"
        ))
    })
}

fn scene_array<'a>(object: &'a Value, field: &str, label: &str) -> PyResult<&'a [Value]> {
    object[field]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| PyAssertionError::new_err(format!("{label} is missing its {field} array")))
}

fn scene_number(value: &Value, label: &str) -> PyResult<f64> {
    value
        .as_f64()
        .filter(|number| number.is_finite())
        .ok_or_else(|| PyAssertionError::new_err(format!("{label} is not a finite number")))
}

fn scene_point3(value: &Value, label: &str) -> PyResult<[f64; 3]> {
    let coordinates = value
        .as_array()
        .ok_or_else(|| PyAssertionError::new_err(format!("{label} is not a coordinate array")))?;
    if coordinates.len() != 3 {
        return Err(PyAssertionError::new_err(format!(
            "{label} has {} coordinates; expected 3",
            coordinates.len()
        )));
    }
    Ok([
        scene_number(&coordinates[0], &format!("{label} x coordinate"))?,
        scene_number(&coordinates[1], &format!("{label} y coordinate"))?,
        scene_number(&coordinates[2], &format!("{label} z coordinate"))?,
    ])
}

fn canonical_triangles(value: &Value) -> PyResult<Vec<[u64; 3]>> {
    let mut triangles = value
        .as_array()
        .ok_or_else(|| PyAssertionError::new_err("missing triangle array"))?
        .iter()
        .map(|triangle| {
            let corners = triangle
                .as_array()
                .ok_or_else(|| PyAssertionError::new_err("malformed triangle"))?;
            if corners.len() != 3 {
                return Err(PyAssertionError::new_err(
                    "triangle must have three indices",
                ));
            }
            Ok([
                corners[0]
                    .as_u64()
                    .ok_or_else(|| PyAssertionError::new_err("invalid triangle index"))?,
                corners[1]
                    .as_u64()
                    .ok_or_else(|| PyAssertionError::new_err("invalid triangle index"))?,
                corners[2]
                    .as_u64()
                    .ok_or_else(|| PyAssertionError::new_err("invalid triangle index"))?,
            ])
        })
        .collect::<PyResult<Vec<_>>>()?;
    triangles.sort_unstable();
    Ok(triangles)
}

fn ensure_outward_winding(object: &Value) -> PyResult<()> {
    let positions = object["positions"]
        .as_array()
        .ok_or_else(|| PyAssertionError::new_err("missing positions"))?
        .iter()
        .enumerate()
        .map(|(index, point)| scene_point3(point, &format!("cube vertex {index}")))
        .collect::<PyResult<Vec<_>>>()?;
    if positions.is_empty() {
        return Err(PyAssertionError::new_err("cube has no positions"));
    }
    let triangles = object["triangles"]
        .as_array()
        .ok_or_else(|| PyAssertionError::new_err("missing triangles"))?;
    let count = f64::from(u32::try_from(positions.len()).map_err(|_| {
        PyAssertionError::new_err("cube vertex count exceeds the winding-check limit")
    })?);
    let center = array::from_fn::<_, 3, _>(|axis| {
        positions.iter().map(|point| point[axis]).sum::<f64>() / count
    });
    for (triangle_index, triangle) in triangles.iter().enumerate() {
        let indices = triangle
            .as_array()
            .filter(|indices| indices.len() == 3)
            .ok_or_else(|| {
                PyAssertionError::new_err(format!("cube triangle {triangle_index} is malformed"))
            })?;
        let points = indices
            .iter()
            .enumerate()
            .map(|(corner, index)| {
                let index = index.as_u64().ok_or_else(|| {
                    PyAssertionError::new_err(format!(
                        "cube triangle {triangle_index} corner {corner} is not an unsigned index"
                    ))
                })?;
                let index = usize::try_from(index).map_err(|_| {
                    PyAssertionError::new_err(format!(
                        "cube triangle {triangle_index} corner {corner} index is too large"
                    ))
                })?;
                positions.get(index).copied().ok_or_else(|| {
                    PyAssertionError::new_err(format!(
                        "cube triangle {triangle_index} corner {corner} index {index} is out of range"
                    ))
                })
            })
            .collect::<PyResult<Vec<_>>>()?;
        let points: [[f64; 3]; 3] = points.try_into().map_err(|_| {
            PyAssertionError::new_err(format!("cube triangle {triangle_index} is malformed"))
        })?;
        let ab = array::from_fn::<_, 3, _>(|axis| points[1][axis] - points[0][axis]);
        let ac = array::from_fn::<_, 3, _>(|axis| points[2][axis] - points[0][axis]);
        let normal = [
            ab[1] * ac[2] - ab[2] * ac[1],
            ab[2] * ac[0] - ab[0] * ac[2],
            ab[0] * ac[1] - ab[1] * ac[0],
        ];
        let triangle_center = array::from_fn::<_, 3, _>(|axis| {
            (points[0][axis] + points[1][axis] + points[2][axis]) / 3.0
        });
        let outward = (0..3)
            .map(|axis| normal[axis] * (triangle_center[axis] - center[axis]))
            .sum::<f64>();
        if !outward.is_finite() || outward <= 0.0 {
            return Err(PyAssertionError::new_err(format!(
                "cube {:?} triangle winding is not outward in world coordinates (dot={outward})",
                object["name"].as_str().unwrap_or("<unnamed>")
            )));
        }
    }
    Ok(())
}

fn ensure_translated_cube(object: &Value) -> PyResult<()> {
    let positions = object["positions"]
        .as_array()
        .ok_or_else(|| PyAssertionError::new_err("missing positions"))?;
    if positions.len() != 8 {
        return Err(PyAssertionError::new_err(
            "translated cube snapshot did not contain eight vertices",
        ));
    }
    for x in [1.5, 2.5] {
        for y in [-0.5, 0.5] {
            for z in [-0.5, 0.5] {
                let found = positions
                    .iter()
                    .filter(|point| {
                        [x, y, z].iter().enumerate().all(|(axis, expected)| {
                            point[axis]
                                .as_f64()
                                .is_some_and(|actual| (actual - expected).abs() <= 1.0e-5)
                        })
                    })
                    .count();
                if found != 1 {
                    return Err(PyAssertionError::new_err(format!(
                        "world-space translated cube corner {x}, {y}, {z} appeared {found} times"
                    )));
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod scene_qualification_tests {
    use super::{
        PyResult, Python, SceneParity, Value, ensure_python_scene_parity, ensure_scene_equivalent,
    };
    use serde_json::json;
    use std::fmt::Debug;

    fn with_python<T>(test: impl FnOnce(Python<'_>) -> T) -> T {
        Python::initialize();
        Python::attach(test)
    }

    fn sample_scene() -> Value {
        json!({
            "schema": "blr-scene-v1",
            "objects": [{
                "name": "sample",
                "color": [0.2, 0.4, 0.8, 1.0],
                "positions": [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
                "triangles": [[0, 1, 2]]
            }]
        })
    }

    fn assert_assertion_error(result: PyResult<impl Debug>, expected: &str) {
        let error = result.expect_err("malformed scene should fail qualification");
        let message = error.to_string();
        assert!(
            message.contains(expected),
            "expected error containing {expected:?}, got {message:?}"
        );
    }

    #[test]
    fn scene_parity_accepts_valid_matching_scene() {
        with_python(|_| {
            let scene = sample_scene();
            assert_eq!(
                ensure_python_scene_parity("fixture", &scene, &scene)
                    .expect("valid matching scene passes parity"),
                SceneParity {
                    max_position_delta: 0.0,
                    max_color_delta: 0.0,
                    max_bounds_delta: 0.0,
                    total_vertices: 3,
                    total_triangles: 1,
                }
            );
            ensure_scene_equivalent(&scene, &scene)
                .expect("valid repeated scene remains equivalent");
        });
    }

    #[test]
    fn scene_parity_rejects_two_missing_object_arrays() {
        with_python(|_| {
            let expected = json!({"schema":"blr-scene-v1"});
            let actual = expected.clone();
            assert_assertion_error(
                ensure_python_scene_parity("fixture", &expected, &actual),
                "Rust scene is missing its objects array",
            );
            assert_assertion_error(
                ensure_scene_equivalent(&expected, &actual),
                "expected repeated scene is missing its objects array",
            );
        });
    }

    #[test]
    fn scene_parity_rejects_nonnumeric_color_and_coordinate() {
        with_python(|_| {
            let expected = sample_scene();
            let mut actual = expected.clone();
            actual["objects"][0]["color"][2] = json!("blue");
            assert_assertion_error(
                ensure_python_scene_parity("fixture", &expected, &actual),
                "Python object 0 color channel 2 is not a finite number",
            );

            let mut actual = expected.clone();
            actual["objects"][0]["positions"][1][0] = json!("x");
            assert_assertion_error(
                ensure_python_scene_parity("fixture", &expected, &actual),
                "fixture Python object 0 vertex 1 x coordinate is not a finite number",
            );
        });
    }

    #[test]
    fn scene_parity_rejects_wrong_coordinate_dimensions() {
        with_python(|_| {
            let expected = sample_scene();
            let mut actual = expected.clone();
            actual["objects"][0]["positions"][1] = json!([1.0, 0.0]);
            assert_assertion_error(
                ensure_python_scene_parity("fixture", &expected, &actual),
                "fixture Python object 0 vertex 1 has 2 coordinates; expected 3",
            );
            assert_assertion_error(
                ensure_scene_equivalent(&expected, &actual),
                "actual repeated scene object 0 vertex 1 has 2 coordinates; expected 3",
            );
        });
    }
}
