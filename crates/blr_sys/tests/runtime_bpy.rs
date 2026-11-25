//! Runtime proof that the generated `blr_sys` bindings actually EXECUTE against a
//! real, embedded `bpy` — not merely that they compile.
//!
//! Unlike the `cr*` tests (which are compile-only `#[expect(unused)]` functions that
//! are never run), this test embeds the bundled `CPython` interpreter via an explicit
//! `Python::initialize()` call (auto-initialize is deliberately off — pyo3's build
//! script refuses it against Blender's static-only `libpython3.13.a`), imports
//! Blender's `bpy`, and reads REAL values from the
//! factory-startup scene THROUGH the generated typed API: newtypes, supertrait
//! accessor methods, the generic `PyCollection<Element>` wrapper, generated enum
//! mirrors, and the checked `try_downcast`.
//!
//! It must be run inside the Ubuntu 24.04 container that holds the `bpy` runtime,
//! with pyo3 pointed at Blender's bundled python (see the run command in the task
//! report). Every value read is PRINTED and ASSERTED.
#![cfg(feature = "python")]

use pyo3::{PyResult, Python};

// Crate-root infrastructure: the generic collection wrapper and the universal base
// trait that carries `try_downcast`.
use blr_sys::PyCollection;
// Module-level free function `bpy::data` (mirrors `bpy.data`).
use blr_sys::bpy;
// Generated newtypes, supertrait accessor traits, and enum mirrors. The `*Methods`
// traits must be in scope for their default-bodied accessors to be callable.
use blr_sys::bpy::types::{BlendData, ID, Mesh, Object, Object_mode, Object_type};

#[test]
#[ignore = "requires a live bpy 5.2 runtime; run with `--ignored` inside the bpy container"]
fn runtime_bpy_typed_reads() {
    // Explicitly embed + initialize the bundled interpreter. (We cannot rely on the
    // `auto-initialize` feature: pyo3's build script refuses it against Blender's
    // static-only `libpython3.13.a`. `Python::initialize` is the supported manual
    // entry point — formerly `prepare_freethreaded_python`.)
    Python::initialize();
    Python::attach(|py| {
        run(py).expect("typed runtime reads against real bpy must succeed");
    });
}

#[allow(
    clippy::float_cmp,
    reason = "the factory-startup cube sits exactly at the origin, so exact equality holds"
)]
fn run(py: Python<'_>) -> PyResult<()> {
    use blr_sys::PyObjectBase;
    use blr_sys::bpy::types::{BlendDataMethods, IDMethods, MeshMethods, ObjectMethods};
    use pyo3::types::PyAnyMethods;

    println!("\n================ blr_sys RUNTIME PROOF (real bpy) ================");

    // --- 0. Cross-check (NOT through generated bindings): `bpy.app` is a special
    // module, not an RNA `bpy.types.*` struct, so it is intentionally absent from the
    // generated bindings. Read it via direct getattr to anchor the running version.
    let bpy_mod = py.import("bpy")?;
    let app = bpy_mod.getattr("app")?;
    let version_string: String = app.getattr("version_string")?.extract()?;
    let app_version: (u64, u64, u64) = app.getattr("version")?.extract()?;
    println!("[cross-check] bpy.app.version_string = {version_string:?}");
    println!("[cross-check] bpy.app.version        = {app_version:?}");
    let (major, minor, _) = blr_sys::BLENDER_VERSION;
    let expected_prefix = format!("{major}.{minor}.");
    assert!(
        version_string.starts_with(&expected_prefix),
        "expected Blender {major}.{minor}.x, got {version_string:?}"
    );
    assert_eq!(
        app_version,
        blr_sys::BLENDER_VERSION,
        "generated bindings version"
    );

    // --- 1. TYPED scalar/array read: `bpy.data` -> `BlendData` newtype, then the
    // generated `BlendData::version` accessor returns a typed `[i64; 3]`. (This is
    // the .blend *file* version the startup scene was saved with, distinct from the
    // running app version above.)
    let data: BlendData = bpy::data(py)?;
    let data_version: [i64; 3] = data.version(py)?;
    println!("[typed]  BlendData::version (file version) = {data_version:?}");
    assert_eq!(data_version[0], 5, "major file version should be 5");

    // --- 2. TYPED COLLECTION: `BlendData::objects` returns the generic
    // `PyCollection<Object>` wrapper (NOT a plain Vec). Exercise len / is_empty /
    // string-keyed __getitem__ / element-typed __iter__.
    let objects: PyCollection<Object> = data.objects(py)?;
    let n: usize = objects.len(py)?;
    let empty: bool = objects.is_empty(py)?;
    println!("[typed]  bpy.data.objects.len = {n}, is_empty = {empty}");
    assert_eq!(n, 3, "factory-startup scene has Cube, Camera, Light");
    assert!(!empty, "is_empty must agree with len = {n}");

    let mut names: Vec<String> = objects
        .iter(py)?
        .into_iter()
        .map(|o| o.name(py))
        .collect::<PyResult<_>>()?;
    names.sort();
    println!("[typed]  object names (via Object::name) = {names:?}");
    assert_eq!(names, vec!["Camera", "Cube", "Light"], "startup objects");

    // --- 3. TYPED string-keyed lookup + property reads on the resulting newtype.
    let cube: Object = objects
        .get_by_key(py, "Cube")?
        .expect("'Cube' must be present in the startup scene");
    let cube_name: String = cube.name(py)?; // IDMethods::name
    let cube_loc: [f64; 3] = cube.location(py)?; // ObjectMethods::location -> [f64;3]
    println!("[typed]  cube.name = {cube_name:?}, cube.location = {cube_loc:?}");
    assert_eq!(
        cube_name, "Cube",
        "the object looked up by key 'Cube' must be named Cube"
    );
    assert_eq!(
        cube_loc,
        [0.0, 0.0, 0.0],
        "the startup cube must sit at the world origin"
    );

    // --- 4. TYPED ENUM mirrors (generated `Object_type` / `Object_mode`).
    //
    // Blender RNA enum properties return strings such as 'MESH' and 'OBJECT', not
    // instances of a `bpy.types.Object_type` class. Check the enum's wire conversions
    // against those genuine strings, then exercise the generated property accessors
    // below to guard the corrected string-first extraction behavior.
    let cube_any = cube.__pyo3_obj().bind(py);
    let type_str: String = cube_any.getattr("type")?.extract()?;
    let mode_str: String = cube_any.getattr("mode")?.extract()?;
    println!("[typed-enum] raw bpy strings: cube.type = {type_str:?}, cube.mode = {mode_str:?}");

    let cube_type: Object_type = Object_type::from_py_name(&type_str)?;
    let cube_mode: Object_mode = Object_mode::from_py_name(&mode_str)?;
    println!("[typed-enum] generated from_py_name -> type = {cube_type:?}, mode = {cube_mode:?}");
    assert_eq!(cube_type, Object_type::Mesh, "type parses");
    assert_eq!(cube_mode, Object_mode::Object, "mode parses");
    // Round-trip back to the wire value through the generated `as_py_name`.
    assert_eq!(cube_type.as_py_name(), "MESH", "type wire name");
    assert_eq!(cube_mode.as_py_name(), "OBJECT", "mode wire name");

    // FIXED: the generated `Object::type` / `Object::mode` accessors now read RNA enum
    // properties directly (string-first `FromPyObject` + Python-enum-instance fallback),
    // returning the typed enum mirror — no more AttributeError on `bpy.types.Object_type`.
    let accessor_type: Object_type = cube.r#type(py)?;
    let accessor_mode: Object_mode = cube.mode(py)?;
    println!(
        "[typed-enum] accessor: cube.type() = {accessor_type:?}, cube.mode() = {accessor_mode:?}"
    );
    assert_eq!(accessor_type, Object_type::Mesh, "typed type accessor");
    assert_eq!(accessor_mode, Object_mode::Object, "typed mode accessor");

    // --- 5. CHECKED DOWNCAST: `Object::data` returns the base `ID` newtype; the
    // generic `try_downcast::<Mesh>` (isinstance-checked) narrows it to the concrete
    // `Mesh`, on which more typed accessors (name + two sub-collections) read real
    // geometry counts.
    let id: ID = cube
        .data(py)?
        .expect("the Cube object must carry a data block");
    let mesh: Mesh = id
        .try_downcast::<Mesh>(py)?
        .expect("the Cube's data block must downcast to Mesh");
    let mesh_name: String = mesh.name(py)?;
    let vertices: usize = mesh.vertices(py)?.len(py)?; // PyCollection<MeshVertex>
    let polygons: usize = mesh.polygons(py)?.len(py)?; // PyCollection<MeshPolygon>
    println!(
        "[downcast] ID -> Mesh OK; mesh.name = {mesh_name:?}, vertices = {vertices}, polygons = {polygons}"
    );
    assert_eq!(mesh_name, "Cube", "cube mesh data name");
    assert_eq!(vertices, 8, "a default cube mesh has 8 vertices");
    assert_eq!(polygons, 6, "a default cube mesh has 6 faces");

    // Negative downcast: the mesh is NOT an Object, so the checked downcast must
    // cleanly return None (proves the isinstance gate, not a blind reinterpret).
    let not_object: Option<Object> = mesh.try_downcast::<Object>(py)?;
    println!(
        "[downcast] Mesh.try_downcast::<Object>() = {:?} (expected None)",
        not_object.is_some()
    );
    assert!(
        not_object.is_none(),
        "a Mesh must not masquerade as an Object"
    );

    println!("================ ALL TYPED RUNTIME READS PASSED ================\n");
    Ok(())
}
