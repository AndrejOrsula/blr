//! Private scene bridge for the browser demo. It adds `run_cube_probe(size)` and
//! `run_scene(json_text)` to the `_blr_browser_probe` built-in module through the `blr` hand
//! layer. The bridge exposes only these bounded operations, not the full native `blr` API. See
//! `README.md` for lifecycle and qualification limits.

use blr::prelude::{
    BlenderSession, MeshPrimitive, Object, ObjectExt, ObjectPrimitivesExt, PrimitiveFill,
    PrimitivePlacement, PrimitiveUvs, PyTypeMarker, SessionAccess, TorusRadii,
};
use blr::raw::blr_sys::PyObjectBase;
use blr::raw::pyo3::exceptions::PyRuntimeError;
use blr::raw::pyo3::prelude::{Bound, Py, PyAny, PyErr, PyModule, PyResult, Python};
use blr::raw::pyo3::types::{PyAnyMethods, PyDict, PyDictMethods, PyList};
use blr::raw::pyo3::{
    create_exception, ffi, pyclass, pyfunction, pymethods, pymodule, wrap_pyfunction,
};
use blr::types::{MeshCoordinateSpace, MeshSnapshot, MeshSnapshotOptions, MeshSnapshotSource};
use blr::{BlError, BlResult};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::ffi::CStr;
use std::fmt::Display;
use std::panic::AssertUnwindSafe;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::ThreadId;
use std::{panic, thread};

const MODULE_NAME: &CStr = c"_blr_browser_probe";
const MIN_CUBE_SIZE: f64 = 0.1;
const MAX_CUBE_SIZE: f64 = 4.0;
const GEOMETRY_TOLERANCE: f32 = 1.0e-5;
const MAX_PYTHON_SOURCE: usize = 256 * 1024;
const MAX_PYTHON_OUTPUT: usize = 64 * 1024;
const MAX_PYTHON_CREATED_IDS: usize = 4096;

create_exception!(
    _blr_browser_probe,
    GuiRuntimeUncertainError,
    PyRuntimeError,
    "Raised when cleanup, context restoration, lease-state access or an earlier poisoned operation leaves GUI scene state uncertain; stop Rust bridge dispatch."
);

static MODULE_REGISTERED: AtomicBool = AtomicBool::new(false);
static RUNTIME_CLEANUP_UNCERTAIN: AtomicBool = AtomicBool::new(false);
static NEXT_GUI_LEASE_TOKEN: AtomicU64 = AtomicU64::new(1);
static GUI_LEASE_EPOCH: AtomicU64 = AtomicU64::new(1);
static GUI_OPERATION_ACTIVE: AtomicBool = AtomicBool::new(false);
static GUI_LEASE: Mutex<Option<GuiLease>> = Mutex::new(None);
static MODULE_OWNER_THREAD: Mutex<Option<ThreadId>> = Mutex::new(None);

/// Registers this built-in module before Blender initializes its existing Python interpreter.
///
/// Call this function from the upstream startup shim before `Py_Initialize`. It returns zero on
/// success and -1 on failure; it does not initialize Python or create another interpreter.
///
/// # Safety
///
/// Call exactly once, serially, before Python initialization. `CPython` inittab registration is a
/// process-startup operation and is not safe to race with another registration or interpreter
/// initialization.
// SAFETY: The C startup shim calls this exact unmangled symbol; the final link must contain no
// conflicting definition of `blr_browser_probe_register`.
#[unsafe(no_mangle)]
// SAFETY: The C ABI body accepts no foreign pointers, dereferences none, and catches Rust unwinds
// before returning. The caller must uphold the documented process-wide startup ordering; the
// initialized-state and duplicate-registration checks cannot synchronize with an external
// concurrent `Py_Initialize` call.
pub unsafe extern "C" fn blr_browser_probe_register() -> i32 {
    panic::catch_unwind(AssertUnwindSafe(register_module)).unwrap_or(-1)
}

fn register_module() -> i32 {
    // SAFETY: The pinned PyO3 FFI declaration has no pointer arguments; the host supplies the
    // matching CPython ABI, and the exported hook's caller serializes this startup query against
    // interpreter initialization.
    if unsafe { ffi::Py_IsInitialized() } != 0 {
        return -1;
    }
    let Ok(mut owner_thread) = MODULE_OWNER_THREAD.lock() else {
        return -1;
    };
    if MODULE_REGISTERED.swap(true, Ordering::AcqRel) {
        return -1;
    }

    // SAFETY: `MODULE_NAME` is a static, NUL-terminated `CStr`; the callback's ABI and return type
    // match PyO3's generated initializer for `_blr_browser_probe`. The initialized-state check above
    // and the caller's serialized pre-initialization contract satisfy CPython's inittab timing rule.
    let result =
        unsafe { ffi::PyImport_AppendInittab(MODULE_NAME.as_ptr(), Some(init_probe_module)) };
    if result != 0 {
        MODULE_REGISTERED.store(false, Ordering::Release);
    } else {
        *owner_thread = Some(thread::current().id());
    }
    result
}

// SAFETY: PyO3 0.30.1's `#[pymodule]` expansion for `_blr_browser_probe` exports this exact
// `extern "C" fn() -> *mut PyObject` initializer. The final binary must link that definition and
// the compatible CPython ABI required by this bridge.
unsafe extern "C" {
    #[link_name = "PyInit__blr_browser_probe"]
    fn init_probe_module() -> *mut ffi::PyObject;
}

/// Runs the bounded cube recipe in Blender's initialized Python runtime.
///
/// Run this call on the thread that owns Blender's Python interpreter. The recipe accepts sizes
/// from 0.1 through 4.0 Blender units. It creates one cube, validates an owned mesh snapshot,
/// removes that exact object through the safe `blr` API, then removes its unused mesh data by
/// verified `session_uid`. It returns `(size, vertices, edges, triangles)` only after both cleanup
/// postconditions succeed.
#[pyfunction]
fn run_cube_probe(py: Python<'_>, size: f64) -> PyResult<(f64, usize, usize, usize)> {
    match panic::catch_unwind(AssertUnwindSafe(|| run_cube_probe_inner(py, size))) {
        Ok(result) => result
            .map(|report| (report.size, report.vertices, report.edges, report.triangles))
            .map_err(Into::into),
        Err(payload) => Err(PyRuntimeError::new_err(format!(
            "cube probe panicked: {}",
            panic_message(payload.as_ref()),
        ))),
    }
}

fn run_cube_probe_inner(py: Python<'_>, size: f64) -> BlResult<CubeReport> {
    ensure_cleanup_certain()?;
    let session = BlenderSession::from_attached(py)?;
    run_cube_recipe(&session, size)
}

/// Measurements the cube recipe captured before removing the cube.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CubeReport {
    /// The accepted cube size in Blender units.
    pub size: f64,
    /// Vertex count of the observed mesh snapshot.
    pub vertices: usize,
    /// Edge count of the observed mesh snapshot.
    pub edges: usize,
    /// Triangle count of the observed mesh snapshot.
    pub triangles: usize,
}

/// Executes the validated cube recipe from an initialized session.
///
/// # Errors
///
/// Returns an error when an earlier cube cleanup was uncertain, `size` is outside the accepted
/// range, Blender rejects the creation or snapshot, the observed geometry differs from a cube,
/// or cleanup fails; a cleanup failure after an earlier error is reported with both errors.
pub fn run_cube_recipe(session: &BlenderSession, size: f64) -> BlResult<CubeReport> {
    ensure_cleanup_certain()?;
    validate_cube_size(size)?;
    session.with_python(|access| {
        let py = access.raw_python();
        let target = CubeTarget::capture(py)?;
        let cube = create_cube(access, size)?;
        let identity = catch_panic("cube identity capture panicked", || {
            cube_identity(py, &cube)
        });
        let observation = observe_identified_cube(access, &cube, identity.as_ref(), &target, size);
        let cleanup = catch_panic(
            "cube object or mesh cleanup panicked; deletion state may be uncertain",
            || cleanup_cube(cube, access, identity.as_ref().ok().copied(), &target),
        );
        if cleanup.is_err() {
            RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
        }
        with_cleanup(observation, cleanup)
    })
}

/// Refuses new work after a cube cleanup whose outcome could not be proven.
fn ensure_cleanup_certain() -> BlResult<()> {
    if RUNTIME_CLEANUP_UNCERTAIN.load(Ordering::Acquire) {
        return Err(BlError::DependencyError(
            "a previous cube cleanup was uncertain; restart the Blender process before another probe"
                .to_owned(),
        ));
    }
    Ok(())
}

fn validate_cube_size(size: f64) -> BlResult<()> {
    if size.is_finite() && (MIN_CUBE_SIZE..=MAX_CUBE_SIZE).contains(&size) {
        return Ok(());
    }
    Err(BlError::ValueError(format!(
        "cube size must be finite and within {MIN_CUBE_SIZE}..={MAX_CUBE_SIZE}; got {size:?}"
    )))
}

/// Runs `step`, reporting a panic as a dependency error prefixed with `context`.
fn catch_panic<T>(context: &str, step: impl FnOnce() -> BlResult<T>) -> BlResult<T> {
    panic::catch_unwind(AssertUnwindSafe(step)).unwrap_or_else(|payload| {
        Err(BlError::DependencyError(format!(
            "{context}: {}",
            panic_message(payload.as_ref())
        )))
    })
}

/// Reports the primary result unless cleanup failed; two failures are paired in order.
fn with_cleanup<T>(primary: BlResult<T>, cleanup: BlResult<()>) -> BlResult<T> {
    match (primary, cleanup) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(primary), Err(cleanup)) => Err(BlError::PrimaryAndCleanup {
            primary: Box::new(primary),
            cleanup: Box::new(cleanup),
        }),
        (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
    }
}

/// Session identities of the cube object and its mesh data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CubeIdentity {
    object_uid: i64,
    mesh_uid: i64,
}

/// The ID collections the recipe touches and their identities before it ran.
struct CubeTarget<'py> {
    objects: Bound<'py, PyAny>,
    meshes: Bound<'py, PyAny>,
    objects_before: HashSet<i64>,
    meshes_before: HashSet<i64>,
}

impl<'py> CubeTarget<'py> {
    fn capture(py: Python<'py>) -> BlResult<Self> {
        let bpy_data = py.import("bpy")?.getattr("data")?;
        let objects = bpy_data.getattr("objects")?;
        let meshes = bpy_data.getattr("meshes")?;
        Ok(Self {
            objects_before: id_session_uids(&objects)?,
            meshes_before: id_session_uids(&meshes)?,
            objects,
            meshes,
        })
    }
}

fn observe_identified_cube(
    access: SessionAccess<'_, '_>,
    cube: &Object,
    identity: Result<&CubeIdentity, &BlError>,
    target: &CubeTarget<'_>,
    size: f64,
) -> BlResult<CubeReport> {
    match identity {
        Err(error) => Err(BlError::DependencyError(format!(
            "cube identity capture failed: {error}"
        ))),
        Ok(identity) => catch_panic("cube observation panicked", || {
            observe_cube(access, cube, *identity, target, size)
        }),
    }
}

fn create_cube(access: SessionAccess<'_, '_>, size: f64) -> BlResult<Object> {
    match panic::catch_unwind(AssertUnwindSafe(|| {
        Object::try_new_mesh_primitive_cube(
            access,
            size,
            PrimitiveUvs::Generate,
            [0.0; 3],
            [0.0; 3],
            [1.0; 3],
        )
    })) {
        Ok(Ok(cube)) => Ok(cube),
        Ok(Err(error)) => {
            if matches!(error, BlError::PartialMutation { .. }) {
                RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
            }
            Err(error)
        }
        Err(payload) => {
            RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
            Err(BlError::DependencyError(format!(
                "cube creation panicked; scene state may be uncertain: {}",
                panic_message(payload.as_ref())
            )))
        }
    }
}

fn cube_identity(py: Python<'_>, cube: &Object) -> BlResult<CubeIdentity> {
    let object_uid = cube.bind(py).getattr("session_uid")?.extract::<i64>()?;
    let mesh = cube.bind(py).getattr("data")?;
    if mesh.is_none() {
        return Err(BlError::ValueError(
            "created cube has no mesh data".to_owned(),
        ));
    }
    let mesh_uid = mesh.getattr("session_uid")?.extract::<i64>()?;
    Ok(CubeIdentity {
        object_uid,
        mesh_uid,
    })
}

fn observe_cube(
    access: SessionAccess<'_, '_>,
    cube: &Object,
    identity: CubeIdentity,
    target: &CubeTarget<'_>,
    size: f64,
) -> BlResult<CubeReport> {
    if target.objects_before.contains(&identity.object_uid) {
        return Err(BlError::ValueError(
            "created cube object identity existed before the recipe".to_owned(),
        ));
    }
    if target.meshes_before.contains(&identity.mesh_uid) {
        return Err(BlError::ValueError(
            "created cube reused pre-existing mesh data".to_owned(),
        ));
    }
    let snapshot = cube.mesh_snapshot(
        access,
        MeshSnapshotSource::Original,
        MeshCoordinateSpace::Local,
        &MeshSnapshotOptions::default(),
    )?;
    validate_cube(
        &snapshot.positions,
        snapshot.edges.len(),
        snapshot.triangles.len(),
        size,
    )
}

fn id_session_uids(collection: &Bound<'_, PyAny>) -> BlResult<HashSet<i64>> {
    let mut uids = HashSet::new();
    for item in collection.try_iter()? {
        let uid = item?.getattr("session_uid")?.extract::<i64>()?;
        if !uids.insert(uid) {
            return Err(BlError::ValueError(format!(
                "duplicate Blender ID session_uid {uid} in collection"
            )));
        }
    }
    Ok(uids)
}

type IdInventories = HashMap<String, HashSet<i64>>;

fn id_inventories(data: &Bound<'_, PyAny>) -> BlResult<IdInventories> {
    let properties = data.getattr("bl_rna")?.getattr("properties")?;
    let mut inventories = HashMap::new();
    for property in properties.try_iter()? {
        let property = property?;
        if property.getattr("type")?.extract::<String>()? != "COLLECTION" {
            continue;
        }
        let name = property.getattr("identifier")?.extract::<String>()?;
        // `bpy.data.all_ids` is typed as the abstract `ID` and repeats every concrete collection's
        // members; inventorying it would record each Blender ID twice.
        if property
            .getattr("fixed_type")?
            .getattr("identifier")?
            .extract::<String>()?
            == "ID"
        {
            continue;
        }
        let collection = data.getattr(&name)?;
        let mut ids = HashSet::new();
        for item in collection.try_iter()? {
            let item = item?;
            let uid = item
                .getattr("session_uid")
                .and_then(|value| value.extract::<i64>())?;
            if !ids.insert(uid) {
                return Err(BlError::ValueError(format!(
                    "duplicate Blender ID session_uid {uid} in bpy.data.{name}"
                )));
            }
        }
        inventories.insert(name, ids);
    }
    Ok(inventories)
}

fn newly_created_ids(before: &IdInventories, after: &IdInventories) -> Vec<GuiOwnedId> {
    let mut created = Vec::new();
    for (collection, current) in after {
        let prior = before.get(collection);
        created.extend(
            current
                .iter()
                .filter(|session_uid| prior.is_none_or(|prior| !prior.contains(session_uid)))
                .map(|session_uid| GuiOwnedId {
                    collection: collection.clone(),
                    session_uid: *session_uid,
                }),
        );
    }
    created
}

fn remove_created_ids(
    data: &Bound<'_, PyAny>,
    before: &IdInventories,
    expected_epoch: u64,
) -> BlResult<()> {
    ensure_gui_epoch(expected_epoch)?;
    let after = id_inventories(data)?;
    let created = newly_created_ids(before, &after);
    if created.is_empty() {
        return Ok(());
    }
    let retained = remove_unused_ids(data, &created, Some(expected_epoch))?;
    ensure_gui_epoch(expected_epoch)?;
    if retained.is_empty() {
        Ok(())
    } else {
        Err(BlError::ValueError(format!(
            "Python cleanup retained Blender IDs still referenced by other data: {}",
            format_owned_ids(&retained)
        )))
    }
}

/// Removes a retiring lease's unused owned IDs and returns the ones other data still uses.
///
/// The lease relinquishes those retained IDs instead of failing: their users are known, so the
/// outcome is certain. Epoch changes and failed or unverified removals remain errors.
fn remove_leased_ids(
    data: &Bound<'_, PyAny>,
    owned: &[GuiOwnedId],
    expected_epoch: u64,
) -> BlResult<Vec<GuiOwnedId>> {
    let retained = remove_unused_ids(data, owned, Some(expected_epoch))?;
    ensure_gui_epoch(expected_epoch)?;
    Ok(retained)
}

fn remove_unused_ids(
    data: &Bound<'_, PyAny>,
    owned: &[GuiOwnedId],
    expected_epoch: Option<u64>,
) -> BlResult<Vec<GuiOwnedId>> {
    use blr::raw::pyo3::types::PyListMethods;

    let objects = data.getattr("objects")?;
    let mut ordered = owned.to_vec();
    ordered.sort_by_key(|id| usize::from(id.collection != "objects"));
    let mut pending = ordered;
    loop {
        let mut retained = Vec::new();
        let mut removed_any = false;
        for owned_id in pending {
            if let Some(epoch) = expected_epoch {
                ensure_gui_epoch(epoch)?;
            }
            let collection = data.getattr(&owned_id.collection)?;
            let Some(id) = find_id_by_session_uid(&collection, owned_id.session_uid)? else {
                continue;
            };
            if owned_id.collection == "objects" {
                let kwargs = PyDict::new(data.py());
                kwargs.set_item("do_unlink", true)?;
                collection.call_method("remove", (&id,), Some(&kwargs))?;
                if let Some(epoch) = expected_epoch {
                    ensure_gui_epoch(epoch)?;
                }
                if find_id_by_session_uid(&objects, owned_id.session_uid)?.is_some() {
                    return Err(BlError::ValueError(format!(
                        "owned bpy.data.objects ID {} remains after unlink",
                        owned_id.session_uid
                    )));
                }
                removed_any = true;
                continue;
            }
            let users = id.getattr("users")?.extract::<usize>()?;
            if users == 0 {
                let singleton = PyList::empty(data.py());
                singleton.append(id)?;
                data.call_method1("batch_remove", (singleton,))?;
                if let Some(epoch) = expected_epoch {
                    ensure_gui_epoch(epoch)?;
                }
                if find_id_by_session_uid(&collection, owned_id.session_uid)?.is_some() {
                    return Err(BlError::ValueError(format!(
                        "owned bpy.data.{} ID {} remains after removal",
                        owned_id.collection, owned_id.session_uid
                    )));
                }
                removed_any = true;
            } else {
                retained.push(owned_id);
            }
        }
        if retained.is_empty() || !removed_any {
            return Ok(retained);
        }
        pending = retained;
    }
}

/// Moves a GUI envelope serialized by this module from schema `from` to `to` and adds the
/// replaced lease's `relinquished` count.
///
/// Serde writes struct fields in declaration order and every envelope declares the literal
/// `schema` first, so the input starts with exactly `{"schema":"<from>",`. Splicing keeps a large
/// scene payload from being parsed and encoded again.
fn with_relinquished(json: &str, from: &str, to: &str, relinquished: usize) -> BlResult<String> {
    json.strip_prefix(&format!("{{\"schema\":\"{from}\","))
        .map(|fields| format!("{{\"schema\":\"{to}\",\"relinquished\":{relinquished},{fields}"))
        .ok_or_else(|| {
            BlError::ValueError(format!("GUI envelope does not start with schema {from}"))
        })
}

fn format_owned_ids(owned: &[GuiOwnedId]) -> String {
    owned
        .iter()
        .map(|id| format!("bpy.data.{}#{}", id.collection, id.session_uid))
        .collect::<Vec<_>>()
        .join(", ")
}

fn ensure_gui_epoch(expected_epoch: u64) -> BlResult<()> {
    if GUI_LEASE_EPOCH.load(Ordering::Acquire) == expected_epoch {
        Ok(())
    } else {
        Err(BlError::DependencyError(
            "Blender document changed during GUI scene operation".into(),
        ))
    }
}

fn find_id_by_session_uid<'py>(
    collection: &Bound<'py, PyAny>,
    requested_uid: i64,
) -> BlResult<Option<Bound<'py, PyAny>>> {
    let mut found = None;
    for item in collection.try_iter()? {
        let item = item?;
        let uid = item.getattr("session_uid")?.extract::<i64>()?;
        if uid == requested_uid {
            if found.is_some() {
                return Err(BlError::ValueError(format!(
                    "Blender ID session_uid {requested_uid} appeared more than once"
                )));
            }
            found = Some(item);
        }
    }
    Ok(found)
}

fn cleanup_cube(
    cube: Object,
    access: SessionAccess<'_, '_>,
    identity: Option<CubeIdentity>,
    target: &CubeTarget<'_>,
) -> BlResult<()> {
    let Some(identity) = identity else {
        return with_cleanup(
            cube.delete(access),
            Err(BlError::DependencyError(
                "created cube mesh identity was unavailable; mesh removal could not be proven"
                    .to_owned(),
            )),
        );
    };
    if target.objects_before.contains(&identity.object_uid) {
        return Err(BlError::ValueError(
            "refusing to delete a cube object that existed before the recipe".to_owned(),
        ));
    }
    let deleted = cube.delete(access);
    let object_gone = ensure_removed(
        &target.objects,
        identity.object_uid,
        "created cube remains in bpy.data.objects after delete",
    );
    if object_gone.is_err() {
        return with_cleanup(deleted, object_gone);
    }
    with_cleanup(deleted, remove_cube_mesh(identity.mesh_uid, target))
}

fn remove_cube_mesh(mesh_uid: i64, target: &CubeTarget<'_>) -> BlResult<()> {
    if target.meshes_before.contains(&mesh_uid) {
        return Err(BlError::ValueError(
            "refusing to remove mesh data that existed before the recipe".to_owned(),
        ));
    }
    let Some(mesh) = find_id_by_session_uid(&target.meshes, mesh_uid)? else {
        return Ok(());
    };
    let users = mesh.getattr("users")?.extract::<usize>()?;
    if users != 0 {
        return Err(BlError::ValueError(format!(
            "refusing to remove created mesh with {users} user(s)"
        )));
    }
    let removal = target
        .meshes
        .call_method1("remove", (&mesh,))
        .map(|_| ())
        .map_err(Into::into);
    with_cleanup(
        removal,
        ensure_removed(
            &target.meshes,
            mesh_uid,
            "created mesh remains in bpy.data.meshes after remove",
        ),
    )
}

/// Proves an ID left `collection`; `message` names the remaining ID.
fn ensure_removed(collection: &Bound<'_, PyAny>, uid: i64, message: &str) -> BlResult<()> {
    if id_session_uids(collection)?.contains(&uid) {
        return Err(BlError::ValueError(message.to_owned()));
    }
    Ok(())
}

fn validate_cube(
    positions: &[[f32; 3]],
    edge_count: usize,
    triangle_count: usize,
    size: f64,
) -> BlResult<CubeReport> {
    if positions.len() != 8 || edge_count != 12 || triangle_count != 12 {
        return Err(BlError::ValueError(format!(
            "cube geometry mismatch: expected 8 vertices, 12 edges and 12 triangles; got {}, {edge_count}, {triangle_count}",
            positions.len()
        )));
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "Blender stores vertex positions as f32, so the expected corners use that precision"
    )]
    let half_size = (size / 2.0) as f32;
    let expected = [-half_size, half_size];
    for x in expected {
        for y in expected {
            for z in expected {
                let found = positions
                    .iter()
                    .filter(|point| {
                        [x, y, z]
                            .iter()
                            .zip(point.iter())
                            .all(|(expected, actual)| {
                                actual.is_finite()
                                    && (*actual - *expected).abs() <= GEOMETRY_TOLERANCE
                            })
                    })
                    .count();
                if found != 1 {
                    return Err(BlError::ValueError(format!(
                        "cube vertex {x:?}, {y:?}, {z:?} appeared {found} times for requested size {size}"
                    )));
                }
            }
        }
    }

    Ok(CubeReport {
        size,
        vertices: positions.len(),
        edges: edge_count,
        triangles: triangle_count,
    })
}

// BEGIN GENERATED: protocol limits from web/protocol/spec.json (web/build/protocol-limits.mjs)
const MAX_SCENE_TEXT: usize = 262_144;
const MAX_SCENE_OBJECTS: usize = 64;
const MAX_SCENE_VERTICES: usize = 100_000;
const MAX_SCENE_TRIANGLES: usize = 200_000;
// END GENERATED: protocol limits

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SceneCommand {
    schema: String,
    objects: Vec<SceneObjectCommand>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SceneObjectCommand {
    kind: PrimitiveKind,
    name: String,
    #[serde(default = "zero3")]
    location: [f64; 3],
    #[serde(default = "zero3")]
    rotation: [f64; 3],
    #[serde(default = "one3")]
    scale: [f64; 3],
    #[serde(default = "white")]
    color: [f32; 4],
    #[serde(default)]
    size: Param<f64>,
    #[serde(default)]
    radius: Param<f64>,
    #[serde(default)]
    radius1: Param<f64>,
    #[serde(default)]
    radius2: Param<f64>,
    #[serde(default)]
    depth: Param<f64>,
    #[serde(default)]
    segments: Param<u32>,
    #[serde(default)]
    ring_count: Param<u32>,
    #[serde(default)]
    major_segments: Param<u32>,
    #[serde(default)]
    minor_segments: Param<u32>,
    #[serde(default)]
    major_radius: Param<f64>,
    #[serde(default)]
    minor_radius: Param<f64>,
}

/// A kind-specific command parameter. An explicit JSON `null` selects the default for the command's
/// own kind, but naming another kind's parameter is rejected even when it is `null`, matching the
/// browser validator, so `null` stays distinguishable from an absent field.
#[derive(Clone, Copy, Debug, Default)]
enum Param<T> {
    #[default]
    Absent,
    Null,
    Value(T),
}

impl<T: Copy> Param<T> {
    fn provided(self) -> bool {
        !matches!(self, Self::Absent)
    }

    fn value(self) -> Option<T> {
        match self {
            Self::Value(value) => Some(value),
            Self::Absent | Self::Null => None,
        }
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Param<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Option::<T>::deserialize(deserializer)?.map_or(Self::Null, Self::Value))
    }
}

#[derive(Clone, Debug, PartialEq)]
struct ValidatedScene {
    objects: Vec<ValidatedSceneObject>,
}

#[derive(Clone, Debug, PartialEq)]
struct ValidatedSceneObject {
    name: String,
    primitive: MeshPrimitive,
    placement: PrimitivePlacement,
    color: [f32; 4],
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum PrimitiveKind {
    Cube,
    #[serde(rename = "uv_sphere")]
    UvSphere,
    Cylinder,
    Cone,
    Torus,
    Plane,
}

#[derive(Serialize)]
struct SceneOutput {
    schema: &'static str,
    objects: Vec<SceneObjectOutput>,
}

#[derive(Serialize)]
struct SceneObjectOutput {
    name: String,
    positions: Vec<[f32; 3]>,
    triangles: Vec<[u32; 3]>,
    color: [f32; 4],
}

struct OwnedSceneObject {
    object: Object,
    object_uid: Option<i64>,
    mesh_uid: Option<i64>,
}

#[derive(Clone)]
struct GuiObjectIdentity {
    object_uid: i64,
    mesh_uid: Option<i64>,
    name: String,
}

#[derive(Clone)]
struct GuiLease {
    token: u64,
    objects: Vec<GuiObjectIdentity>,
    owned_ids: Vec<GuiOwnedId>,
}

struct GuiOperationGuard;

impl GuiOperationGuard {
    fn acquire() -> PyResult<Self> {
        GUI_OPERATION_ACTIVE
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| Self)
            .map_err(|_| PyRuntimeError::new_err("a GUI scene operation is already in progress"))
    }
}

impl Drop for GuiOperationGuard {
    fn drop(&mut self) {
        GUI_OPERATION_ACTIVE.store(false, Ordering::Release);
    }
}

#[derive(Clone)]
struct GuiOwnedId {
    collection: String,
    session_uid: i64,
}

#[derive(Serialize)]
struct GuiSceneOutput {
    schema: &'static str,
    lease_token: String,
    scene: SceneOutput,
    missing: Vec<String>,
}

#[derive(Serialize)]
struct GuiResetOutput {
    schema: &'static str,
    lease_token: String,
    removed: usize,
    missing: usize,
    /// Leased datablocks preserved because other Blender data still uses them.
    relinquished: usize,
}

#[derive(Serialize)]
struct PythonSceneEnvelope {
    schema: &'static str,
    ok: bool,
    scene: Option<SceneOutput>,
    lease_token: Option<String>,
    missing: Vec<String>,
    stdout: String,
    stderr: String,
    traceback: Option<String>,
}

#[pyclass]
struct BoundedOutput {
    state: Mutex<BoundedOutputState>,
}

#[derive(Default)]
struct BoundedOutputState {
    text: String,
    truncated: bool,
}

#[pymethods]
impl BoundedOutput {
    fn write(&self, text: &str) -> PyResult<usize> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| PyRuntimeError::new_err("captured output state is poisoned"))?;
        let remaining = MAX_PYTHON_OUTPUT
            .saturating_sub("\n[output truncated]".len())
            .saturating_sub(state.text.len());
        let mut end = text.len().min(remaining);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        state.text.push_str(&text[..end]);
        if end != text.len() {
            state.truncated = true;
        }
        Ok(text.chars().count())
    }

    #[expect(
        clippy::unused_self,
        reason = "Python's file protocol calls flush as a bound method on the stream"
    )]
    fn flush(&self) {}
}

#[derive(Clone, Default)]
struct PythonExecution {
    stdout: String,
    stderr: String,
    traceback: Option<String>,
}

fn python_execution_from_json(json: &str) -> PythonExecution {
    let Ok(value) = serde_json::from_str::<Value>(json) else {
        return PythonExecution {
            stdout: String::new(),
            stderr: String::new(),
            traceback: None,
        };
    };
    PythonExecution {
        stdout: value["stdout"].as_str().unwrap_or_default().to_owned(),
        stderr: value["stderr"].as_str().unwrap_or_default().to_owned(),
        traceback: value["traceback"].as_str().map(str::to_owned),
    }
}

/// Temporary context state used only when a GUI operation has to leave Edit Mode to read mesh data.
struct GuiContextSnapshot {
    scene: SceneContextSnapshot,
    active_mode: Option<String>,
}

impl GuiContextSnapshot {
    fn capture(py: Python<'_>) -> PyResult<Self> {
        let scene = SceneContextSnapshot::capture(py)?;
        let active_mode = match &scene.active {
            None => None,
            Some(active) => Some(active.bind(py).getattr("mode")?.extract::<String>()?),
        };
        Ok(Self { scene, active_mode })
    }

    fn leave_edit_mode(&self, py: Python<'_>, expected_epoch: u64) -> BlResult<()> {
        ensure_gui_epoch(expected_epoch)?;
        if self.active_mode.as_deref() == Some("EDIT") {
            set_object_mode(py, "OBJECT")?;
            ensure_gui_epoch(expected_epoch)?;
        }
        Ok(())
    }

    fn restore(&self, py: Python<'_>, expected_epoch: u64) -> BlResult<()> {
        ensure_gui_epoch(expected_epoch)?;
        let view_layer_objects = self.scene.view_layer_objects.bind(py);
        let context = py.import("bpy")?.getattr("context")?;
        let mut first_error = None;
        match context.getattr("selected_objects") {
            Ok(selected) => match selected.try_iter() {
                Ok(objects) => {
                    for object in objects {
                        match object.and_then(|object| {
                            object.call_method1("select_set", (false,)).map(|_| ())
                        }) {
                            Ok(()) => {}
                            Err(error) => record_cleanup_error(&mut first_error, error.into()),
                        }
                        ensure_gui_epoch(expected_epoch)?;
                    }
                }
                Err(error) => record_cleanup_error(&mut first_error, error.into()),
            },
            Err(error) => record_cleanup_error(&mut first_error, error.into()),
        }
        for object in &self.scene.selected {
            if let Err(error) = object.bind(py).call_method1("select_set", (true,)) {
                record_cleanup_error(&mut first_error, error.into());
            }
            ensure_gui_epoch(expected_epoch)?;
        }
        let active = self.scene.active.as_ref().map(|object| object.bind(py));
        if let Err(error) = view_layer_objects.setattr("active", active) {
            record_cleanup_error(&mut first_error, error.into());
        }
        ensure_gui_epoch(expected_epoch)?;
        if self.active_mode.as_deref() == Some("EDIT") {
            let result = context
                .getattr("view_layer")
                .and_then(|layer| layer.getattr("objects"))
                .and_then(|objects| objects.getattr("active"))
                .and_then(|active| {
                    active
                        .getattr("mode")
                        .and_then(|mode| mode.extract::<String>())
                        .and_then(|mode| {
                            if mode == "EDIT" {
                                Ok(())
                            } else {
                                let kwargs = PyDict::new(py);
                                kwargs.set_item("mode", "EDIT")?;
                                py.import("bpy")?
                                    .getattr("ops")?
                                    .getattr("object")?
                                    .getattr("mode_set")?
                                    .call((), Some(&kwargs))
                                    .map(|_| ())
                            }
                        })
                });
            if let Err(error) = result {
                record_cleanup_error(&mut first_error, error.into());
            }
            ensure_gui_epoch(expected_epoch)?;
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

fn set_object_mode(py: Python<'_>, mode: &str) -> BlResult<()> {
    let kwargs = PyDict::new(py);
    kwargs.set_item("mode", mode)?;
    py.import("bpy")?
        .getattr("ops")?
        .getattr("object")?
        .getattr("mode_set")?
        .call((), Some(&kwargs))?;
    Ok(())
}

struct SceneContextSnapshot {
    view_layer_objects: Py<PyAny>,
    selected: Vec<Py<PyAny>>,
    active: Option<Py<PyAny>>,
}

impl SceneContextSnapshot {
    fn capture(py: Python<'_>) -> PyResult<Self> {
        let context = py.import("bpy")?.getattr("context")?;
        let view_layer_objects = context.getattr("view_layer")?.getattr("objects")?;
        let active = view_layer_objects.getattr("active")?;
        let selected = context
            .getattr("selected_objects")?
            .try_iter()?
            .map(|object| object.map(Bound::unbind))
            .collect::<PyResult<Vec<_>>>()?;
        Ok(Self {
            view_layer_objects: view_layer_objects.unbind(),
            selected,
            active: (!active.is_none()).then(|| active.unbind()),
        })
    }

    fn restore(&self, py: Python<'_>) -> BlResult<()> {
        let view_layer_objects = self.view_layer_objects.bind(py);
        let context = py.import("bpy")?.getattr("context")?;
        let mut first_error = None;
        match context.getattr("selected_objects") {
            Ok(selected) => match selected.try_iter() {
                Ok(objects) => {
                    for object in objects {
                        match object.and_then(|object| {
                            object.call_method1("select_set", (false,)).map(|_| ())
                        }) {
                            Ok(()) => {}
                            Err(error) => record_cleanup_error(&mut first_error, error.into()),
                        }
                    }
                }
                Err(error) => record_cleanup_error(&mut first_error, error.into()),
            },
            Err(error) => record_cleanup_error(&mut first_error, error.into()),
        }
        for object in &self.selected {
            if let Err(error) = object.bind(py).call_method1("select_set", (true,)) {
                record_cleanup_error(&mut first_error, error.into());
            }
        }
        let active = self.active.as_ref().map(|object| object.bind(py));
        if let Err(error) = view_layer_objects.setattr("active", active) {
            record_cleanup_error(&mut first_error, error.into());
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

fn zero3() -> [f64; 3] {
    [0.0; 3]
}
fn one3() -> [f64; 3] {
    [1.0; 3]
}
fn white() -> [f32; 4] {
    [1.0, 1.0, 1.0, 1.0]
}

/// Execute a bounded JSON scene recipe. The returned JSON contains owned world-space mesh data.
#[pyfunction]
fn run_scene(py: Python<'_>, json_text: &str) -> PyResult<String> {
    if json_text.len() > MAX_SCENE_TEXT {
        return Err(PyRuntimeError::new_err(
            "scene command text exceeds 262144 bytes",
        ));
    }
    let command: SceneCommand = serde_json::from_str(json_text)
        .map_err(|error| PyRuntimeError::new_err(format!("invalid scene command: {error}")))?;
    let scene =
        normalize_scene(&command).map_err(|error| PyRuntimeError::new_err(error.to_string()))?;
    match panic::catch_unwind(AssertUnwindSafe(|| run_scene_inner(py, &scene))) {
        Ok(result) => result.map_err(Into::into),
        Err(payload) => {
            RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
            Err(PyRuntimeError::new_err(format!(
                "scene bridge panicked; Blender worker state may be uncertain: {}",
                panic_message(payload.as_ref())
            )))
        }
    }
}

/// Creates the persistent scene lease used by the interactive Blender UI.
#[pyfunction]
#[expect(
    clippy::too_many_lines,
    reason = "the lease replacement keeps every validation, rollback and epoch check in one order"
)]
fn create_gui_scene(py: Python<'_>, json_text: &str) -> PyResult<String> {
    if RUNTIME_CLEANUP_UNCERTAIN.load(Ordering::Acquire) {
        return Err(gui_runtime_uncertain(
            "previous scene cleanup was uncertain; restart Blender",
        ));
    }
    if json_text.len() > MAX_SCENE_TEXT {
        return Err(PyRuntimeError::new_err(
            "scene command text exceeds 262144 bytes",
        ));
    }
    let command: SceneCommand = serde_json::from_str(json_text)
        .map_err(|error| PyRuntimeError::new_err(format!("invalid scene command: {error}")))?;
    let scene =
        normalize_scene(&command).map_err(|error| PyRuntimeError::new_err(error.to_string()))?;
    let _operation = GuiOperationGuard::acquire()?;
    let epoch = GUI_LEASE_EPOCH.load(Ordering::Acquire);
    let previous = GUI_LEASE
        .lock()
        .map_err(|_| gui_runtime_uncertain("GUI scene lease state is poisoned"))?
        .clone();
    if previous.is_some() {
        ensure_gui_reset_mode(py).map_err(|error| PyRuntimeError::new_err(error.to_string()))?;
    }
    let token = next_gui_lease_token()
        .ok_or_else(|| PyRuntimeError::new_err("GUI scene lease token space is exhausted"))?;
    match panic::catch_unwind(AssertUnwindSafe(|| {
        create_gui_scene_inner(py, &scene, token, epoch)
    })) {
        Ok(Ok((json, lease))) => {
            if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch {
                RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
                return Err(gui_runtime_uncertain(
                    "Blender document changed during Rust scene staging; staged cleanup was skipped",
                ));
            }
            let relinquished = match previous
                .as_ref()
                .map(|previous| reset_gui_scene_inner(py, previous, epoch))
            {
                None => 0,
                Some(Ok(retired)) => retired.relinquished,
                Some(Err(error)) => {
                    if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch {
                        RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
                        return Err(gui_runtime_uncertain(format!(
                            "Blender document changed while retiring the old scene; staged cleanup was skipped: {error}"
                        )));
                    }
                    RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
                    if let Err(rollback) = reset_gui_scene_inner(py, &lease, epoch) {
                        return Err(gui_runtime_uncertain(format!(
                            "replacement cleanup failed: {error}; staged scene cleanup also failed: {rollback}"
                        )));
                    }
                    return Err(gui_runtime_uncertain(format!(
                        "replacement cleanup failed after staging: {error}"
                    )));
                }
            };
            let json = match with_relinquished(
                &json,
                "blr-gui-scene-v1",
                "blr-gui-scene-v2",
                relinquished,
            ) {
                Ok(json) => json,
                Err(error) => {
                    RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
                    return Err(gui_runtime_uncertain(format!(
                        "replacement output encoding failed after retiring the old scene: {error}"
                    )));
                }
            };
            let mut active = GUI_LEASE
                .lock()
                .map_err(|_| gui_runtime_uncertain("GUI scene lease state is poisoned"))?;
            if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch
                || active.as_ref().map(|current| current.token)
                    != previous.as_ref().map(|old| old.token)
            {
                RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
                return Err(gui_runtime_uncertain(
                    "GUI scene epoch or lease changed before replacement commit",
                ));
            }
            *active = Some(lease);
            Ok(json)
        }
        Ok(Err(error)) if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch => {
            RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
            Err(gui_runtime_uncertain(format!(
                "Blender document changed during Rust scene staging; cleanup skipped to protect the new document: {error}"
            )))
        }
        Ok(Err(error)) if RUNTIME_CLEANUP_UNCERTAIN.load(Ordering::Acquire) => {
            Err(gui_runtime_uncertain(error.to_string()))
        }
        Ok(Err(error)) => Err(error.into()),
        Err(payload) => {
            RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
            Err(gui_runtime_uncertain(format!(
                "GUI scene creation panicked; Blender state may be uncertain: {}",
                panic_message(payload.as_ref())
            )))
        }
    }
}

/// Execute real Python against Blender and atomically replace the persistent GUI scene lease.
#[pyfunction]
fn run_python_gui_scene(py: Python<'_>, source: &str) -> PyResult<String> {
    let mut relinquished = 0;
    let json = run_python_gui_scene_replacing(py, source, &mut relinquished)?;
    with_relinquished(
        &json,
        "blr-python-scene-v1",
        "blr-python-scene-v2",
        relinquished,
    )
    .map_err(|error| {
        // A replacement may already be committed, so an unencodable reply leaves the caller
        // unable to name the active lease.
        RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
        gui_runtime_uncertain(format!("Python GUI output encoding failed: {error}"))
    })
}

/// Body of [`run_python_gui_scene`]; stores the replaced lease's relinquished count.
#[expect(
    clippy::too_many_lines,
    reason = "the lease replacement keeps every validation, rollback and epoch check in one order"
)]
fn run_python_gui_scene_replacing(
    py: Python<'_>,
    source: &str,
    relinquished: &mut usize,
) -> PyResult<String> {
    if RUNTIME_CLEANUP_UNCERTAIN.load(Ordering::Acquire) {
        return Err(gui_runtime_uncertain(
            "previous scene cleanup was uncertain; restart Blender",
        ));
    }
    let _operation = GuiOperationGuard::acquire()?;
    let epoch = GUI_LEASE_EPOCH.load(Ordering::Acquire);
    let previous = GUI_LEASE
        .lock()
        .map_err(|_| gui_runtime_uncertain("GUI scene lease state is poisoned"))?
        .clone();
    if source.len() > MAX_PYTHON_SOURCE {
        let token = previous
            .as_ref()
            .map(|lease| format!("gui-{}", lease.token));
        return python_failure_json(
            PythonExecution {
                stdout: String::new(),
                stderr: String::new(),
                traceback: None,
            },
            "Python source exceeds 262144 UTF-8 bytes".to_owned(),
            token,
        )
        .map_err(|error| PyRuntimeError::new_err(error.to_string()));
    }
    if previous.is_some() {
        ensure_gui_reset_mode(py).map_err(|error| PyRuntimeError::new_err(error.to_string()))?;
    }
    let token = next_gui_lease_token()
        .ok_or_else(|| PyRuntimeError::new_err("GUI scene lease token space is exhausted"))?;
    let previous_token = previous
        .as_ref()
        .map(|lease| format!("gui-{}", lease.token));
    match panic::catch_unwind(AssertUnwindSafe(|| {
        run_python_gui_scene_inner(py, source, token, previous_token, epoch)
    })) {
        Ok(Ok((json, _lease))) if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch => {
            let execution = python_execution_from_json(&json);
            python_failure_json(
                execution,
                "Blender document changed while Python was running".to_owned(),
                None,
            )
            .map_err(|error| PyRuntimeError::new_err(error.to_string()))
        }
        Ok(Ok((json, Some(lease)))) => {
            match previous
                .as_ref()
                .map(|previous| reset_gui_scene_inner(py, previous, epoch))
            {
                None => {}
                Some(Ok(retired)) => *relinquished = retired.relinquished,
                Some(Err(error)) => {
                    if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch {
                        return python_failure_json(
                            python_execution_from_json(&json),
                            format!(
                                "Blender document changed while retiring the old scene: {error}"
                            ),
                            None,
                        )
                        .map_err(|encode_error| PyRuntimeError::new_err(encode_error.to_string()));
                    }
                    RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
                    if let Err(rollback) = reset_gui_scene_inner(py, &lease, epoch) {
                        return Err(gui_runtime_uncertain(format!(
                            "replacement cleanup failed: {error}; staged Python scene cleanup also failed: {rollback}"
                        )));
                    }
                    return Err(gui_runtime_uncertain(format!(
                        "replacement cleanup failed after Python execution: {error}"
                    )));
                }
            }
            let mut active = GUI_LEASE
                .lock()
                .map_err(|_| gui_runtime_uncertain("GUI scene lease state is poisoned"))?;
            if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch
                || active.as_ref().map(|current| current.token)
                    != previous.as_ref().map(|old| old.token)
            {
                return python_failure_json(
                    python_execution_from_json(&json),
                    "Blender document or scene lease changed before replacement commit".to_owned(),
                    None,
                )
                .map_err(|error| PyRuntimeError::new_err(error.to_string()));
            }
            *active = Some(lease);
            Ok(json)
        }
        Ok(Ok((json, None))) => Ok(json),
        Ok(Err(error))
            if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch
                && !RUNTIME_CLEANUP_UNCERTAIN.load(Ordering::Acquire) =>
        {
            python_failure_json(
                PythonExecution {
                    stdout: String::new(),
                    stderr: String::new(),
                    traceback: None,
                },
                format!("Blender document changed while Python was running: {error}"),
                None,
            )
            .map_err(|error| PyRuntimeError::new_err(error.to_string()))
        }
        Ok(Err(error)) if RUNTIME_CLEANUP_UNCERTAIN.load(Ordering::Acquire) => {
            Err(gui_runtime_uncertain(error.to_string()))
        }
        Ok(Err(error)) => Err(error.into()),
        Err(payload) => {
            RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
            Err(gui_runtime_uncertain(format!(
                "Python scene bridge panicked; Blender state may be uncertain: {}",
                panic_message(payload.as_ref())
            )))
        }
    }
}

/// Run real Python against Blender, returning a bounded transient scene snapshot.
#[pyfunction]
fn run_python_scene(py: Python<'_>, source: &str) -> PyResult<String> {
    if RUNTIME_CLEANUP_UNCERTAIN.load(Ordering::Acquire) {
        return Err(gui_runtime_uncertain(
            "previous scene cleanup was uncertain; restart Blender",
        ));
    }
    if source.len() > MAX_PYTHON_SOURCE {
        return python_failure_json(
            PythonExecution {
                stdout: String::new(),
                stderr: String::new(),
                traceback: None,
            },
            "Python source exceeds 262144 UTF-8 bytes".to_owned(),
            None,
        )
        .map_err(|error| PyRuntimeError::new_err(error.to_string()));
    }
    // Page Python can import this module: holding the operation guard refuses a GUI scene call
    // from inside this run, whose cleanup would delete the IDs that call leased, and vice versa.
    let _operation = GuiOperationGuard::acquire()?;
    match panic::catch_unwind(AssertUnwindSafe(|| run_python_scene_inner(py, source))) {
        Ok(result) => result.map_err(Into::into),
        Err(payload) => {
            RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
            Err(gui_runtime_uncertain(format!(
                "Python scene bridge panicked; Blender state may be uncertain: {}",
                panic_message(payload.as_ref())
            )))
        }
    }
}

/// Reads the active GUI lease after Blender UI edits without changing selection.
#[pyfunction]
fn snapshot_gui_scene(py: Python<'_>, lease_token: &str) -> PyResult<String> {
    if RUNTIME_CLEANUP_UNCERTAIN.load(Ordering::Acquire) {
        return Err(gui_runtime_uncertain(
            "previous scene cleanup was uncertain; restart Blender",
        ));
    }
    let _operation = GuiOperationGuard::acquire()?;
    let epoch = GUI_LEASE_EPOCH.load(Ordering::Acquire);
    let requested = parse_gui_lease_token(lease_token)
        .map_err(|error| PyRuntimeError::new_err(error.to_string()))?;
    let lease = {
        let active = GUI_LEASE
            .lock()
            .map_err(|_| gui_runtime_uncertain("GUI scene lease state is poisoned"))?;
        active
            .as_ref()
            .filter(|lease| lease.token == requested)
            .cloned()
            .ok_or_else(|| PyRuntimeError::new_err("GUI scene lease token is stale or inactive"))?
    };
    match panic::catch_unwind(AssertUnwindSafe(|| {
        snapshot_gui_scene_inner(py, &lease, epoch)
    })) {
        Ok(Ok(result)) if GUI_LEASE_EPOCH.load(Ordering::Acquire) == epoch => Ok(result),
        Ok(Ok(_)) => Err(PyRuntimeError::new_err(
            "Blender document changed while the GUI scene was being snapshotted",
        )),
        Ok(Err(error)) if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch => {
            Err(PyRuntimeError::new_err(format!(
                "Blender document changed while the GUI scene was being snapshotted: {error}"
            )))
        }
        Ok(Err(error)) if RUNTIME_CLEANUP_UNCERTAIN.load(Ordering::Acquire) => {
            Err(gui_runtime_uncertain(error.to_string()))
        }
        Ok(Err(error)) => Err(error.into()),
        Err(payload) => {
            RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
            Err(gui_runtime_uncertain(format!(
                "GUI scene snapshot panicked; Blender state may be uncertain: {}",
                panic_message(payload.as_ref())
            )))
        }
    }
}

/// Removes only identities owned by the active GUI lease.
#[pyfunction]
fn reset_gui_scene(py: Python<'_>, lease_token: &str) -> PyResult<String> {
    if RUNTIME_CLEANUP_UNCERTAIN.load(Ordering::Acquire) {
        return Err(gui_runtime_uncertain(
            "previous scene cleanup was uncertain; restart Blender",
        ));
    }
    let _operation = GuiOperationGuard::acquire()?;
    let epoch = GUI_LEASE_EPOCH.load(Ordering::Acquire);
    let requested = parse_gui_lease_token(lease_token)
        .map_err(|error| PyRuntimeError::new_err(error.to_string()))?;
    {
        let active = GUI_LEASE
            .lock()
            .map_err(|_| gui_runtime_uncertain("GUI scene lease state is poisoned"))?;
        if active.as_ref().is_none_or(|lease| lease.token != requested) {
            return Err(PyRuntimeError::new_err(
                "GUI scene lease token is stale or inactive",
            ));
        }
    }
    ensure_gui_reset_mode(py).map_err(|error| PyRuntimeError::new_err(error.to_string()))?;
    let lease = {
        let mut active = GUI_LEASE
            .lock()
            .map_err(|_| gui_runtime_uncertain("GUI scene lease state is poisoned"))?;
        let Some(lease) = active.take_if(|current| current.token == requested) else {
            return Err(PyRuntimeError::new_err(
                "GUI scene lease token is stale or inactive",
            ));
        };
        lease
    };
    match panic::catch_unwind(AssertUnwindSafe(|| {
        reset_gui_scene_inner(py, &lease, epoch).and_then(|output| {
            serde_json::to_string(&output).map_err(|error| {
                BlError::ValueError(format!("GUI reset output encoding failed: {error}"))
            })
        })
    })) {
        Ok(Ok(json)) if GUI_LEASE_EPOCH.load(Ordering::Acquire) == epoch => Ok(json),
        Ok(Ok(_)) => Err(gui_runtime_uncertain(
            "Blender document changed while the GUI scene was being reset",
        )),
        Ok(Err(error)) if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch => {
            Err(gui_runtime_uncertain(format!(
                "Blender document changed during GUI scene reset; stale cleanup stopped: {error}"
            )))
        }
        Ok(Err(error)) => {
            RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
            Err(gui_runtime_uncertain(error.to_string()))
        }
        Err(payload) => {
            RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
            Err(gui_runtime_uncertain(format!(
                "GUI scene cleanup panicked; Blender state may be uncertain: {}",
                panic_message(payload.as_ref())
            )))
        }
    }
}

/// Invalidates lease identities before a Blender document replacement.
#[pyfunction]
fn invalidate_gui_scene() -> PyResult<()> {
    ensure_module_owner_thread()?;
    let mut active = GUI_LEASE
        .lock()
        .map_err(|_| gui_runtime_uncertain("GUI scene lease state is poisoned"))?;
    advance_gui_lease_epoch()?;
    *active = None;
    Ok(())
}

fn advance_gui_lease_epoch() -> PyResult<()> {
    let mut current = GUI_LEASE_EPOCH.load(Ordering::Acquire);
    loop {
        let next = current
            .checked_add(1)
            .ok_or_else(|| gui_runtime_uncertain("GUI scene epoch space is exhausted"))?;
        match GUI_LEASE_EPOCH.compare_exchange_weak(
            current,
            next,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => return Ok(()),
            Err(observed) => current = observed,
        }
    }
}

fn ensure_module_owner_thread() -> PyResult<()> {
    let owner_thread = MODULE_OWNER_THREAD
        .lock()
        .map_err(|_| PyRuntimeError::new_err("built-in owner-thread state is poisoned"))?;
    if owner_thread.as_ref() != Some(&thread::current().id()) {
        return Err(PyRuntimeError::new_err(
            "GUI lease invalidation must run on Blender's Python owner thread",
        ));
    }
    Ok(())
}

fn gui_runtime_uncertain(message: impl Display) -> PyErr {
    GuiRuntimeUncertainError::new_err(message.to_string())
}

fn parse_gui_lease_token(token: &str) -> BlResult<u64> {
    let suffix = token
        .strip_prefix("gui-")
        .ok_or_else(|| BlError::ValueError("invalid GUI scene lease token".to_owned()))?;
    let parsed = suffix
        .parse::<u64>()
        .map_err(|_| BlError::ValueError("invalid GUI scene lease token".to_owned()))?;
    if parsed == 0 || format!("gui-{parsed}") != token {
        return Err(BlError::ValueError(
            "invalid GUI scene lease token".to_owned(),
        ));
    }
    Ok(parsed)
}

fn next_gui_lease_token() -> Option<u64> {
    let mut current = NEXT_GUI_LEASE_TOKEN.load(Ordering::Acquire);
    loop {
        let next = current.checked_add(1)?;
        match NEXT_GUI_LEASE_TOKEN.compare_exchange_weak(
            current,
            next,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => return Some(current),
            Err(observed) => current = observed,
        }
    }
}

fn ensure_gui_reset_mode(py: Python<'_>) -> BlResult<()> {
    let session = BlenderSession::from_attached(py)?;
    session.with_python(|access| {
        let active = access
            .raw_python()
            .import("bpy")?
            .getattr("context")?
            .getattr("view_layer")?
            .getattr("objects")?
            .getattr("active")?;
        if !active.is_none() && active.getattr("mode")?.extract::<String>()? == "EDIT" {
            return Err(BlError::ValueError(
                "exit Edit Mode before resetting the GUI scene lease".into(),
            ));
        }
        Ok(())
    })
}

#[expect(
    clippy::too_many_lines,
    reason = "one pass validates every object field and primitive variant against the command limits"
)]
fn normalize_scene(command: &SceneCommand) -> BlResult<ValidatedScene> {
    if command.schema != "blr-scene-commands-v1" {
        return Err(BlError::ValueError(
            "unsupported scene command schema".into(),
        ));
    }
    if command.objects.len() > MAX_SCENE_OBJECTS {
        return Err(BlError::ValueError("scene exceeds 64 objects".into()));
    }
    let mut names = HashSet::new();
    let (mut vertices, mut triangles) = (0usize, 0usize);
    let mut objects = Vec::with_capacity(command.objects.len());
    for item in &command.objects {
        reject_unused_parameters(item)?;
        if item.name.is_empty() || item.name.len() > 128 || item.name.contains('\0') {
            return Err(BlError::ValueError(
                "object names must contain 1..=128 UTF-8 bytes".into(),
            ));
        }
        if !names.insert(item.name.as_str()) {
            return Err(BlError::ValueError(format!(
                "duplicate object name {:?}",
                item.name
            )));
        }
        for values in [item.location, item.rotation, item.scale] {
            if values.iter().any(|v| !v.is_finite() || v.abs() > 1000.0) {
                return Err(BlError::ValueError(
                    "transforms must be finite and within +/-1000".into(),
                ));
            }
        }
        if item.scale.contains(&0.0) {
            return Err(BlError::ValueError(
                "scale components must be nonzero".into(),
            ));
        }
        if item
            .color
            .iter()
            .any(|v| !v.is_finite() || !(0.0..=1.0).contains(v))
        {
            return Err(BlError::ValueError(
                "linear RGBA components must be finite and within 0..=1".into(),
            ));
        }
        let count =
            |value: Option<u32>, default: u32, min: u32, max: u32, label: &str| -> BlResult<u32> {
                let value = value.unwrap_or(default);
                if (min..=max).contains(&value) {
                    Ok(value)
                } else {
                    Err(BlError::ValueError(format!(
                        "{label} must be within {min}..={max}"
                    )))
                }
            };
        let positive = |value: Option<f64>, default: f64, label: &str| -> BlResult<f64> {
            let value = value.unwrap_or(default);
            if value.is_finite() && value != 0.0 && (0.0..=1000.0).contains(&value) {
                Ok(value)
            } else {
                Err(BlError::ValueError(format!(
                    "{label} must be finite and within (0, 1000]"
                )))
            }
        };
        let (v, t, primitive, primitive_radius, minimum_feature) = match item.kind {
            PrimitiveKind::Cube => {
                let size = positive(item.size.value(), 1.0, "size")?;
                (
                    8,
                    12,
                    MeshPrimitive::Cube {
                        size,
                        calc_uvs: true,
                    },
                    size * 3.0_f64.sqrt() / 2.0,
                    size,
                )
            }
            PrimitiveKind::Plane => {
                let size = positive(item.size.value(), 2.0, "size")?;
                (
                    4,
                    2,
                    MeshPrimitive::Plane {
                        size,
                        calc_uvs: true,
                    },
                    size / 2.0_f64.sqrt(),
                    size,
                )
            }
            PrimitiveKind::UvSphere => {
                let segments = count(item.segments.value(), 16, 3, 64, "segments")?;
                let ring_count = count(item.ring_count.value(), 8, 3, 64, "ring_count")?;
                let radius = positive(item.radius.value(), 1.0, "radius")?;
                // Conservative upper bounds across Blender 5.2's pole/ring conventions.
                (
                    segments as usize * ring_count as usize + 2,
                    2 * segments as usize * ring_count as usize,
                    MeshPrimitive::UvSphere {
                        segments,
                        ring_count,
                        radius,
                        calc_uvs: true,
                    },
                    radius,
                    radius,
                )
            }
            PrimitiveKind::Cylinder => {
                let segments = count(item.segments.value(), 32, 3, 128, "segments")?;
                let radius = positive(item.radius.value(), 1.0, "radius")?;
                let depth = positive(item.depth.value(), 2.0, "depth")?;
                let n = segments as usize;
                (
                    2 * n,
                    4 * n - 4,
                    MeshPrimitive::Cylinder {
                        vertices: segments,
                        radius,
                        depth,
                        end_fill_type: PrimitiveFill::Ngon,
                        calc_uvs: true,
                    },
                    radius.hypot(depth / 2.0),
                    radius.min(depth),
                )
            }
            PrimitiveKind::Cone => {
                let segments = count(item.segments.value(), 32, 3, 128, "segments")?;
                let radius1 = positive(item.radius1.value(), 1.0, "radius1")?;
                let depth = positive(item.depth.value(), 2.0, "depth")?;
                let r2 = item.radius2.value().unwrap_or(0.0);
                if !r2.is_finite() || !(0.0..=1000.0).contains(&r2) {
                    return Err(BlError::ValueError(
                        "radius2 must be finite and within 0..=1000".into(),
                    ));
                }
                let n = segments as usize;
                let counts = if r2 == 0.0 {
                    (n + 1, 2 * n - 2)
                } else {
                    (2 * n, 4 * n - 4)
                };
                let minimum_feature = if r2 > 0.0 {
                    radius1.min(r2).min(depth)
                } else {
                    radius1.min(depth)
                };
                (
                    counts.0,
                    counts.1,
                    MeshPrimitive::Cone {
                        vertices: segments,
                        radius1,
                        radius2: r2,
                        depth,
                        end_fill_type: PrimitiveFill::Ngon,
                        calc_uvs: true,
                    },
                    radius1.max(r2).hypot(depth / 2.0),
                    minimum_feature,
                )
            }
            PrimitiveKind::Torus => {
                let major_segments =
                    count(item.major_segments.value(), 32, 3, 64, "major_segments")?;
                let minor_segments =
                    count(item.minor_segments.value(), 12, 3, 64, "minor_segments")?;
                let major_radius = positive(item.major_radius.value(), 1.0, "major_radius")?;
                let minor_radius = positive(item.minor_radius.value(), 0.25, "minor_radius")?;
                if minor_radius >= major_radius {
                    return Err(BlError::ValueError(
                        "minor_radius must be less than major_radius".into(),
                    ));
                }
                let (m, n) = (major_segments as usize, minor_segments as usize);
                (
                    m * n,
                    2 * m * n,
                    MeshPrimitive::Torus {
                        major_segments,
                        minor_segments,
                        radii: TorusRadii::MajorMinor {
                            major_radius,
                            minor_radius,
                        },
                        generate_uvs: true,
                    },
                    major_radius + minor_radius,
                    minor_radius,
                )
            }
        };
        let min_scale = item
            .scale
            .iter()
            .map(|value| value.abs())
            .fold(f64::INFINITY, f64::min);
        if minimum_feature * min_scale < 1.0e-4 {
            return Err(BlError::ValueError(
                "effective minimum primitive feature must be at least 0.0001 world units".into(),
            ));
        }
        let max_scale = item
            .scale
            .iter()
            .map(|value| value.abs())
            .fold(0.0, f64::max);
        let max_location = item
            .location
            .iter()
            .map(|value| value.abs())
            .fold(0.0, f64::max);
        // A sphere around the primitive bounds every transformed vertex independent of rotation.
        // Scale is component-wise and this protocol has no shear or parent transforms.
        if max_location + primitive_radius * max_scale > 1_000_000.0 {
            return Err(BlError::ValueError(
                "transformed primitive may exceed world coordinate bounds".into(),
            ));
        }
        vertices += v;
        triangles += t;
        if vertices > MAX_SCENE_VERTICES || triangles > MAX_SCENE_TRIANGLES {
            return Err(BlError::ValueError("scene exceeds geometry limits".into()));
        }
        objects.push(ValidatedSceneObject {
            name: item.name.clone(),
            primitive,
            placement: PrimitivePlacement {
                location: item.location,
                rotation: item.rotation,
                scale: item.scale,
            },
            color: item.color,
        });
    }
    Ok(ValidatedScene { objects })
}

fn reject_unused_parameters(item: &SceneObjectCommand) -> BlResult<()> {
    let fields = [
        ("size", item.size.provided()),
        ("radius", item.radius.provided()),
        ("radius1", item.radius1.provided()),
        ("radius2", item.radius2.provided()),
        ("depth", item.depth.provided()),
        ("segments", item.segments.provided()),
        ("ring_count", item.ring_count.provided()),
        ("major_segments", item.major_segments.provided()),
        ("minor_segments", item.minor_segments.provided()),
        ("major_radius", item.major_radius.provided()),
        ("minor_radius", item.minor_radius.provided()),
    ];
    for (name, provided) in fields {
        let allowed = match item.kind {
            PrimitiveKind::Cube | PrimitiveKind::Plane => name == "size",
            PrimitiveKind::UvSphere => matches!(name, "segments" | "ring_count" | "radius"),
            PrimitiveKind::Cylinder => matches!(name, "segments" | "radius" | "depth"),
            PrimitiveKind::Cone => matches!(name, "segments" | "radius1" | "radius2" | "depth"),
            PrimitiveKind::Torus => matches!(
                name,
                "major_segments" | "minor_segments" | "major_radius" | "minor_radius"
            ),
        };
        if provided && !allowed {
            return Err(BlError::ValueError(format!(
                "parameter '{name}' does not apply to {:?}",
                item.kind
            )));
        }
    }
    Ok(())
}

fn run_scene_inner(py: Python<'_>, scene: &ValidatedScene) -> BlResult<String> {
    if RUNTIME_CLEANUP_UNCERTAIN.load(Ordering::Acquire) {
        return Err(BlError::DependencyError(
            "previous scene cleanup was uncertain; restart Blender".into(),
        ));
    }
    let session = BlenderSession::from_attached(py)?;
    run_scene_recipe(&session, scene)
}

fn create_gui_scene_inner(
    py: Python<'_>,
    scene: &ValidatedScene,
    token: u64,
    epoch: u64,
) -> BlResult<(String, GuiLease)> {
    let session = BlenderSession::from_attached(py)?;
    let (scene_output, objects) = create_gui_scene_recipe(&session, scene, epoch)?;
    let output = GuiSceneOutput {
        schema: "blr-gui-scene-v1",
        lease_token: format!("gui-{token}"),
        scene: scene_output,
        missing: Vec::new(),
    };
    let json = serde_json::to_string(&output).map_err(|error| {
        BlError::ValueError(format!("GUI scene output encoding failed: {error}"))
    })?;
    Ok((
        json,
        GuiLease {
            token,
            objects,
            owned_ids: Vec::new(),
        },
    ))
}

#[expect(
    clippy::too_many_lines,
    reason = "one owner-thread transaction executes, observes and rolls back the GUI scene in order"
)]
fn run_python_gui_scene_inner(
    py: Python<'_>,
    source: &str,
    token: u64,
    previous_token: Option<String>,
    epoch: u64,
) -> BlResult<(String, Option<GuiLease>)> {
    let session = BlenderSession::from_attached(py)?;
    let mut execution_for_epoch_failure = None;
    let result = session.with_python(|access| {
        let py = access.raw_python();
        let data = py.import("bpy")?.getattr("data")?;
        let objects = data.getattr("objects")?;
        let ids_before = id_inventories(&data)?;
        let context_before = GuiContextSnapshot::capture(py)?;
        let execution = match execute_python(py, source) {
            Ok(execution) => execution,
            Err(error) if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch => {
                RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
                return Err(error.into());
            }
            Err(error) => {
                return Err(recover_after_python_bridge_error(
                    error.into(),
                    &data,
                    &ids_before,
                    &context_before,
                    py,
                    epoch,
                ));
            }
        };
        execution_for_epoch_failure = Some(execution.clone());
        if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch {
            return Ok((
                python_failure_json(
                    execution,
                    "Blender document changed while Python was running".to_owned(),
                    None,
                )?,
                None,
            ));
        }
        if let Some(traceback) = execution.traceback.clone() {
            let cleanup = cleanup_python_created(&data, &ids_before, epoch);
            if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch {
                return Ok((
                    python_failure_json(
                        execution,
                        "Blender document changed during Python failure cleanup".to_owned(),
                        None,
                    )?,
                    None,
                ));
            }
            let restore = context_before.restore(py, epoch);
            if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch {
                return Ok((
                    python_failure_json(
                        execution,
                        "Blender document changed while restoring Python scene context".to_owned(),
                        None,
                    )?,
                    None,
                ));
            }
            let json = python_failure_json(execution, traceback, previous_token)?;
            match (cleanup, restore) {
                (Ok(()), Ok(())) => Ok((json, None)),
                (Err(cleanup), Ok(())) | (Ok(()), Err(cleanup)) => {
                    RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
                    Err(BlError::PrimaryAndCleanup {
                        primary: Box::new(BlError::ValueError("Python execution failed".into())),
                        cleanup: Box::new(cleanup),
                    })
                }
                (Err(cleanup), Err(restore)) => {
                    RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
                    Err(BlError::PrimaryAndCleanup {
                        primary: Box::new(BlError::ValueError("Python execution failed".into())),
                        cleanup: Box::new(BlError::PrimaryAndCleanup {
                            primary: Box::new(cleanup),
                            cleanup: Box::new(restore),
                        }),
                    })
                }
            }
        } else {
            let leave_mode = context_before.leave_edit_mode(py, epoch);
            if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch {
                return Ok((
                    python_failure_json(
                        execution,
                        "Blender document changed while leaving Edit Mode".to_owned(),
                        None,
                    )?,
                    None,
                ));
            }
            let capture = leave_mode
                .and_then(|()| capture_python_meshes(py, access, &data, &objects, &ids_before));
            if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch {
                return Ok((
                    python_failure_json(
                        execution,
                        "Blender document changed while capturing Python scene".to_owned(),
                        None,
                    )?,
                    None,
                ));
            }
            let (scene, identities, owned_ids) = match capture {
                Ok(captured) => captured,
                Err(error) => {
                    let cleanup = cleanup_python_created(&data, &ids_before, epoch);
                    if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch {
                        return Ok((
                            python_failure_json(
                                execution,
                                "Blender document changed during Python capture cleanup".to_owned(),
                                None,
                            )?,
                            None,
                        ));
                    }
                    let restore = context_before.restore(py, epoch);
                    if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch {
                        return Ok((
                            python_failure_json(
                                execution,
                                "Blender document changed while restoring Python scene context"
                                    .to_owned(),
                                None,
                            )?,
                            None,
                        ));
                    }
                    return match (cleanup, restore) {
                        (Ok(()), Ok(())) => Ok((
                            python_failure_json(execution, error.to_string(), previous_token)?,
                            None,
                        )),
                        (Err(cleanup), Ok(())) | (Ok(()), Err(cleanup)) => {
                            RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
                            Err(BlError::PrimaryAndCleanup {
                                primary: Box::new(error),
                                cleanup: Box::new(cleanup),
                            })
                        }
                        (Err(cleanup), Err(restore)) => {
                            RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
                            Err(BlError::PrimaryAndCleanup {
                                primary: Box::new(error),
                                cleanup: Box::new(BlError::PrimaryAndCleanup {
                                    primary: Box::new(cleanup),
                                    cleanup: Box::new(restore),
                                }),
                            })
                        }
                    };
                }
            };
            if let Err(error) = select_gui_objects(py, &objects, &identities, epoch) {
                let cleanup = cleanup_python_created(&data, &ids_before, epoch);
                if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch {
                    return Ok((
                        python_failure_json(
                            execution,
                            "Blender document changed during Python selection cleanup".to_owned(),
                            None,
                        )?,
                        None,
                    ));
                }
                let restore = context_before.restore(py, epoch);
                if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch {
                    return Ok((
                        python_failure_json(
                            execution,
                            "Blender document changed while restoring Python scene context"
                                .to_owned(),
                            None,
                        )?,
                        None,
                    ));
                }
                return match (cleanup, restore) {
                    (Ok(()), Ok(())) => Ok((
                        python_failure_json(execution, error.to_string(), previous_token)?,
                        None,
                    )),
                    (Err(cleanup), Ok(())) | (Ok(()), Err(cleanup)) => {
                        RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
                        Err(BlError::PrimaryAndCleanup {
                            primary: Box::new(error),
                            cleanup: Box::new(cleanup),
                        })
                    }
                    (Err(cleanup), Err(restore)) => {
                        RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
                        Err(BlError::PrimaryAndCleanup {
                            primary: Box::new(error),
                            cleanup: Box::new(BlError::PrimaryAndCleanup {
                                primary: Box::new(cleanup),
                                cleanup: Box::new(restore),
                            }),
                        })
                    }
                };
            }
            if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch {
                return Ok((
                    python_failure_json(
                        execution,
                        "Blender document changed while selecting Python scene".to_owned(),
                        None,
                    )?,
                    None,
                ));
            }
            let json = serde_json::to_string(&PythonSceneEnvelope {
                schema: "blr-python-scene-v1",
                ok: true,
                scene: Some(scene),
                lease_token: Some(format!("gui-{token}")),
                missing: Vec::new(),
                stdout: execution.stdout,
                stderr: execution.stderr,
                traceback: None,
            })
            .map_err(|error| {
                BlError::ValueError(format!("Python GUI output encoding failed: {error}"))
            })?;
            Ok((
                json,
                Some(GuiLease {
                    token,
                    objects: identities,
                    owned_ids,
                }),
            ))
        }
    });
    if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch
        && !RUNTIME_CLEANUP_UNCERTAIN.load(Ordering::Acquire)
        && let Err(error) = result
    {
        return Ok((
            python_failure_json(
                execution_for_epoch_failure.unwrap_or_default(),
                format!("Blender document changed while Python was running: {error}"),
                None,
            )?,
            None,
        ));
    }
    result
}

#[expect(
    clippy::too_many_lines,
    reason = "one owner-thread transaction executes, observes and rolls back the Python scene in order"
)]
fn run_python_scene_inner(py: Python<'_>, source: &str) -> BlResult<String> {
    let epoch = GUI_LEASE_EPOCH.load(Ordering::Acquire);
    let session = BlenderSession::from_attached(py)?;
    session.with_python(|access| {
        let py = access.raw_python();
        let data = py.import("bpy")?.getattr("data")?;
        let objects = data.getattr("objects")?;
        let ids_before = id_inventories(&data)?;
        let context_before = GuiContextSnapshot::capture(py)?;
        let execution = match execute_python(py, source) {
            Ok(execution) => execution,
            Err(error) if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch => {
                return python_failure_json(
                    PythonExecution::default(),
                    format!("Blender document changed during Python execution: {error}"),
                    None,
                )
                .map_err(|encode_error| BlError::ValueError(encode_error.to_string()));
            }
            Err(error) => {
                return Err(recover_after_python_bridge_error(
                    error.into(),
                    &data,
                    &ids_before,
                    &context_before,
                    py,
                    epoch,
                ));
            }
        };
        if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch {
            return python_failure_json(
                execution,
                "Blender document changed while Python was running".to_owned(),
                None,
            )
            .map_err(|encode_error| BlError::ValueError(encode_error.to_string()));
        }
        if let Some(traceback) = execution.traceback.clone() {
            let cleanup = cleanup_python_created(&data, &ids_before, epoch);
            if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch {
                return python_failure_json(
                    execution,
                    "Blender document changed during Python failure cleanup".to_owned(),
                    None,
                )
                .map_err(|encode_error| BlError::ValueError(encode_error.to_string()));
            }
            let restore = context_before.restore(py, epoch);
            if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch {
                return python_failure_json(
                    execution,
                    "Blender document changed while restoring Python scene context".to_owned(),
                    None,
                )
                .map_err(|encode_error| BlError::ValueError(encode_error.to_string()));
            }
            if cleanup.is_err() || restore.is_err() {
                RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
            }
            match (cleanup, restore) {
                (Err(cleanup), Err(restore)) => {
                    return Err(BlError::PrimaryAndCleanup {
                        primary: Box::new(BlError::ValueError("Python execution failed".into())),
                        cleanup: Box::new(BlError::PrimaryAndCleanup {
                            primary: Box::new(cleanup),
                            cleanup: Box::new(restore),
                        }),
                    });
                }
                (Err(cleanup), Ok(())) | (Ok(()), Err(cleanup)) => {
                    return Err(BlError::PrimaryAndCleanup {
                        primary: Box::new(BlError::ValueError("Python execution failed".into())),
                        cleanup: Box::new(cleanup),
                    });
                }
                (Ok(()), Ok(())) => {}
            }
            return python_failure_json(execution, traceback, None)
                .map_err(|error| BlError::ValueError(error.to_string()));
        }
        let leave_mode = context_before.leave_edit_mode(py, epoch);
        if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch {
            return python_failure_json(
                execution,
                "Blender document changed while leaving Edit Mode".to_owned(),
                None,
            )
            .map_err(|encode_error| BlError::ValueError(encode_error.to_string()));
        }
        let capture = leave_mode
            .and_then(|()| capture_python_meshes(py, access, &data, &objects, &ids_before));
        if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch {
            return python_failure_json(
                execution,
                "Blender document changed while capturing Python scene".to_owned(),
                None,
            )
            .map_err(|encode_error| BlError::ValueError(encode_error.to_string()));
        }
        let scene = match capture {
            Ok((scene, _, _)) => scene,
            Err(error) => {
                let cleanup = cleanup_python_created(&data, &ids_before, epoch);
                if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch {
                    return python_failure_json(
                        execution,
                        "Blender document changed during Python capture cleanup".to_owned(),
                        None,
                    )
                    .map_err(|encode_error| BlError::ValueError(encode_error.to_string()));
                }
                let restore = context_before.restore(py, epoch);
                if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch {
                    return python_failure_json(
                        execution,
                        "Blender document changed while restoring Python scene context".to_owned(),
                        None,
                    )
                    .map_err(|encode_error| BlError::ValueError(encode_error.to_string()));
                }
                return match (cleanup, restore) {
                    (Ok(()), Ok(())) => python_failure_json(execution, error.to_string(), None)
                        .map_err(|encode_error| BlError::ValueError(encode_error.to_string())),
                    (Err(cleanup), Ok(())) | (Ok(()), Err(cleanup)) => {
                        RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
                        Err(BlError::PrimaryAndCleanup {
                            primary: Box::new(error),
                            cleanup: Box::new(cleanup),
                        })
                    }
                    (Err(cleanup), Err(restore)) => {
                        RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
                        Err(BlError::PrimaryAndCleanup {
                            primary: Box::new(error),
                            cleanup: Box::new(BlError::PrimaryAndCleanup {
                                primary: Box::new(cleanup),
                                cleanup: Box::new(restore),
                            }),
                        })
                    }
                };
            }
        };
        if let Err(cleanup) = cleanup_python_created(&data, &ids_before, epoch) {
            if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch {
                return python_failure_json(
                    execution,
                    "Blender document changed during Python snapshot cleanup".to_owned(),
                    None,
                )
                .map_err(|encode_error| BlError::ValueError(encode_error.to_string()));
            }
            RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
            return Err(cleanup);
        }
        if let Err(restore) = context_before.restore(py, epoch) {
            if GUI_LEASE_EPOCH.load(Ordering::Acquire) != epoch {
                return python_failure_json(
                    execution,
                    "Blender document changed while restoring Python scene context".to_owned(),
                    None,
                )
                .map_err(|encode_error| BlError::ValueError(encode_error.to_string()));
            }
            RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
            return Err(restore);
        }
        serde_json::to_string(&PythonSceneEnvelope {
            schema: "blr-python-scene-v1",
            ok: true,
            scene: Some(scene),
            lease_token: None,
            missing: Vec::new(),
            stdout: execution.stdout,
            stderr: execution.stderr,
            traceback: None,
        })
        .map_err(|error| BlError::ValueError(format!("Python output encoding failed: {error}")))
    })
}

fn execute_python(py: Python<'_>, source: &str) -> PyResult<PythonExecution> {
    let stdout = Py::new(
        py,
        BoundedOutput {
            state: Mutex::new(BoundedOutputState::default()),
        },
    )?;
    let stderr = Py::new(
        py,
        BoundedOutput {
            state: Mutex::new(BoundedOutputState::default()),
        },
    )?;
    let sys = py.import("sys")?;
    let original_stdout = sys.getattr("stdout")?;
    let original_stderr = sys.getattr("stderr")?;
    let format_exception = py.import("traceback")?.getattr("format_exception")?;
    sys.setattr("stdout", stdout.bind(py))?;
    if let Err(error) = sys.setattr("stderr", stderr.bind(py)) {
        let restore = sys.setattr("stdout", original_stdout);
        return match restore {
            Ok(()) => Err(error),
            Err(restore) => Err(PyRuntimeError::new_err(format!(
                "setting captured stderr failed: {error}; restoring stdout also failed: {restore}"
            ))),
        };
    }
    let execution = (|| -> PyResult<()> {
        let namespace = PyDict::new(py);
        namespace.set_item("__name__", "__main__")?;
        namespace.set_item("bpy", py.import("bpy")?)?;
        let builtins = py.import("builtins")?;
        let code = builtins
            .getattr("compile")?
            .call1((source, "playground.py", "exec"))?;
        builtins.getattr("exec")?.call1((code, &namespace))?;
        Ok(())
    })();
    let traceback = match execution {
        Ok(()) => None,
        Err(error) => {
            let formatted = format_exception
                .call1((error.get_type(py), error.value(py), error.traceback(py)))
                .and_then(|parts| parts.extract::<Vec<String>>());
            Some(match formatted {
                Ok(parts) => parts.concat(),
                Err(_) => "Python execution failed; traceback formatting failed".to_owned(),
            })
        }
    };
    let restore_stderr = sys.setattr("stderr", original_stderr);
    let restore_stdout = sys.setattr("stdout", original_stdout);
    match (restore_stderr, restore_stdout) {
        (Ok(()), Ok(())) => {}
        (Err(stderr), Ok(())) => {
            return Err(PyRuntimeError::new_err(format!(
                "restoring Python stderr failed: {stderr}"
            )));
        }
        (Ok(()), Err(stdout)) => {
            return Err(PyRuntimeError::new_err(format!(
                "restoring Python stdout failed: {stdout}"
            )));
        }
        (Err(stderr), Err(stdout)) => {
            return Err(PyRuntimeError::new_err(format!(
                "restoring Python streams failed: stderr: {stderr}; stdout: {stdout}"
            )));
        }
    }
    Ok(PythonExecution {
        stdout: bounded_output_text(stdout.bind(py))?,
        stderr: bounded_output_text(stderr.bind(py))?,
        traceback: traceback.map(|text| truncate_utf8(text, MAX_PYTHON_OUTPUT)),
    })
}

fn bounded_output_text(output: &Bound<'_, BoundedOutput>) -> PyResult<String> {
    let borrowed = output.borrow();
    let state = borrowed
        .state
        .lock()
        .map_err(|_| PyRuntimeError::new_err("captured output state is poisoned"))?;
    if state.truncated {
        Ok(format!("{}\n[output truncated]", state.text))
    } else {
        Ok(state.text.clone())
    }
}

fn truncate_utf8(mut text: String, limit: usize) -> String {
    if text.len() <= limit {
        return text;
    }
    let marker = "\n[traceback truncated]";
    let mut end = limit.saturating_sub(marker.len()).min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text.push_str(marker);
    text
}

fn python_failure_json(
    execution: PythonExecution,
    traceback: String,
    lease_token: Option<String>,
) -> BlResult<String> {
    serde_json::to_string(&PythonSceneEnvelope {
        schema: "blr-python-scene-v1",
        ok: false,
        scene: None,
        lease_token,
        missing: Vec::new(),
        stdout: execution.stdout,
        stderr: execution.stderr,
        traceback: Some(truncate_utf8(traceback, MAX_PYTHON_OUTPUT)),
    })
    .map_err(|error| BlError::ValueError(format!("Python error output encoding failed: {error}")))
}

fn capture_python_meshes(
    _py: Python<'_>,
    access: SessionAccess<'_, '_>,
    data: &Bound<'_, PyAny>,
    objects: &Bound<'_, PyAny>,
    ids_before: &IdInventories,
) -> BlResult<(SceneOutput, Vec<GuiObjectIdentity>, Vec<GuiOwnedId>)> {
    let current_ids = id_inventories(data)?;
    let owned_ids = newly_created_ids(ids_before, &current_ids);
    if owned_ids.len() > MAX_PYTHON_CREATED_IDS {
        return Err(BlError::ValueError(format!(
            "Python created more than {MAX_PYTHON_CREATED_IDS} Blender IDs"
        )));
    }
    let objects_before = ids_before
        .get("objects")
        .ok_or_else(|| BlError::ValueError("bpy.data.objects inventory is unavailable".into()))?;
    let mut new_objects = Vec::new();
    for object in objects.try_iter()? {
        let object = object?;
        let uid = object.getattr("session_uid")?.extract::<i64>()?;
        if !objects_before.contains(&uid) {
            new_objects.push((uid, object));
        }
    }
    new_objects.sort_unstable_by_key(|(uid, _)| *uid);
    if new_objects.len() > MAX_SCENE_OBJECTS {
        return Err(BlError::ValueError(
            "Python created more than 64 objects".into(),
        ));
    }
    let mut output = Vec::new();
    let mut identities = Vec::new();
    let (mut vertices, mut triangles) = (0usize, 0usize);
    let mut names = HashSet::new();
    for (object_uid, bound) in new_objects {
        let kind = bound.getattr("type")?.extract::<String>()?;
        if kind != "MESH" {
            return Err(BlError::ValueError(format!(
                "Python-created object {:?} is not a mesh",
                bound.getattr("name")?.extract::<String>()?
            )));
        }
        let name = bound.getattr("name")?.extract::<String>()?;
        if name.is_empty() || name.len() > 128 || !names.insert(name.clone()) {
            return Err(BlError::ValueError(
                "Python-created mesh names must be unique and 1..=128 UTF-8 bytes".into(),
            ));
        }
        let color = bound.getattr("color")?.extract::<[f32; 4]>()?;
        if color
            .iter()
            .any(|value| !value.is_finite() || !(0.0..=1.0).contains(value))
        {
            return Err(BlError::ValueError(format!(
                "Python-created mesh {name:?} has invalid object.color"
            )));
        }
        let mesh = bound.getattr("data")?;
        let mesh_uid_value = mesh.getattr("session_uid")?.extract::<i64>()?;
        let mesh_uid = ids_before
            .get("meshes")
            .is_some_and(|uids| !uids.contains(&mesh_uid_value))
            .then_some(mesh_uid_value);
        let object = Object::__from_obj(bound.unbind());
        let snapshot = snapshot_object(&object, access)?;
        output.push(scene_output_object(
            name.clone(),
            color,
            snapshot,
            &mut vertices,
            &mut triangles,
        )?);
        identities.push(GuiObjectIdentity {
            object_uid,
            mesh_uid,
            name,
        });
    }
    Ok((
        SceneOutput {
            schema: "blr-scene-v1",
            objects: output,
        },
        identities,
        owned_ids,
    ))
}

fn cleanup_python_created(
    data: &Bound<'_, PyAny>,
    before: &IdInventories,
    expected_epoch: u64,
) -> BlResult<()> {
    remove_created_ids(data, before, expected_epoch)
}

fn recover_after_python_bridge_error(
    primary: BlError,
    data: &Bound<'_, PyAny>,
    ids_before: &IdInventories,
    context_before: &GuiContextSnapshot,
    py: Python<'_>,
    epoch: u64,
) -> BlError {
    RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
    let cleanup = cleanup_python_created(data, ids_before, epoch);
    if let Err(error) = ensure_gui_epoch(epoch) {
        return error;
    }
    let restore = context_before.restore(py, epoch);
    match (cleanup, restore) {
        (Ok(()), Ok(())) => primary,
        (Err(cleanup), Ok(())) | (Ok(()), Err(cleanup)) => {
            RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
            BlError::PrimaryAndCleanup {
                primary: Box::new(primary),
                cleanup: Box::new(cleanup),
            }
        }
        (Err(cleanup), Err(restore)) => {
            RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
            BlError::PrimaryAndCleanup {
                primary: Box::new(primary),
                cleanup: Box::new(BlError::PrimaryAndCleanup {
                    primary: Box::new(cleanup),
                    cleanup: Box::new(restore),
                }),
            }
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one owner-thread transaction creates every object and rolls back on the first failure"
)]
fn create_gui_scene_recipe(
    session: &BlenderSession,
    scene: &ValidatedScene,
    epoch: u64,
) -> BlResult<(SceneOutput, Vec<GuiObjectIdentity>)> {
    session.with_python(|access| {
        ensure_gui_epoch(epoch)?;
        let py = access.raw_python();
        let data = py.import("bpy")?.getattr("data")?;
        let objects = data.getattr("objects")?;
        let meshes = data.getattr("meshes")?;
        let materials = data.getattr("materials")?;
        let context_before = GuiContextSnapshot::capture(py)?;
        let objects_before = id_session_uids(&objects)?;
        let meshes_before = id_session_uids(&meshes)?;
        let materials_before = id_session_uids(&materials)?;
        ensure_gui_epoch(epoch)?;
        let mut owned = Vec::new();
        let mut identities = Vec::new();
        let mut output = Vec::with_capacity(scene.objects.len());
        let (mut actual_vertices, mut actual_triangles) = (0usize, 0usize);
        let mut primary = context_before.leave_edit_mode(py, epoch).err();
        ensure_gui_epoch(epoch)?;
        if primary.is_none() {
            for item in &scene.objects {
                let object = match panic::catch_unwind(AssertUnwindSafe(|| {
                    create_primitive(access, item)
                })) {
                    Ok(Ok(object)) => object,
                    Ok(Err(error)) => {
                        primary = Some(error);
                        break;
                    }
                    Err(payload) => {
                        RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
                        primary = Some(BlError::DependencyError(format!(
                            "GUI primitive creation panicked: {}",
                            panic_message(payload.as_ref())
                        )));
                        break;
                    }
                };
                ensure_gui_epoch(epoch)?;
                let object_uid = match object
                    .bind(py)
                    .getattr("session_uid")
                    .and_then(|value| value.extract::<i64>())
                {
                    Ok(uid) if !objects_before.contains(&uid) => uid,
                    Ok(_) => {
                        primary = Some(BlError::ValueError(
                            "GUI primitive reused a baseline object identity".into(),
                        ));
                        owned.push(OwnedSceneObject {
                            object,
                            object_uid: None,
                            mesh_uid: None,
                        });
                        break;
                    }
                    Err(error) => {
                        primary = Some(error.into());
                        owned.push(OwnedSceneObject {
                            object,
                            object_uid: None,
                            mesh_uid: None,
                        });
                        break;
                    }
                };
                let mesh_uid = match object
                    .bind(py)
                    .getattr("data")
                    .and_then(|mesh| mesh.getattr("session_uid"))
                    .and_then(|uid| uid.extract::<i64>())
                {
                    Ok(uid) if !meshes_before.contains(&uid) => uid,
                    Ok(_) => {
                        primary = Some(BlError::ValueError(
                            "GUI primitive reused baseline mesh data".into(),
                        ));
                        owned.push(OwnedSceneObject {
                            object,
                            object_uid: Some(object_uid),
                            mesh_uid: None,
                        });
                        break;
                    }
                    Err(error) => {
                        primary = Some(error.into());
                        owned.push(OwnedSceneObject {
                            object,
                            object_uid: Some(object_uid),
                            mesh_uid: None,
                        });
                        break;
                    }
                };
                owned.push(OwnedSceneObject {
                    object,
                    object_uid: Some(object_uid),
                    mesh_uid: Some(mesh_uid),
                });
                let object = &owned.last().expect("just inserted GUI primitive").object;
                if let Err(error) = object.bind(py).setattr("name", &item.name) {
                    primary = Some(error.into());
                    break;
                }
                ensure_gui_epoch(epoch)?;
                if let Err(error) = object.bind(py).setattr("color", item.color) {
                    primary = Some(error.into());
                    break;
                }
                ensure_gui_epoch(epoch)?;
                let actual_name = match object
                    .bind(py)
                    .getattr("name")
                    .and_then(|value| value.extract::<String>())
                {
                    Ok(name) => name,
                    Err(error) => {
                        primary = Some(error.into());
                        break;
                    }
                };
                let resized = panic::catch_unwind(AssertUnwindSafe(|| {
                    object.resize(access, item.placement.scale)
                }));
                ensure_gui_epoch(epoch)?;
                match resized {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        primary = Some(error);
                        break;
                    }
                    Err(payload) => {
                        primary = Some(BlError::DependencyError(format!(
                            "GUI primitive transform panicked: {}",
                            panic_message(payload.as_ref())
                        )));
                        break;
                    }
                }
                let snapshot =
                    match panic::catch_unwind(AssertUnwindSafe(|| snapshot_object(object, access)))
                    {
                        Ok(Ok(snapshot)) => snapshot,
                        Ok(Err(error)) => {
                            primary = Some(error);
                            break;
                        }
                        Err(payload) => {
                            primary = Some(BlError::DependencyError(format!(
                                "GUI primitive snapshot panicked: {}",
                                panic_message(payload.as_ref())
                            )));
                            break;
                        }
                    };
                ensure_gui_epoch(epoch)?;
                match scene_output_object(
                    actual_name.clone(),
                    item.color,
                    snapshot,
                    &mut actual_vertices,
                    &mut actual_triangles,
                ) {
                    Ok(rendered) => output.push(rendered),
                    Err(error) => {
                        primary = Some(error);
                        break;
                    }
                }
                identities.push(GuiObjectIdentity {
                    object_uid,
                    mesh_uid: Some(mesh_uid),
                    name: actual_name,
                });
            }
        }
        if primary.is_none()
            && let Err(error) = select_gui_objects(py, &objects, &identities, epoch)
        {
            primary = Some(error);
        }
        ensure_gui_epoch(epoch)?;
        if let Some(primary) = primary {
            let cleanup = panic::catch_unwind(AssertUnwindSafe(|| {
                cleanup_scene(
                    owned,
                    access,
                    &objects,
                    &meshes,
                    &objects_before,
                    &meshes_before,
                    &materials,
                    &materials_before,
                    epoch,
                )
            }))
            .unwrap_or_else(|payload| {
                Err(BlError::DependencyError(format!(
                    "GUI creation rollback panicked; scene state may be uncertain: {}",
                    panic_message(payload.as_ref())
                )))
            });
            ensure_gui_epoch(epoch)?;
            let restore =
                panic::catch_unwind(AssertUnwindSafe(|| context_before.restore(py, epoch)))
                    .unwrap_or_else(|payload| {
                        Err(BlError::DependencyError(format!(
                            "GUI creation context restore panicked: {}",
                            panic_message(payload.as_ref())
                        )))
                    });
            ensure_gui_epoch(epoch)?;
            if cleanup.is_err() || restore.is_err() {
                RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
            }
            return match (cleanup, restore) {
                (Ok(()), Ok(())) => Err(primary),
                (Err(cleanup), Ok(())) | (Ok(()), Err(cleanup)) => {
                    Err(BlError::PrimaryAndCleanup {
                        primary: Box::new(primary),
                        cleanup: Box::new(cleanup),
                    })
                }
                (Err(cleanup), Err(restore)) => Err(BlError::PrimaryAndCleanup {
                    primary: Box::new(primary),
                    cleanup: Box::new(BlError::PrimaryAndCleanup {
                        primary: Box::new(cleanup),
                        cleanup: Box::new(restore),
                    }),
                }),
            };
        }
        Ok((
            SceneOutput {
                schema: "blr-scene-v1",
                objects: output,
            },
            identities,
        ))
    })
}

fn select_gui_objects(
    py: Python<'_>,
    objects: &Bound<'_, PyAny>,
    identities: &[GuiObjectIdentity],
    epoch: u64,
) -> BlResult<()> {
    ensure_gui_epoch(epoch)?;
    if identities.is_empty() {
        return Ok(());
    }
    let context = py.import("bpy")?.getattr("context")?;
    for selected in context.getattr("selected_objects")?.try_iter()? {
        selected?.call_method1("select_set", (false,))?;
        ensure_gui_epoch(epoch)?;
    }
    let mut active = None;
    for identity in identities {
        let object = find_id_by_session_uid(objects, identity.object_uid)?.ok_or_else(|| {
            BlError::DependencyError("created GUI object disappeared before selection".into())
        })?;
        ensure_gui_epoch(epoch)?;
        object.call_method1("select_set", (true,))?;
        ensure_gui_epoch(epoch)?;
        active = Some(object);
    }
    context
        .getattr("view_layer")?
        .getattr("objects")?
        .setattr("active", active)?;
    ensure_gui_epoch(epoch)?;
    Ok(())
}

fn snapshot_gui_scene_inner(py: Python<'_>, lease: &GuiLease, epoch: u64) -> BlResult<String> {
    let session = BlenderSession::from_attached(py)?;
    let (objects, missing) = session.with_python(|access| {
        ensure_gui_epoch(epoch)?;
        let py = access.raw_python();
        let data_objects = py.import("bpy")?.getattr("data")?.getattr("objects")?;
        let context_before = GuiContextSnapshot::capture(py)?;
        let mut output = Vec::with_capacity(lease.objects.len());
        let mut missing = Vec::new();
        let (mut vertices, mut triangles) = (0usize, 0usize);
        let mut primary = context_before.leave_edit_mode(py, epoch).err();
        ensure_gui_epoch(epoch)?;
        for identity in lease.objects.iter().take(if primary.is_some() {
            0
        } else {
            lease.objects.len()
        }) {
            match find_id_by_session_uid(&data_objects, identity.object_uid) {
                Ok(None) => missing.push(identity.name.clone()),
                Ok(Some(bound)) => {
                    let name = bound
                        .getattr("name")
                        .and_then(|value| value.extract::<String>())?;
                    let color = bound
                        .getattr("color")
                        .and_then(|value| value.extract::<[f32; 4]>())?;
                    let object = Object::__from_obj(bound.unbind());
                    let snapshot = snapshot_object(&object, access);
                    ensure_gui_epoch(epoch)?;
                    match snapshot.and_then(|snapshot| {
                        scene_output_object(name, color, snapshot, &mut vertices, &mut triangles)
                    }) {
                        Ok(item) => output.push(item),
                        Err(error) => {
                            primary = Some(error);
                            break;
                        }
                    }
                }
                Err(error) => {
                    primary = Some(error);
                    break;
                }
            }
        }
        ensure_gui_epoch(epoch)?;
        let restore = panic::catch_unwind(AssertUnwindSafe(|| context_before.restore(py, epoch)))
            .unwrap_or_else(|payload| {
                Err(BlError::DependencyError(format!(
                    "GUI snapshot context restore panicked: {}",
                    panic_message(payload.as_ref())
                )))
            });
        if restore.is_err() && GUI_LEASE_EPOCH.load(Ordering::Acquire) == epoch {
            RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
        }
        ensure_gui_epoch(epoch)?;
        match (primary, restore) {
            (Some(primary), Err(restore)) => Err(BlError::PrimaryAndCleanup {
                primary: Box::new(primary),
                cleanup: Box::new(restore),
            }),
            (Some(error), Ok(())) | (None, Err(error)) => Err(error),
            (None, Ok(())) => Ok((output, missing)),
        }
    })?;
    serde_json::to_string(&GuiSceneOutput {
        schema: "blr-gui-scene-v1",
        lease_token: format!("gui-{}", lease.token),
        scene: SceneOutput {
            schema: "blr-scene-v1",
            objects,
        },
        missing,
    })
    .map_err(|error| BlError::ValueError(format!("GUI snapshot output encoding failed: {error}")))
}

fn snapshot_object(object: &Object, access: SessionAccess<'_, '_>) -> BlResult<MeshSnapshot> {
    object.mesh_snapshot(
        access,
        MeshSnapshotSource::Original,
        MeshCoordinateSpace::World,
        &MeshSnapshotOptions::default(),
    )
}

fn scene_output_object(
    name: String,
    color: [f32; 4],
    snapshot: MeshSnapshot,
    total_vertices: &mut usize,
    total_triangles: &mut usize,
) -> BlResult<SceneObjectOutput> {
    if snapshot
        .positions
        .iter()
        .flatten()
        .any(|value| !value.is_finite() || value.abs() > 1_000_000.0)
    {
        return Err(BlError::ValueError(
            "snapshot contains world coordinates outside +/-1000000".into(),
        ));
    }
    if snapshot.positions.len() > MAX_SCENE_VERTICES
        || snapshot.triangles.len() > MAX_SCENE_TRIANGLES
        || snapshot
            .triangles
            .iter()
            .flatten()
            .any(|index| *index as usize >= snapshot.positions.len())
    {
        return Err(BlError::ValueError(
            "snapshot geometry exceeds protocol bounds or has invalid indices".into(),
        ));
    }
    for triangle in &snapshot.triangles {
        let a = snapshot.positions[triangle[0] as usize];
        let b = snapshot.positions[triangle[1] as usize];
        let c = snapshot.positions[triangle[2] as usize];
        let ab = [
            f64::from(b[0]) - f64::from(a[0]),
            f64::from(b[1]) - f64::from(a[1]),
            f64::from(b[2]) - f64::from(a[2]),
        ];
        let ac = [
            f64::from(c[0]) - f64::from(a[0]),
            f64::from(c[1]) - f64::from(a[1]),
            f64::from(c[2]) - f64::from(a[2]),
        ];
        let cross = [
            ab[1] * ac[2] - ab[2] * ac[1],
            ab[2] * ac[0] - ab[0] * ac[2],
            ab[0] * ac[1] - ab[1] * ac[0],
        ];
        let area_squared = cross.iter().map(|value| value * value).sum::<f64>();
        if !area_squared.is_finite() || area_squared == 0.0 {
            return Err(BlError::ValueError(
                "snapshot contains a degenerate triangle".into(),
            ));
        }
    }
    *total_vertices = total_vertices.saturating_add(snapshot.positions.len());
    *total_triangles = total_triangles.saturating_add(snapshot.triangles.len());
    if *total_vertices > MAX_SCENE_VERTICES || *total_triangles > MAX_SCENE_TRIANGLES {
        return Err(BlError::ValueError(
            "scene snapshot exceeds total geometry limits".into(),
        ));
    }
    let mut triangles = snapshot.triangles;
    if snapshot.mirrored {
        for triangle in &mut triangles {
            triangle.swap(1, 2);
        }
    }
    Ok(SceneObjectOutput {
        name,
        positions: snapshot.positions,
        triangles,
        color,
    })
}

fn reset_gui_scene_inner(py: Python<'_>, lease: &GuiLease, epoch: u64) -> BlResult<GuiResetOutput> {
    let session = BlenderSession::from_attached(py)?;
    let (removed, missing, relinquished) = session.with_python(|access| {
        ensure_gui_epoch(epoch)?;
        let py = access.raw_python();
        let data = py.import("bpy")?.getattr("data")?;
        let objects = data.getattr("objects")?;
        let meshes = data.getattr("meshes")?;
        let mut removed = 0usize;
        let mut missing = 0usize;
        let mut first_error = None;
        let mut used_meshes = Vec::new();
        for identity in &lease.objects {
            ensure_gui_epoch(epoch)?;
            match find_id_by_session_uid(&objects, identity.object_uid) {
                Ok(None) => missing += 1,
                Ok(Some(bound)) => {
                    let object = Object::__from_obj(bound.unbind());
                    let deletion = object.delete(access);
                    ensure_gui_epoch(epoch)?;
                    match deletion {
                        Ok(()) => match find_id_by_session_uid(&objects, identity.object_uid) {
                            Ok(None) => removed += 1,
                            Ok(Some(_)) => record_cleanup_error(
                                &mut first_error,
                                BlError::ValueError("leased object remains after delete".into()),
                            ),
                            Err(error) => record_cleanup_error(&mut first_error, error),
                        },
                        Err(error) => record_cleanup_error(&mut first_error, error),
                    }
                }
                Err(error) => record_cleanup_error(&mut first_error, error),
            }
            let Some(mesh_uid) = identity.mesh_uid else {
                continue;
            };
            match find_id_by_session_uid(&meshes, mesh_uid) {
                Ok(Some(mesh)) => match mesh
                    .getattr("users")
                    .and_then(|value| value.extract::<usize>())
                {
                    Ok(0) => {
                        let remove = meshes.call_method1("remove", (&mesh,)).map(|_| ());
                        ensure_gui_epoch(epoch)?;
                        let check = find_id_by_session_uid(&meshes, mesh_uid);
                        match (remove, check) {
                            (Ok(()), Ok(None)) => {}
                            (Err(error), _) => record_cleanup_error(&mut first_error, error.into()),
                            (_, Err(error)) => record_cleanup_error(&mut first_error, error),
                            (_, Ok(Some(_))) => record_cleanup_error(
                                &mut first_error,
                                BlError::ValueError("leased mesh remains after remove".into()),
                            ),
                        }
                    }
                    // A later leased object may release this mesh; decide after the loop.
                    Ok(_) => used_meshes.push(GuiOwnedId {
                        collection: "meshes".to_owned(),
                        session_uid: mesh_uid,
                    }),
                    Err(error) => record_cleanup_error(&mut first_error, error.into()),
                },
                Ok(None) => {}
                Err(error) => record_cleanup_error(&mut first_error, error),
            }
        }
        ensure_gui_epoch(epoch)?;
        let mut pending_uids = HashSet::new();
        let pending = lease
            .owned_ids
            .iter()
            .cloned()
            .chain(used_meshes)
            .filter(|owned| pending_uids.insert(owned.session_uid))
            .collect::<Vec<_>>();
        let relinquished = match remove_leased_ids(&data, &pending, epoch) {
            Ok(retained) => retained.len(),
            Err(error) => {
                record_cleanup_error(&mut first_error, error);
                0
            }
        };
        ensure_gui_epoch(epoch)?;
        match first_error {
            Some(error) => Err(error),
            None => Ok((removed, missing, relinquished)),
        }
    })?;
    Ok(GuiResetOutput {
        schema: "blr-gui-reset-v2",
        lease_token: format!("gui-{}", lease.token),
        removed,
        missing,
        relinquished,
    })
}

/// Runs a previously validated recipe on the session owner thread.
#[expect(
    clippy::too_many_lines,
    reason = "one owner-thread transaction creates, observes and removes the scene with exact rollback"
)]
fn run_scene_recipe(session: &BlenderSession, scene: &ValidatedScene) -> BlResult<String> {
    let epoch = GUI_LEASE_EPOCH.load(Ordering::Acquire);
    session.with_python(|access| {
        ensure_gui_epoch(epoch)?;
        let py = access.raw_python();
        let data = py.import("bpy")?.getattr("data")?;
        let objects = data.getattr("objects")?;
        let meshes = data.getattr("meshes")?;
        let materials = data.getattr("materials")?;
        let context_before = SceneContextSnapshot::capture(py)?;
        let objects_before = id_session_uids(&objects)?;
        let meshes_before = id_session_uids(&meshes)?;
        let materials_before = id_session_uids(&materials)?;
        let mut owned = Vec::new();
        let mut output = Vec::with_capacity(scene.objects.len());
        let (mut actual_vertices, mut actual_triangles) = (0usize, 0usize);
        let mut primary = None;
        for item in &scene.objects {
            let created = panic::catch_unwind(AssertUnwindSafe(|| create_primitive(access, item)));
            if let Err(error) = ensure_gui_epoch(epoch) {
                RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
                return Err(error);
            }
            let object = match created {
                Ok(Ok(object)) => object,
                Ok(Err(error)) => {
                    if matches!(error, BlError::PartialMutation { .. }) {
                        RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
                    }
                    primary = Some(error);
                    break;
                }
                Err(payload) => {
                    RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
                    primary = Some(BlError::DependencyError(format!(
                        "primitive creation panicked: {}",
                        panic_message(payload.as_ref())
                    )));
                    break;
                }
            };
            let object_uid = match object
                .bind(py)
                .getattr("session_uid")
                .and_then(|value| value.extract::<i64>())
            {
                Ok(uid) => uid,
                Err(error) => {
                    primary = Some(error.into());
                    owned.push(OwnedSceneObject {
                        object,
                        object_uid: None,
                        mesh_uid: None,
                    });
                    break;
                }
            };
            if objects_before.contains(&object_uid) {
                primary = Some(BlError::ValueError(
                    "new primitive reused a baseline object ID".into(),
                ));
                owned.push(OwnedSceneObject {
                    object,
                    object_uid: Some(object_uid),
                    mesh_uid: None,
                });
                break;
            }
            let mesh_uid = match object
                .bind(py)
                .getattr("data")
                .and_then(|mesh| mesh.getattr("session_uid"))
                .and_then(|uid| uid.extract::<i64>())
            {
                Ok(uid) => uid,
                Err(error) => {
                    primary = Some(error.into());
                    owned.push(OwnedSceneObject {
                        object,
                        object_uid: Some(object_uid),
                        mesh_uid: None,
                    });
                    break;
                }
            };
            if meshes_before.contains(&mesh_uid) {
                primary = Some(BlError::ValueError(
                    "new primitive reused baseline mesh data".into(),
                ));
                owned.push(OwnedSceneObject {
                    object,
                    object_uid: Some(object_uid),
                    mesh_uid: Some(mesh_uid),
                });
                break;
            }
            let resized = panic::catch_unwind(AssertUnwindSafe(|| {
                object.resize(access, item.placement.scale)
            }));
            match resized {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    primary = Some(error);
                    owned.push(OwnedSceneObject {
                        object,
                        object_uid: Some(object_uid),
                        mesh_uid: Some(mesh_uid),
                    });
                    break;
                }
                Err(payload) => {
                    primary = Some(BlError::DependencyError(format!(
                        "primitive transform panicked: {}",
                        panic_message(payload.as_ref())
                    )));
                    owned.push(OwnedSceneObject {
                        object,
                        object_uid: Some(object_uid),
                        mesh_uid: Some(mesh_uid),
                    });
                    break;
                }
            }
            let snapshot = match panic::catch_unwind(AssertUnwindSafe(|| {
                object.mesh_snapshot(
                    access,
                    MeshSnapshotSource::Original,
                    MeshCoordinateSpace::World,
                    &MeshSnapshotOptions::default(),
                )
            })) {
                Ok(Ok(snapshot)) => snapshot,
                Ok(Err(error)) => {
                    primary = Some(error);
                    owned.push(OwnedSceneObject {
                        object,
                        object_uid: Some(object_uid),
                        mesh_uid: Some(mesh_uid),
                    });
                    break;
                }
                Err(payload) => {
                    primary = Some(BlError::DependencyError(format!(
                        "mesh snapshot panicked: {}",
                        panic_message(payload.as_ref())
                    )));
                    owned.push(OwnedSceneObject {
                        object,
                        object_uid: Some(object_uid),
                        mesh_uid: Some(mesh_uid),
                    });
                    break;
                }
            };
            if snapshot
                .positions
                .iter()
                .flatten()
                .any(|v| !v.is_finite() || v.abs() > 1_000_000.0)
            {
                primary = Some(BlError::ValueError(
                    "snapshot contains world coordinates outside +/-1000000".into(),
                ));
                owned.push(OwnedSceneObject {
                    object,
                    object_uid: Some(object_uid),
                    mesh_uid: Some(mesh_uid),
                });
                break;
            }
            if snapshot.positions.len() > MAX_SCENE_VERTICES
                || snapshot.triangles.len() > MAX_SCENE_TRIANGLES
                || snapshot
                    .triangles
                    .iter()
                    .flatten()
                    .any(|index| *index as usize >= snapshot.positions.len())
            {
                primary = Some(BlError::ValueError(
                    "snapshot geometry exceeds protocol bounds or has invalid indices".into(),
                ));
                owned.push(OwnedSceneObject {
                    object,
                    object_uid: Some(object_uid),
                    mesh_uid: Some(mesh_uid),
                });
                break;
            }
            if snapshot.triangles.iter().any(|triangle| {
                let a = snapshot.positions[triangle[0] as usize];
                let b = snapshot.positions[triangle[1] as usize];
                let c = snapshot.positions[triangle[2] as usize];
                let ab = [
                    f64::from(b[0]) - f64::from(a[0]),
                    f64::from(b[1]) - f64::from(a[1]),
                    f64::from(b[2]) - f64::from(a[2]),
                ];
                let ac = [
                    f64::from(c[0]) - f64::from(a[0]),
                    f64::from(c[1]) - f64::from(a[1]),
                    f64::from(c[2]) - f64::from(a[2]),
                ];
                let cross = [
                    ab[1] * ac[2] - ab[2] * ac[1],
                    ab[2] * ac[0] - ab[0] * ac[2],
                    ab[0] * ac[1] - ab[1] * ac[0],
                ];
                let area_squared = cross.iter().map(|value| value * value).sum::<f64>();
                !area_squared.is_finite() || area_squared == 0.0
            }) {
                primary = Some(BlError::ValueError(
                    "snapshot contains a degenerate triangle".into(),
                ));
                owned.push(OwnedSceneObject {
                    object,
                    object_uid: Some(object_uid),
                    mesh_uid: Some(mesh_uid),
                });
                break;
            }
            actual_vertices += snapshot.positions.len();
            actual_triangles += snapshot.triangles.len();
            if actual_vertices > MAX_SCENE_VERTICES || actual_triangles > MAX_SCENE_TRIANGLES {
                primary = Some(BlError::ValueError(
                    "scene snapshot exceeds total geometry limits".into(),
                ));
                owned.push(OwnedSceneObject {
                    object,
                    object_uid: Some(object_uid),
                    mesh_uid: Some(mesh_uid),
                });
                break;
            }
            let mut triangles = snapshot.triangles;
            if snapshot.mirrored {
                for triangle in &mut triangles {
                    triangle.swap(1, 2);
                }
            }
            output.push(SceneObjectOutput {
                name: item.name.clone(),
                positions: snapshot.positions,
                triangles,
                color: item.color,
            });
            owned.push(OwnedSceneObject {
                object,
                object_uid: Some(object_uid),
                mesh_uid: Some(mesh_uid),
            });
        }
        let cleanup = panic::catch_unwind(AssertUnwindSafe(|| {
            cleanup_scene(
                owned,
                access,
                &objects,
                &meshes,
                &objects_before,
                &meshes_before,
                &materials,
                &materials_before,
                epoch,
            )
        }))
        .unwrap_or_else(|payload| {
            Err(BlError::DependencyError(format!(
                "scene cleanup panicked; deletion state may be uncertain: {}",
                panic_message(payload.as_ref())
            )))
        });
        if let Err(error) = ensure_gui_epoch(epoch) {
            RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
            return Err(error);
        }
        let context_restore = panic::catch_unwind(AssertUnwindSafe(|| context_before.restore(py)))
            .unwrap_or_else(|payload| {
                Err(BlError::DependencyError(format!(
                    "scene context restoration panicked; Blender context may be uncertain: {}",
                    panic_message(payload.as_ref())
                )))
            });
        if let Err(error) = ensure_gui_epoch(epoch) {
            RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
            return Err(error);
        }
        let cleanup = match (cleanup, context_restore) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
            (Err(cleanup), Err(restore)) => Err(BlError::PrimaryAndCleanup {
                primary: Box::new(cleanup),
                cleanup: Box::new(restore),
            }),
        };
        if cleanup.is_err() {
            RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
        }
        match (primary, cleanup) {
            (Some(primary), Err(cleanup)) => Err(BlError::PrimaryAndCleanup {
                primary: Box::new(primary),
                cleanup: Box::new(cleanup),
            }),
            (Some(primary), Ok(())) => Err(primary),
            (None, Err(cleanup)) => Err(cleanup),
            (None, Ok(())) => serde_json::to_string(&SceneOutput {
                schema: "blr-scene-v1",
                objects: output,
            })
            .map_err(|e| BlError::ValueError(format!("scene output encoding failed: {e}"))),
        }
    })
}

fn create_primitive(
    access: SessionAccess<'_, '_>,
    item: &ValidatedSceneObject,
) -> BlResult<Object> {
    match item.primitive {
        MeshPrimitive::Torus {
            major_segments,
            minor_segments,
            radii,
            generate_uvs,
        } => Object::try_new_mesh_primitive_torus(
            access,
            item.placement.location,
            item.placement.rotation,
            major_segments,
            minor_segments,
            radii,
            if generate_uvs {
                PrimitiveUvs::Generate
            } else {
                PrimitiveUvs::Skip
            },
        ),
        primitive => Object::try_new_mesh_primitive(
            access,
            primitive,
            PrimitivePlacement {
                scale: [1.0; 3],
                ..item.placement
            },
        ),
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "cleanup takes each Blender collection with its pre-scene inventory and the lease epoch"
)]
fn cleanup_scene<'py>(
    mut owned: Vec<OwnedSceneObject>,
    access: SessionAccess<'_, 'py>,
    objects: &Bound<'py, PyAny>,
    meshes: &Bound<'py, PyAny>,
    objects_before: &HashSet<i64>,
    meshes_before: &HashSet<i64>,
    materials: &Bound<'py, PyAny>,
    materials_before: &HashSet<i64>,
    expected_epoch: u64,
) -> BlResult<()> {
    let mut first_error = None;
    while let Some(item) = owned.pop() {
        ensure_gui_epoch(expected_epoch)?;
        if item
            .object_uid
            .is_some_and(|uid| objects_before.contains(&uid))
        {
            record_cleanup_error(
                &mut first_error,
                BlError::DependencyError("refusing to delete a baseline object identity".into()),
            );
            continue;
        }
        if item.object_uid.is_none() {
            record_cleanup_error(
                &mut first_error,
                BlError::DependencyError(
                    "object session_uid unavailable; attempting delete through exact constructor handle".into(),
                ),
            );
        }
        let deletion = item.object.delete(access);
        ensure_gui_epoch(expected_epoch)?;
        if let Err(error) = deletion {
            record_cleanup_error(&mut first_error, error);
        }
        let Some(mesh_uid) = item.mesh_uid else {
            record_cleanup_error(
                &mut first_error,
                BlError::DependencyError(
                    "created mesh session_uid unavailable; refusing removal without exact identity"
                        .into(),
                ),
            );
            continue;
        };
        match find_id_by_session_uid(meshes, mesh_uid) {
            Ok(Some(mesh)) if !meshes_before.contains(&mesh_uid) => {
                match mesh
                    .getattr("users")
                    .and_then(|users| users.extract::<usize>())
                {
                    Ok(0) => {
                        let removal = meshes.call_method1("remove", (&mesh,));
                        ensure_gui_epoch(expected_epoch)?;
                        if let Err(error) = removal {
                            record_cleanup_error(&mut first_error, error.into());
                        }
                    }
                    Ok(users) => {
                        record_cleanup_error(
                            &mut first_error,
                            BlError::ValueError(format!("owned mesh still has {users} users")),
                        );
                    }
                    Err(error) => {
                        record_cleanup_error(&mut first_error, error.into());
                    }
                }
            }
            Ok(_) => {}
            Err(error) => {
                record_cleanup_error(&mut first_error, error);
            }
        }
    }
    ensure_gui_epoch(expected_epoch)?;
    for (label, collection, expected) in [
        ("objects", objects, objects_before),
        ("meshes", meshes, meshes_before),
        ("materials", materials, materials_before),
    ] {
        match id_session_uids(collection) {
            Ok(actual) if &actual == expected => {}
            Ok(_) => {
                record_cleanup_error(
                    &mut first_error,
                    BlError::ValueError(format!(
                        "baseline {label} inventory changed after cleanup"
                    )),
                );
            }
            Err(error) => {
                record_cleanup_error(&mut first_error, error);
            }
        }
    }
    match first_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn record_cleanup_error(first: &mut Option<BlError>, next: BlError) {
    *first = Some(match first.take() {
        Some(previous) => BlError::PrimaryAndCleanup {
            primary: Box::new(previous),
            cleanup: Box::new(next),
        },
        None => next,
    });
}

fn panic_message(payload: &(dyn Any + Send)) -> &str {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("non-string panic payload")
}

#[pymodule]
fn _blr_browser_probe(module: &Bound<'_, PyModule>) -> PyResult<()> {
    use blr::raw::pyo3::types::PyModuleMethods;

    module.add(
        "GuiRuntimeUncertainError",
        module.py().get_type::<GuiRuntimeUncertainError>(),
    )?;
    module.add_function(wrap_pyfunction!(run_cube_probe, module)?)?;
    module.add_function(wrap_pyfunction!(run_scene, module)?)?;
    module.add_function(wrap_pyfunction!(create_gui_scene, module)?)?;
    module.add_function(wrap_pyfunction!(run_python_gui_scene, module)?)?;
    module.add_function(wrap_pyfunction!(run_python_scene, module)?)?;
    module.add_function(wrap_pyfunction!(snapshot_gui_scene, module)?)?;
    module.add_function(wrap_pyfunction!(reset_gui_scene, module)?)?;
    module.add_function(wrap_pyfunction!(invalidate_gui_scene, module)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        GUI_LEASE_EPOCH, GuiOperationGuard, GuiOwnedId, MAX_PYTHON_SOURCE, MAX_SCENE_TEXT,
        MeshPrimitive, PrimitiveFill, PrimitivePlacement, RUNTIME_CLEANUP_UNCERTAIN, SceneCommand,
        TorusRadii, id_inventories, newly_created_ids, normalize_scene, remove_created_ids,
        remove_leased_ids, run_python_scene, with_relinquished,
    };
    use blr::BlError;
    use pyo3::exceptions::{PyLookupError, PyTypeError};
    use pyo3::prelude::{Bound, PyAny, PyResult, Python};
    use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods};
    use serde::Deserialize;
    use serde_json::Value;
    use std::collections::{BTreeSet, HashMap};
    use std::ffi::CString;
    use std::sync::Mutex;
    use std::sync::atomic::Ordering;

    #[derive(Deserialize)]
    struct Fixtures {
        schema: String,
        cases: Vec<FixtureCase>,
    }

    #[derive(Deserialize)]
    struct FixtureCase {
        id: String,
        #[serde(rename = "bridgeAccept")]
        bridge_accept: bool,
        #[serde(rename = "commandText")]
        command_text: String,
        repeat: Option<Repeat>,
    }

    #[derive(Deserialize)]
    struct Repeat {
        token: String,
        count: usize,
    }

    #[test]
    fn shared_protocol_fixtures_match_bridge_acceptance() {
        let fixtures: Fixtures = serde_json::from_str(include_str!("../../protocol/fixtures.json"))
            .expect("shared protocol fixtures must be valid JSON");
        assert_eq!(fixtures.schema, "blr-scene-protocol-fixtures-v1");
        assert!(
            !fixtures.cases.is_empty(),
            "shared fixtures must not be empty"
        );

        for fixture in fixtures.cases {
            let command_text = match fixture.repeat {
                Some(repeat) => fixture
                    .command_text
                    .replace(&repeat.token, &repeat.token.repeat(repeat.count)),
                None => fixture.command_text,
            };
            let accepted = command_text.len() <= MAX_SCENE_TEXT
                && serde_json::from_str::<SceneCommand>(&command_text)
                    .map_err(|_| ())
                    .and_then(|command| normalize_scene(&command).map_err(|_| ()))
                    .is_ok();
            assert_eq!(
                accepted, fixture.bridge_accept,
                "fixture {} bridge acceptance mismatch",
                fixture.id
            );
        }
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        clippy::float_cmp,
        reason = "one fixture checks every primitive; its values round-trip exactly through JSON"
    )]
    fn normalization_resolves_defaults_and_explicit_values_for_every_primitive() {
        let command: SceneCommand = serde_json::from_str(
            r#"{"schema":"blr-scene-commands-v1","objects":[
                {"kind":"cube","name":"cube"},
                {"kind":"plane","name":"plane"},
                {"kind":"uv_sphere","name":"sphere"},
                {"kind":"cylinder","name":"cylinder"},
                {"kind":"cone","name":"cone"},
                {"kind":"torus","name":"torus"},
                {"kind":"cube","name":"cube-explicit","size":2.5,"location":[1,2,3],"rotation":[0.1,0.2,0.3],"scale":[2,3,4],"color":[0.1,0.2,0.3,0.4]},
                {"kind":"plane","name":"plane-explicit","size":3.5},
                {"kind":"uv_sphere","name":"sphere-explicit","segments":20,"ring_count":9,"radius":1.5},
                {"kind":"cylinder","name":"cylinder-explicit","segments":24,"radius":0.75,"depth":3.5},
                {"kind":"cone","name":"cone-explicit","segments":18,"radius1":1.25,"radius2":0.5,"depth":4.5},
                {"kind":"torus","name":"torus-explicit","major_segments":40,"minor_segments":16,"major_radius":1.5,"minor_radius":0.4,"location":[4,5,6],"rotation":[0.3,0.2,0.1],"scale":[2,3,4]}
            ]}"#,
        )
        .expect("normalized-value command must deserialize");
        let scene = normalize_scene(&command).expect("all six primitive kinds must normalize");
        let defaults = &scene.objects[..6];
        let explicit = &scene.objects[6..];

        assert_eq!(
            defaults[0].primitive,
            MeshPrimitive::Cube {
                size: 1.0,
                calc_uvs: true
            }
        );
        assert_eq!(
            defaults[1].primitive,
            MeshPrimitive::Plane {
                size: 2.0,
                calc_uvs: true
            }
        );
        assert_eq!(
            defaults[2].primitive,
            MeshPrimitive::UvSphere {
                segments: 16,
                ring_count: 8,
                radius: 1.0,
                calc_uvs: true
            }
        );
        assert_eq!(
            defaults[3].primitive,
            MeshPrimitive::Cylinder {
                vertices: 32,
                radius: 1.0,
                depth: 2.0,
                end_fill_type: PrimitiveFill::Ngon,
                calc_uvs: true
            }
        );
        assert_eq!(
            defaults[4].primitive,
            MeshPrimitive::Cone {
                vertices: 32,
                radius1: 1.0,
                radius2: 0.0,
                depth: 2.0,
                end_fill_type: PrimitiveFill::Ngon,
                calc_uvs: true
            }
        );
        assert_eq!(
            defaults[5].primitive,
            MeshPrimitive::Torus {
                major_segments: 32,
                minor_segments: 12,
                radii: TorusRadii::MajorMinor {
                    major_radius: 1.0,
                    minor_radius: 0.25
                },
                generate_uvs: true
            }
        );
        assert!(
            defaults
                .iter()
                .all(|item| item.placement == PrimitivePlacement::default()),
            "default placements are preserved"
        );
        assert!(
            defaults.iter().all(|item| item.color == [1.0; 4]),
            "default colors are preserved"
        );

        assert_eq!(
            explicit[0].primitive,
            MeshPrimitive::Cube {
                size: 2.5,
                calc_uvs: true
            }
        );
        assert_eq!(
            explicit[1].primitive,
            MeshPrimitive::Plane {
                size: 3.5,
                calc_uvs: true
            }
        );
        assert_eq!(
            explicit[2].primitive,
            MeshPrimitive::UvSphere {
                segments: 20,
                ring_count: 9,
                radius: 1.5,
                calc_uvs: true
            }
        );
        assert_eq!(
            explicit[3].primitive,
            MeshPrimitive::Cylinder {
                vertices: 24,
                radius: 0.75,
                depth: 3.5,
                end_fill_type: PrimitiveFill::Ngon,
                calc_uvs: true
            }
        );
        assert_eq!(
            explicit[4].primitive,
            MeshPrimitive::Cone {
                vertices: 18,
                radius1: 1.25,
                radius2: 0.5,
                depth: 4.5,
                end_fill_type: PrimitiveFill::Ngon,
                calc_uvs: true
            }
        );
        assert_eq!(
            explicit[5].primitive,
            MeshPrimitive::Torus {
                major_segments: 40,
                minor_segments: 16,
                radii: TorusRadii::MajorMinor {
                    major_radius: 1.5,
                    minor_radius: 0.4
                },
                generate_uvs: true
            }
        );
        assert_eq!(
            explicit[0].placement,
            PrimitivePlacement {
                location: [1.0, 2.0, 3.0],
                rotation: [0.1, 0.2, 0.3],
                scale: [2.0, 3.0, 4.0]
            }
        );
        assert_eq!(explicit[0].color, [0.1, 0.2, 0.3, 0.4]);
        assert_eq!(
            explicit[5].placement,
            PrimitivePlacement {
                location: [4.0, 5.0, 6.0],
                rotation: [0.3, 0.2, 0.1],
                scale: [2.0, 3.0, 4.0]
            }
        );
    }

    #[test]
    fn normalization_preserves_error_precedence() {
        let command: SceneCommand = serde_json::from_str(
            r#"{"schema":"unsupported","objects":[{"kind":"cube","name":"","radius":-1}] }"#,
        )
        .expect("raw command must parse");
        assert_eq!(
            normalize_scene(&command).unwrap_err().to_string(),
            "Value error: unsupported scene command schema"
        );

        let command: SceneCommand = serde_json::from_str(
            r#"{"schema":"blr-scene-commands-v1","objects":[{"kind":"cube","name":"","radius":-1}] }"#,
        )
        .expect("raw command must parse");
        assert_eq!(
            normalize_scene(&command).unwrap_err().to_string(),
            "Value error: parameter 'radius' does not apply to Cube"
        );
    }

    #[test]
    fn cone_top_radius_obeys_scaled_minimum_feature_and_keeps_tip() {
        for command_text in [
            r#"{"schema":"blr-scene-commands-v1","objects":[{"kind":"cone","name":"tiny-top","radius2":0.00005}]}"#,
            r#"{"schema":"blr-scene-commands-v1","objects":[{"kind":"cone","name":"scaled-tiny-top","radius2":0.0002,"scale":[0.49,1,1]}]}"#,
        ] {
            let command: SceneCommand =
                serde_json::from_str(command_text).expect("cone command must deserialize");
            assert_eq!(
                normalize_scene(&command).unwrap_err().to_string(),
                "Value error: effective minimum primitive feature must be at least 0.0001 world units"
            );
        }

        for command_text in [
            r#"{"schema":"blr-scene-commands-v1","objects":[{"kind":"cone","name":"tip","radius2":0}]}"#,
            r#"{"schema":"blr-scene-commands-v1","objects":[{"kind":"cone","name":"unit-boundary","radius2":0.0001}]}"#,
            r#"{"schema":"blr-scene-commands-v1","objects":[{"kind":"cone","name":"scaled-boundary","radius2":0.0002,"scale":[0.5,1,1]}]}"#,
        ] {
            let command: SceneCommand =
                serde_json::from_str(command_text).expect("valid cone command must deserialize");
            assert!(
                normalize_scene(&command).is_ok(),
                "cone boundary command normalizes"
            );
        }
    }

    fn fake_data<'py>(py: Python<'py>, source: &str) -> PyResult<Bound<'py, PyAny>> {
        let globals = PyDict::new(py);
        let source = CString::new(source).expect("fake Python source has no NUL");
        py.run(source.as_c_str(), Some(&globals), None)?;
        globals
            .get_item("data")?
            .ok_or_else(|| PyTypeError::new_err("fake bpy.data was not created"))
    }

    fn assert_python_error(error: BlError, py: Python<'_>, expected: &Bound<'_, PyAny>) {
        let BlError::PyError(error) = error else {
            panic!("expected original Python exception, got {error:?}");
        };
        assert!(
            error.is_instance(py, expected),
            "error retains expected Python exception type"
        );
    }

    #[test]
    fn id_inventory_propagates_iterator_getter_and_extraction_errors() {
        Python::initialize();
        Python::attach(|py| {
            for source in [
                r"
class BrokenIterator:
    def __iter__(self): return self
    def __next__(self): raise LookupError('iterator failed')
class Property:
    type = 'COLLECTION'
    identifier = 'objects'
    class fixed_type:
        identifier = 'Object'
class Rna:
    properties = BrokenIterator()
class Data:
    bl_rna = Rna()
data = Data()
",
                r"
class Item:
    @property
    def session_uid(self): raise LookupError('getter failed')
class Property:
    type = 'COLLECTION'
    identifier = 'objects'
    class fixed_type:
        identifier = 'Object'
class Rna:
    properties = [Property()]
class Data:
    bl_rna = Rna()
    objects = [Item()]
data = Data()
",
                r"
class Item:
    session_uid = 'not an integer'
class Property:
    type = 'COLLECTION'
    identifier = 'objects'
    class fixed_type:
        identifier = 'Object'
class Rna:
    properties = [Property()]
class Data:
    bl_rna = Rna()
    objects = [Item()]
data = Data()
",
            ] {
                let data = fake_data(py, source)
                    .expect("fake Python source should execute into a bpy.data fixture");
                let error = id_inventories(&data).unwrap_err();
                let expected = if source.contains("not an integer") {
                    py.get_type::<PyTypeError>().into_any()
                } else {
                    py.get_type::<PyLookupError>().into_any()
                };
                assert_python_error(error, py, &expected);
            }
        });
    }

    #[test]
    fn id_inventory_keeps_duplicate_diagnostic_and_includes_healthy_ids() {
        Python::initialize();
        Python::attach(|py| {
            let data = fake_data(
                py,
                r"
class Item:
    def __init__(self, uid): self.session_uid = uid
class Property:
    type = 'COLLECTION'
    identifier = 'objects'
    class fixed_type:
        identifier = 'Object'
class Rna:
    properties = [Property()]
class Data:
    bl_rna = Rna()
    objects = [Item(17)]
data = Data()
",
            )
            .expect("valid bpy.data fixture should be created");
            let inventory =
                id_inventories(&data).expect("fixture should produce a valid ID inventory");
            assert_eq!(inventory["objects"], [17].into_iter().collect());

            let duplicate_data = fake_data(
                py,
                r"
class Item:
    session_uid = 17
class Property:
    type = 'COLLECTION'
    identifier = 'objects'
    class fixed_type:
        identifier = 'Object'
class Rna:
    properties = [Property()]
class Data:
    bl_rna = Rna()
    objects = [Item(), Item()]
data = Data()
",
            )
            .expect("duplicate-ID fixture should be created");
            let error = id_inventories(&duplicate_data).unwrap_err();
            assert_eq!(
                error.to_string(),
                "Value error: duplicate Blender ID session_uid 17 in bpy.data.objects"
            );
        });
    }

    #[test]
    fn cleanup_inventory_failure_precedes_all_deletion() {
        Python::initialize();
        Python::attach(|py| {
            let data = fake_data(
                py,
                r"
class Item:
    @property
    def session_uid(self): raise LookupError('post-inventory failed')
class Property:
    type = 'COLLECTION'
    identifier = 'objects'
    class fixed_type:
        identifier = 'Object'
class Rna:
    properties = [Property()]
class Collection(list):
    removals = 0
    def remove(self, *args, **kwargs):
        type(self).removals += 1
class Data:
    bl_rna = Rna()
    objects = Collection([Item()])
data = Data()
",
            )
            .expect("cleanup fixture should be created");
            let epoch = GUI_LEASE_EPOCH.load(Ordering::Acquire);
            let error = remove_created_ids(&data, &HashMap::default(), epoch).unwrap_err();
            let expected = py.get_type::<PyLookupError>().into_any();
            assert_python_error(error, py, &expected);
            let removals = data
                .getattr("objects")
                .expect("fake bpy.data should expose objects")
                .getattr("removals")
                .expect("fake objects should expose the removal count")
                .extract::<usize>()
                .expect("fake removal count should be an integer");
            assert_eq!(removals, 0, "incomplete inventory must block deletion");
        });
    }

    #[test]
    fn leased_cleanup_returns_retained_ids_after_removing_unused_ones() {
        Python::initialize();
        Python::attach(|py| {
            let data = fake_data(
                py,
                r"
class Item:
    def __init__(self, uid, users):
        self.session_uid = uid
        self.users = users
class Data:
    objects = []
    meshes = [Item(7, 1), Item(8, 0)]
    def batch_remove(self, ids):
        for removed in ids:
            type(self).meshes.remove(removed)
data = Data()
",
            )
            .expect("lease cleanup fixture should be created");
            let owned = [7, 8].map(|session_uid| GuiOwnedId {
                collection: "meshes".to_owned(),
                session_uid,
            });
            let epoch = GUI_LEASE_EPOCH.load(Ordering::Acquire);
            let retained =
                remove_leased_ids(&data, &owned, epoch).expect("owned lease IDs should be removed");
            assert_eq!(
                retained
                    .iter()
                    .map(|id| (id.collection.as_str(), id.session_uid))
                    .collect::<Vec<_>>(),
                [("meshes", 7)],
                "the lease relinquishes exactly the still-used ID"
            );
            let remaining = data
                .getattr("meshes")
                .expect("fake bpy.data should expose meshes")
                .try_iter()
                .expect("fake meshes should be iterable")
                .map(|item| {
                    item.expect("fake mesh iteration should succeed")
                        .getattr("session_uid")
                        .expect("fake mesh should expose session_uid")
                        .extract::<i64>()
                        .expect("fake session_uid should be an integer")
                })
                .collect::<Vec<_>>();
            assert_eq!(remaining, [7], "only the unused leased ID is removed");
        });
    }

    #[test]
    fn id_inventory_counts_each_id_once_by_skipping_the_all_ids_view() {
        Python::initialize();
        Python::attach(|py| {
            let data = fake_data(
                py,
                r"
class Item:
    def __init__(self, uid): self.session_uid = uid
class Property:
    type = 'COLLECTION'
    def __init__(self, identifier, element):
        self.identifier = identifier
        self.fixed_type = type('Element', (), {'identifier': element})()
class Rna:
    properties = [Property('objects', 'Object'), Property('meshes', 'Mesh'), Property('all_ids', 'ID')]
class Data:
    bl_rna = Rna()
    objects = [Item(1)]
    meshes = [Item(2)]
    all_ids = [Item(1), Item(2)]
data = Data()
",
            )
            .expect("all_ids fixture should be created");
            let after = id_inventories(&data).expect("fixture should produce a valid ID inventory");
            assert_eq!(
                after.keys().map(String::as_str).collect::<BTreeSet<_>>(),
                ["meshes", "objects"].into_iter().collect(),
                "the aggregate all_ids view must not be inventoried"
            );
            let mut created = newly_created_ids(&HashMap::default(), &after)
                .into_iter()
                .map(|id| (id.collection, id.session_uid))
                .collect::<Vec<_>>();
            created.sort_unstable();
            assert_eq!(
                created,
                [("meshes".to_owned(), 2), ("objects".to_owned(), 1)],
                "each new Blender ID is owned exactly once"
            );
        });
    }

    #[test]
    fn relinquished_count_moves_envelopes_to_the_next_schema() {
        let upgraded = with_relinquished(
            r#"{"schema":"blr-gui-scene-v1","lease_token":"gui-2","scene":{"schema":"blr-scene-v1","objects":[]},"missing":[]}"#,
            "blr-gui-scene-v1",
            "blr-gui-scene-v2",
            3,
        )
        .expect("valid GUI envelope should be upgraded");
        let value: Value =
            serde_json::from_str(&upgraded).expect("upgraded GUI envelope should be valid JSON");
        assert_eq!(value["schema"], "blr-gui-scene-v2");
        assert_eq!(value["relinquished"], 3);
        assert_eq!(value["scene"]["schema"], "blr-scene-v1");
        let mut keys = value
            .as_object()
            .expect("upgraded GUI envelope should be a JSON object")
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        keys.sort_unstable();
        assert_eq!(
            keys,
            ["lease_token", "missing", "relinquished", "scene", "schema"]
        );
        let error = with_relinquished(
            r#"{"ok":true,"schema":"blr-python-scene-v1"}"#,
            "blr-python-scene-v1",
            "blr-python-scene-v2",
            0,
        )
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "Value error: GUI envelope does not start with schema blr-python-scene-v1"
        );
    }

    /// Mirrors `web/tests/protocol/spec-rules.test.mjs`: every rule `web/protocol/spec.json`
    /// declares becomes accept and reject probes, and every declared default is the value the
    /// bridge resolves for an omitted or `null` field.
    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one derivation covers every rule the spec declares"
    )]
    fn spec_rules_match_bridge_acceptance_and_defaults() {
        use serde_json::{Map, Value, json};
        use std::collections::HashSet;

        fn number(value: &Value) -> f64 {
            value.as_f64().expect("spec value is a number")
        }
        fn names(value: &Value) -> Vec<String> {
            value
                .as_array()
                .expect("spec name list")
                .iter()
                .map(|name| name.as_str().expect("spec name").to_owned())
                .collect()
        }
        fn with(field: &str, value: Value) -> Value {
            Value::Object(Map::from_iter([(field.to_owned(), value)]))
        }
        fn resolved_parameters(primitive: &MeshPrimitive) -> Vec<(&'static str, f64)> {
            let mut resolved = match *primitive {
                MeshPrimitive::Cube { size, .. } | MeshPrimitive::Plane { size, .. } => {
                    vec![("size", size)]
                }
                MeshPrimitive::UvSphere {
                    segments,
                    ring_count,
                    radius,
                    ..
                } => vec![
                    ("radius", radius),
                    ("segments", f64::from(segments)),
                    ("ring_count", f64::from(ring_count)),
                ],
                MeshPrimitive::Cylinder {
                    vertices,
                    radius,
                    depth,
                    ..
                } => vec![
                    ("radius", radius),
                    ("depth", depth),
                    ("segments", f64::from(vertices)),
                ],
                MeshPrimitive::Cone {
                    vertices,
                    radius1,
                    radius2,
                    depth,
                    ..
                } => vec![
                    ("radius1", radius1),
                    ("radius2", radius2),
                    ("depth", depth),
                    ("segments", f64::from(vertices)),
                ],
                MeshPrimitive::Torus {
                    major_segments,
                    minor_segments,
                    radii:
                        TorusRadii::MajorMinor {
                            major_radius,
                            minor_radius,
                        },
                    ..
                } => vec![
                    ("major_radius", major_radius),
                    ("minor_radius", minor_radius),
                    ("major_segments", f64::from(major_segments)),
                    ("minor_segments", f64::from(minor_segments)),
                ],
                other => panic!("the protocol never resolves {other:?}"),
            };
            resolved.sort_by_key(|(field, _)| *field);
            resolved
        }

        const RAW: &str = "\"@raw@\"";
        let spec: Value = serde_json::from_str(include_str!("../../protocol/spec.json"))
            .expect("protocol spec must be valid JSON");
        let (limits, defaults, bounds, rules) = (
            &spec["limits"],
            &spec["defaults"],
            &spec["bounds"],
            &spec["rules"],
        );
        let fields = spec["fields"].as_object().expect("spec fields");
        let counts = spec["counts"].as_object().expect("spec counts");
        let required = names(&rules["required"]);
        let optional: Vec<String> = names(&fields["common"])
            .into_iter()
            .filter(|field| !required.contains(field))
            .collect();
        let kinds: Vec<&str> = fields
            .keys()
            .map(String::as_str)
            .filter(|kind| *kind != "common")
            .collect();
        let parameters: Vec<(&str, String)> = kinds
            .iter()
            .flat_map(|kind| {
                names(&fields[*kind])
                    .into_iter()
                    .map(|field| (*kind, field))
            })
            .collect();
        let scene =
            |objects: Vec<Value>| json!({"schema": spec["schema"], "objects": objects}).to_string();
        let raw = |objects: Vec<Value>, lexeme: &str| {
            let text = scene(objects);
            assert_eq!(text.matches(RAW).count(), 1, "one raw placeholder");
            text.replace(RAW, lexeme)
        };
        let primitive = |kind: &str, extra: Value| {
            let mut object = json!({"kind": kind, "name": "A"});
            if let (Value::Object(object), Value::Object(extra)) = (&mut object, extra) {
                object.extend(extra);
            }
            object
        };
        let accepts = |text: &str| {
            text.len() <= MAX_SCENE_TEXT
                && serde_json::from_str::<SceneCommand>(text)
                    .map_err(|_| ())
                    .and_then(|command| normalize_scene(&command).map_err(|_| ()))
                    .is_ok()
        };
        let above = |value: f64| value + value.abs() * 1e-7;
        // `rules.integerLexeme`, spelled out because the bridge has no regex dependency.
        assert_eq!(rules["integerLexeme"], "^(?:0|[1-9][0-9]*)$");
        let integer_lexeme = |lexeme: &str| {
            !lexeme.is_empty()
                && lexeme.bytes().all(|byte| byte.is_ascii_digit())
                && (lexeme == "0" || !lexeme.starts_with('0'))
        };

        let mut probes: Vec<(String, bool, String)> = Vec::new();
        let mut add = |id: String, accept: bool, text: String| probes.push((id, accept, text));
        for kind in &kinds {
            let text = scene(vec![primitive(kind, json!({}))]);
            add(format!("{kind}: defaults only"), true, text);
        }
        for key in names(&rules["document"]) {
            let mut document = json!({"schema": spec["schema"], "objects": []});
            document.as_object_mut().expect("document").remove(&key);
            add(
                format!("document without {key}"),
                false,
                document.to_string(),
            );
        }
        let extra = json!({"schema": spec["schema"], "objects": [], "extra": 1});
        add(
            "document with an extra field".into(),
            false,
            extra.to_string(),
        );
        let schema = format!("{}x", spec["schema"].as_str().expect("spec schema"));
        let other = json!({"schema": schema, "objects": []});
        add(
            "document with another schema".into(),
            false,
            other.to_string(),
        );
        for objects in [json!({}), json!("cube"), Value::Null, json!(1)] {
            let document = json!({"schema": spec["schema"], "objects": objects});
            add(
                format!("document objects {objects}"),
                false,
                document.to_string(),
            );
        }
        let object_limit = usize::try_from(limits["objects"].as_u64().expect("object limit"))
            .expect("object limit fits usize");
        let cubes = |count: usize| {
            let cubes =
                (0..count).map(|index| primitive("cube", json!({"name": format!("A{index}")})));
            scene(cubes.collect())
        };
        add(
            "document at the object limit".into(),
            true,
            cubes(object_limit),
        );
        add(
            "document over the object limit".into(),
            false,
            cubes(object_limit + 1),
        );
        let duplicate = scene(vec![primitive("cube", json!({}))])
            .replace("\"name\":\"A\"", "\"name\":\"A\",\"name\":\"B\"");
        add("duplicate object key".into(), false, duplicate);

        for field in &required {
            let mut object = primitive("cube", json!({}));
            object.as_object_mut().expect("object").remove(field);
            add(
                format!("required {field} omitted"),
                false,
                scene(vec![object]),
            );
            let text = scene(vec![primitive("cube", with(field, Value::Null))]);
            add(format!("required {field} null"), false, text);
        }
        for field in &optional {
            let text = scene(vec![primitive("cube", with(field, Value::Null))]);
            add(format!("common {field} null rejects"), false, text);
            let text = scene(vec![primitive(
                "cube",
                with(field, defaults[field].clone()),
            )]);
            add(format!("common {field} default accepts"), true, text);
        }
        for (kind, field) in &parameters {
            let key = format!("{kind}.{field}");
            let text = scene(vec![primitive(kind, with(field, Value::Null))]);
            add(format!("{key} null selects the default"), true, text);
            let text = scene(vec![primitive(kind, with(field, defaults[&key].clone()))]);
            add(format!("{key} default accepts"), true, text);
            for other in kinds
                .iter()
                .filter(|other| !names(&fields[**other]).contains(field))
            {
                let text = scene(vec![primitive(other, with(field, Value::Null))]);
                add(format!("{key} unknown on {other}"), false, text);
            }
        }
        let text = scene(vec![primitive("cube", json!({"extra": 1}))]);
        add("unknown field".into(), false, text);

        for kind in [json!(1), json!("nope"), json!([]), json!({})] {
            let text = scene(vec![json!({"kind": kind, "name": "A"})]);
            add(format!("kind {kind}"), false, text);
        }
        let name_rule = &rules["name"];
        let flag = |key: &str| name_rule[key].as_bool().expect("name rule flag");
        let name_limit = name_rule["maximumUtf8Bytes"].as_str().expect("limit name");
        let name_bytes = usize::try_from(limits[name_limit].as_u64().expect("name byte limit"))
            .expect("name byte limit fits usize");
        for (id, name, accept) in [
            ("number", json!(1), false),
            ("empty", json!(""), !flag("nonEmpty")),
            ("NUL", json!("A\0"), !flag("forbidNul")),
            ("at the byte limit", json!("a".repeat(name_bytes)), true),
            (
                "over the byte limit",
                json!("a".repeat(name_bytes + 1)),
                false,
            ),
            (
                "multibyte at the byte limit",
                json!("\u{e9}".repeat(name_bytes / 2)),
                true,
            ),
            (
                "multibyte over the byte limit",
                json!(format!("{}a", "\u{e9}".repeat(name_bytes / 2))),
                false,
            ),
        ] {
            let text = scene(vec![primitive("cube", with("name", name))]);
            add(format!("name {id}"), accept, text);
        }
        let text = scene(vec![
            primitive("cube", json!({})),
            primitive("plane", json!({})),
        ]);
        add("duplicate names".into(), !flag("unique"), text);

        let vector_limit = bounds["vector3"]["maximumAbs"]
            .as_str()
            .expect("limit name");
        let vector_abs = number(&limits[vector_limit]);
        let types = rules["types"].as_object().expect("spec types");
        let vector_fields = types.iter().filter(|(_, kind)| *kind == "vector3");
        for (field, _) in vector_fields {
            for value in [
                json!("0"),
                json!([0, 0]),
                json!([1, 1, 1, 1]),
                json!([1, "1", 1]),
                json!([1, true, 1]),
                json!([1, null, 1]),
                json!({"x": 1}),
            ] {
                let id = format!("{field} {value}");
                add(
                    id,
                    false,
                    scene(vec![primitive("cube", with(field, value))]),
                );
            }
            let nonzero = bounds[field]["nonzero"].as_bool().unwrap_or(false);
            for axis in 0..3 {
                let vector = |component: Value| {
                    let mut vector = vec![json!(1), json!(1), json!(1)];
                    vector[axis] = component;
                    primitive("cube", with(field, Value::Array(vector)))
                };
                for (id, component, accept) in [
                    ("at +vector3 bound", json!(vector_abs), true),
                    ("at -vector3 bound", json!(-vector_abs), true),
                    ("above bound", json!(above(vector_abs)), false),
                    ("zero", json!(0), !nonzero),
                ] {
                    add(
                        format!("{field}[{axis}] {id}"),
                        accept,
                        scene(vec![vector(component)]),
                    );
                }
                let text = raw(vec![vector(json!("@raw@"))], "1e400");
                add(format!("{field}[{axis}] overflow"), false, text);
            }
        }

        assert_eq!(rules["types"]["color"], "rgba");
        assert_eq!(bounds["color"]["rounding"], "float32");
        for value in [
            json!("1"),
            json!([1, 1, 1]),
            json!([1, 1, 1, 1, 1]),
            json!([1, 1, "1", 1]),
            json!([1, 1, true, 1]),
            json!([1, 1, null, 1]),
        ] {
            let id = format!("color {value}");
            add(
                id,
                false,
                scene(vec![primitive("cube", with("color", value))]),
            );
        }
        let minimum = number(&bounds["color"]["minimum"]);
        let maximum = number(&bounds["color"]["maximum"]);
        for channel in 0..4 {
            for (id, value, accept) in [
                ("minimum", minimum, true),
                ("maximum", maximum, true),
                ("below", minimum - 1e-6, false),
                ("above", maximum + 1e-6, false),
                ("rounds to the maximum", maximum + 2f64.powi(-25), true),
            ] {
                let mut color = vec![json!(0.5); 4];
                color[channel] = json!(value);
                let text = scene(vec![primitive("cube", with("color", Value::Array(color)))]);
                add(format!("color[{channel}] {id}"), accept, text);
            }
        }

        for (kind, field) in &parameters {
            let key = format!("{kind}.{field}");
            let object = |value: Value| primitive(kind, with(field, value));
            if let Some(range) = counts.get(&key) {
                assert_eq!(rules["types"]["count"], "integer");
                let minimum = range[0].as_i64().expect("count minimum");
                let maximum = range[1].as_i64().expect("count maximum");
                for (id, value, accept) in [
                    ("minimum", minimum, true),
                    ("maximum", maximum, true),
                    ("below minimum", minimum - 1, false),
                    ("above maximum", maximum + 1, false),
                ] {
                    add(
                        format!("{key} {id}"),
                        accept,
                        scene(vec![object(json!(value))]),
                    );
                }
                // Every lexeme here denotes the in-range minimum or names no number, so acceptance
                // follows `rules.integerLexeme` alone.
                for lexeme in [
                    format!("{minimum}"),
                    format!("{minimum}.0"),
                    format!("{minimum}e0"),
                    format!("{minimum}E0"),
                    format!("{}e-1", minimum * 10),
                    format!("{minimum}.5"),
                    format!("\"{minimum}\""),
                ] {
                    let accept = integer_lexeme(&lexeme);
                    let text = raw(vec![object(json!("@raw@"))], &lexeme);
                    add(format!("{key} lexeme {lexeme}"), accept, text);
                }
                continue;
            }
            assert_eq!(rules["types"]["dimension"], "number");
            let bound = if bounds[&key].is_object() {
                &bounds[&key]
            } else {
                &bounds["dimension"]
            };
            for value in [json!("1"), json!(true), json!([1])] {
                add(format!("{key} {value}"), false, scene(vec![object(value)]));
            }
            let text = raw(vec![object(json!("@raw@"))], "1e400");
            add(format!("{key} overflow"), false, text);
            let maximum = number(&bound["maximum"]);
            let text = scene(vec![object(json!(above(maximum)))]);
            add(format!("{key} above maximum"), false, text);
            // A torus minor radius at the maximum cannot satisfy minor < major; the constraint
            // probes cover it.
            if key != "torus.minor_radius" {
                add(
                    format!("{key} maximum"),
                    true,
                    scene(vec![object(json!(maximum))]),
                );
            }
            if let Some(minimum) = bound.get("exclusiveMinimum") {
                let text = scene(vec![object(minimum.clone())]);
                add(format!("{key} at the exclusive minimum"), false, text);
            } else {
                let minimum = number(&bound["minimum"]);
                add(
                    format!("{key} minimum"),
                    true,
                    scene(vec![object(json!(minimum))]),
                );
                let text = scene(vec![object(json!(minimum - 0.5))]);
                add(format!("{key} below minimum"), false, text);
            }
        }

        assert_eq!(
            spec["constraints"],
            json!(["torus.minor_radius < torus.major_radius"])
        );
        for (id, extra, accept) in [
            (
                "torus minor equal to major",
                json!({"major_radius": 2, "minor_radius": 2}),
                false,
            ),
            (
                "torus minor just below major",
                json!({"major_radius": 2, "minor_radius": 1.999}),
                true,
            ),
            (
                "torus minor default against a smaller major",
                json!({"major_radius": defaults["torus.minor_radius"]}),
                false,
            ),
        ] {
            add(id.into(), accept, scene(vec![primitive("torus", extra)]));
        }

        // No accepted document nests deeper than the schema, so both sides of the depth limit
        // reject; the browser test locates the limit itself through its error messages.
        assert_eq!(
            rules["nesting"],
            json!({"rootDepth": 0, "maximumDepth": 128})
        );
        let depth = usize::try_from(
            rules["nesting"]["maximumDepth"]
                .as_u64()
                .expect("JSON depth limit"),
        )
        .expect("JSON depth limit fits usize");
        for (id, levels) in [("at", depth), ("over", depth + 1)] {
            let nested = format!("{}{}", "[".repeat(levels), "]".repeat(levels));
            let text = scene(Vec::new()).replacen("[]", &nested, 1);
            add(
                format!("objects nested {id} the JSON depth limit"),
                false,
                text,
            );
        }

        assert!(probes.len() > 250, "{} spec probes", probes.len());
        let ids: HashSet<&str> = probes.iter().map(|(id, ..)| id.as_str()).collect();
        assert_eq!(ids.len(), probes.len(), "probe ids are unique");
        let wrong: Vec<&str> = probes
            .iter()
            .filter(|(_, accept, text)| accepts(text) != *accept)
            .map(|(id, ..)| id.as_str())
            .collect();
        assert!(
            wrong.is_empty(),
            "bridge disagrees with spec probes: {wrong:?}"
        );

        let resolve = |kind: &str, extra: Value| {
            let text = scene(vec![primitive(kind, extra)]);
            let command: SceneCommand =
                serde_json::from_str(&text).expect("default probe must deserialize");
            normalize_scene(&command)
                .expect("default probe must normalize")
                .objects
                .remove(0)
        };
        let vector = |value: &Value| -> [f64; 3] {
            let values: Vec<f64> = value
                .as_array()
                .expect("vector")
                .iter()
                .map(number)
                .collect();
            values.try_into().expect("three components")
        };
        for kind in &kinds {
            let omitted = resolve(kind, json!({}));
            let nulls = names(&fields[*kind])
                .into_iter()
                .map(|field| (field, Value::Null));
            let nulled = resolve(kind, Value::Object(nulls.collect()));
            assert_eq!(
                omitted, nulled,
                "{kind}: null and omitted parameters resolve alike"
            );
            let mut declared: Vec<(String, f64)> = names(&fields[*kind])
                .into_iter()
                .map(|field| {
                    let value = number(&defaults[format!("{kind}.{field}").as_str()]);
                    (field, value)
                })
                .collect();
            declared.sort_by(|left, right| left.0.cmp(&right.0));
            let resolved: Vec<(String, f64)> = resolved_parameters(&omitted.primitive)
                .into_iter()
                .map(|(field, value)| (field.to_owned(), value))
                .collect();
            assert_eq!(
                resolved, declared,
                "{kind}: resolved defaults match the spec"
            );
            assert_eq!(
                omitted.placement,
                PrimitivePlacement {
                    location: vector(&defaults["location"]),
                    rotation: vector(&defaults["rotation"]),
                    scale: vector(&defaults["scale"]),
                },
                "{kind}: placement defaults match the spec"
            );
            let color: Vec<f64> = defaults["color"]
                .as_array()
                .expect("color")
                .iter()
                .map(number)
                .collect();
            assert_eq!(
                omitted.color.map(f64::from).to_vec(),
                color,
                "{kind}: color default"
            );
        }
    }

    /// Serializes the tests below, which drive process-wide bridge state.
    static BRIDGE_STATE: Mutex<()> = Mutex::new(());

    /// Page Python can import this module, so a Python scene must not run inside a GUI scene
    /// operation, nor start one, since each side's cleanup would remove IDs the other still owns.
    #[test]
    fn python_scene_refuses_while_a_gui_operation_is_active() {
        let _state = BRIDGE_STATE
            .lock()
            .expect("an earlier bridge-state test panicked while holding the lock");
        Python::initialize();
        Python::attach(|py| {
            let outer = GuiOperationGuard::acquire().expect("no GUI operation is active");
            let error = run_python_scene(py, "pass").expect_err("nested Python scene must fail");
            assert!(
                error
                    .to_string()
                    .contains("a GUI scene operation is already in progress"),
                "unexpected error: {error}"
            );
            drop(outer);
        });
    }

    #[test]
    fn python_scene_refuses_after_uncertain_cleanup() {
        let _state = BRIDGE_STATE
            .lock()
            .expect("an earlier bridge-state test panicked while holding the lock");
        Python::initialize();
        Python::attach(|py| {
            RUNTIME_CLEANUP_UNCERTAIN.store(true, Ordering::Release);
            let result = run_python_scene(py, "pass");
            RUNTIME_CLEANUP_UNCERTAIN.store(false, Ordering::Release);
            let error = result.expect_err("an uncertain runtime must refuse Python scenes");
            assert!(
                error.to_string().contains("restart Blender"),
                "unexpected error: {error}"
            );
            assert!(
                GuiOperationGuard::acquire().is_ok(),
                "refusal must not hold the guard"
            );
        });
    }

    #[test]
    fn oversized_python_source_fails_as_json_without_running() {
        let _state = BRIDGE_STATE
            .lock()
            .expect("an earlier bridge-state test panicked while holding the lock");
        Python::initialize();
        Python::attach(|py| {
            let source = "#".repeat(MAX_PYTHON_SOURCE + 1);
            let text = run_python_scene(py, &source).expect("oversized source reports as JSON");
            let value: Value = serde_json::from_str(&text).expect("valid JSON");
            assert_eq!(value["ok"], Value::Bool(false), "{text}");
            assert!(
                text.contains("Python source exceeds 262144 UTF-8 bytes"),
                "{text}"
            );
            assert!(
                GuiOperationGuard::acquire().is_ok(),
                "refusal must not hold the guard"
            );

            // A source of exactly the limit is accepted; it then fails only because this test
            // process has no Blender.
            let at_limit = run_python_scene(py, &"#".repeat(MAX_PYTHON_SOURCE))
                .expect_err("without bpy an accepted source fails to start Blender");
            assert!(
                at_limit.to_string().contains("bpy"),
                "unexpected error: {at_limit}"
            );
        });
    }

    #[test]
    fn cube_size_accepts_only_finite_sizes_in_range() {
        for size in [super::MIN_CUBE_SIZE, 1.0, super::MAX_CUBE_SIZE] {
            super::validate_cube_size(size)
                .unwrap_or_else(|error| panic!("size {size} must be accepted: {error}"));
        }
        for size in [
            f64::NAN,
            f64::INFINITY,
            super::MIN_CUBE_SIZE / 2.0,
            super::MAX_CUBE_SIZE * 2.0,
        ] {
            assert!(
                matches!(super::validate_cube_size(size), Err(BlError::ValueError(_))),
                "size {size} must be rejected as a value error"
            );
        }
    }

    #[test]
    fn cube_validation_reports_counts_for_an_exact_cube() {
        let positions: Vec<[f32; 3]> = (0..8_u8)
            .map(|corner| [0, 1, 2].map(|axis| if corner >> axis & 1 == 1 { 1.0 } else { -1.0 }))
            .collect();
        let report = super::validate_cube(&positions, 12, 12, 2.0).expect("exact cube validates");
        assert_eq!(
            report,
            super::CubeReport {
                size: 2.0,
                vertices: 8,
                edges: 12,
                triangles: 12,
            },
            "report names each observed count"
        );
        assert!(
            matches!(
                super::validate_cube(&positions, 12, 12, 4.0),
                Err(BlError::ValueError(_))
            ),
            "corners of a different size must be rejected"
        );
    }

    #[test]
    fn cleanup_outcome_keeps_the_primary_and_pairs_both_failures() {
        let value = || -> blr::BlResult<u8> { Ok(7) };
        let error = |text: &str| BlError::ValueError(text.to_owned());
        assert_eq!(
            super::with_cleanup(value(), Ok(())).ok(),
            Some(7),
            "both succeed"
        );
        assert!(
            matches!(super::with_cleanup(value(), Err(error("c"))), Err(BlError::ValueError(m)) if m == "c"),
            "cleanup failure alone surfaces"
        );
        assert!(
            matches!(super::with_cleanup::<u8>(Err(error("p")), Ok(())), Err(BlError::ValueError(m)) if m == "p"),
            "primary failure alone surfaces"
        );
        assert!(
            matches!(
                super::with_cleanup::<u8>(Err(error("p")), Err(error("c"))),
                Err(BlError::PrimaryAndCleanup { primary, cleanup })
                    if matches!(*primary, BlError::ValueError(ref m) if m == "p")
                        && matches!(*cleanup, BlError::ValueError(ref m) if m == "c")
            ),
            "both failures are paired in order"
        );
    }

    #[test]
    fn panic_guard_turns_a_panic_into_a_dependency_error() {
        let caught = super::catch_panic::<()>("probe step panicked", || panic!("boom"));
        assert!(
            matches!(caught, Err(BlError::DependencyError(ref m)) if m == "probe step panicked: boom"),
            "panic message is prefixed with the context, got {caught:?}"
        );
        assert_eq!(
            super::catch_panic("probe step panicked", || Ok(3_u8)).ok(),
            Some(3),
            "a normal result passes through"
        );
    }
}
