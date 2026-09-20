//! Geometry-readback ergonomics for generated [`Mesh`] values and owned evaluated meshes.
//!
//! [`MeshGeometryExt`] reads a mesh's vertex positions, normals, triangulated faces, and polygon
//! indices back into Rust. An [`EvaluatedMesh`] is an opaque, owned temporary created by
//! [`crate::ObjectExt::evaluated_mesh`] or [`crate::ObjectExt::with_evaluated_mesh`]; its generated
//! mesh handle is intentionally private so a dependency-graph view cannot escape the resource
//! lifetime.
//!
//! Bulk reads use bpy's `foreach_get` fast path. `foreach_get` fills a *pre-sized Python buffer in
//! place* — a Rust `Vec` handed to it is not filled — so an `array.array` is allocated, filled, and
//! extracted. Positions/normals are in mesh-local space; multiply by the object's `matrix_world`
//! for world space.
//!
//! # Example
//!
//! ```no_run
//! use blr::prelude::*;
//! use blr::Object;
//!
//! let session = BlenderSession::initialize().unwrap();
//! let _blend = BlendProject::empty(&session).unwrap();
//! session
//!     .with_python(|access| {
//!         let py = access.raw_python();
//!         let cube = Object::new_mesh_primitive_cube(
//!             access,
//!             1.0,
//!             true,
//!             [0.0; 3],
//!             [0.0; 3],
//!             [1.0; 3],
//!         )?;
//!         // This is an explicit dynamic `bpy` operation, so it uses the raw Python token.
//!         let depsgraph = blr::bpy::evaluated_depsgraph_get(py)?;
//!         let mut evaluated = cube.evaluated_mesh(access, &depsgraph)?;
//!         let positions = evaluated.positions(access)?;
//!         let _normals = evaluated.normals(access)?;
//!         let _tris = evaluated.triangles(access)?;
//!         let _faces = evaluated.polygon_indices(access)?;
//!         evaluated.close(access)?;
//!         println!("{} vertices", positions.len());
//!         Ok(())
//!     })
//!     .unwrap();
//! ```
use blr_sys::bpy::types::{Mesh, Object, ObjectMethods};
use blr_sys::PyObjectBase;
use pyo3::prelude::*;
use pyo3::{intern, Bound};
use std::{
    collections::HashMap,
    marker::PhantomData,
    panic::{catch_unwind, AssertUnwindSafe},
    rc::Rc,
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex, OnceLock,
    },
    thread::{self, ThreadId},
};

use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::utils::pyx::foreach_get_f32;

/// Stable identity for one evaluated object's single Blender-owned temporary slot.
///
/// The source ID's session UID follows the R0 identity contract, while the evaluated RNA pointer
/// identifies the Blender temporary slot. The document epoch prevents either identity from being
/// reused across a loaded document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct EvaluatedMeshSlotKey {
    document_epoch: u64,
    owner_session_uid: i64,
    evaluated_object: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EvaluatedMeshSlotState {
    Reserved(u64),
    Poisoned,
}

static EVALUATED_MESH_SLOTS: OnceLock<
    Mutex<HashMap<EvaluatedMeshSlotKey, EvaluatedMeshSlotState>>,
> = OnceLock::new();
static NEXT_EVALUATED_MESH_RESERVATION: AtomicU64 = AtomicU64::new(1);

fn evaluated_mesh_slots() -> &'static Mutex<HashMap<EvaluatedMeshSlotKey, EvaluatedMeshSlotState>> {
    EVALUATED_MESH_SLOTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock_evaluated_mesh_slots(
) -> std::sync::MutexGuard<'static, HashMap<EvaluatedMeshSlotKey, EvaluatedMeshSlotState>> {
    evaluated_mesh_slots()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Reservation for one evaluated object's Blender temporary slot.
///
/// This contains only scalar identity, not a Python wrapper, so the process cache cannot keep
/// Blender handles alive. A reservation poisons its key if dropped without an explicit outcome;
/// this is the conservative result for a panic or otherwise interrupted cleanup.
pub(crate) struct EvaluatedMeshReservation {
    key: EvaluatedMeshSlotKey,
    token: u64,
    completed: bool,
}

impl EvaluatedMeshReservation {
    pub(crate) fn reserve(
        document_epoch: u64,
        owner_session_uid: i64,
        evaluated_object: usize,
    ) -> Result<Self> {
        let key = EvaluatedMeshSlotKey {
            document_epoch,
            owner_session_uid,
            evaluated_object,
        };
        let mut slots = lock_evaluated_mesh_slots();
        if let Some(state) = slots.get(&key) {
            let message = match state {
                EvaluatedMeshSlotState::Reserved(_) => {
                    "evaluated object already has an outstanding mesh temporary"
                }
                EvaluatedMeshSlotState::Poisoned => {
                    "evaluated mesh temporary slot is uncertain after cleanup failure"
                }
            };
            return Err(BlError::ValueError(message.to_owned()));
        }

        let token = NEXT_EVALUATED_MESH_RESERVATION
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |token| {
                token.checked_add(1)
            })
            .map_err(|_| {
                BlError::ValueError("evaluated mesh reservation id overflowed".to_owned())
            })?;
        slots.insert(key, EvaluatedMeshSlotState::Reserved(token));
        Ok(Self {
            key,
            token,
            completed: false,
        })
    }

    fn is_active(&self) -> bool {
        let slots = lock_evaluated_mesh_slots();
        matches!(
            slots.get(&self.key),
            Some(EvaluatedMeshSlotState::Reserved(token)) if *token == self.token
        )
    }

    fn finish(&mut self, poison: bool) {
        if self.completed {
            return;
        }
        let mut slots = lock_evaluated_mesh_slots();
        let owned = matches!(
            slots.get(&self.key),
            Some(EvaluatedMeshSlotState::Reserved(token)) if *token == self.token
        );
        if owned {
            if poison {
                slots.insert(self.key, EvaluatedMeshSlotState::Poisoned);
            } else {
                slots.remove(&self.key);
            }
        }
        self.completed = true;
    }

    fn release(mut self) {
        self.finish(false);
    }

    fn poison(mut self) {
        self.finish(true);
    }
}

impl Drop for EvaluatedMeshReservation {
    fn drop(&mut self) {
        // An interrupted clear is unsafe to retry: Blender may have released the temporary before
        // reporting its error. Keep the key unavailable until document lifecycle invalidation.
        self.finish(true);
    }
}

/// Clears all evaluated-mesh slot reservations before Blender replaces its current document.
pub(crate) fn clear_document_cache() {
    if let Some(slots) = EVALUATED_MESH_SLOTS.get() {
        slots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }
}

/// Poisons every outstanding evaluated temporary in the current process.
///
/// Blender's collection/object links and unlinks, mode transitions, modifier-stack changes,
/// mesh-data replacement, and geometry-node tags can trigger a dependency-graph/view-layer
/// resync. The API does not expose a pointer-stability guarantee for evaluated objects across that
/// resync, so retaining an unrelated reservation could let an old wrapper clear a replacement
/// temporary. Callers invalidate only at their truthful mutation boundary. A proven preflight
/// rejection, including `MeshExt::from_data` input or receiver validation, must not discard
/// unrelated cache state; once `from_data` starts its clear/from_pydata replacement dispatch,
/// success and every later failure poison every outstanding reservation before post-dispatch
/// readback.
pub(crate) fn invalidate_all_evaluated_mesh_slots() {
    if let Some(slots) = EVALUATED_MESH_SLOTS.get() {
        let mut slots = slots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for state in slots.values_mut() {
            if matches!(state, EvaluatedMeshSlotState::Reserved(_)) {
                *state = EvaluatedMeshSlotState::Poisoned;
            }
        }
    }
}

/// Poison evaluated-mesh reservations after a Python dispatch that may have changed Blender's
/// dependency graph. The dispatch result is returned unchanged so callers can invalidate before
/// any post-dispatch readback on both success and error paths without holding a cache lock across
/// Python.
pub(crate) fn invalidate_after_dispatch<T, E>(
    result: std::result::Result<T, E>,
) -> std::result::Result<T, E> {
    invalidate_all_evaluated_mesh_slots();
    result
}

/// An owned evaluated mesh temporary.
///
/// The evaluated object and the mesh returned by its `to_mesh` call are retained privately until
/// [`Self::close`] clears the temporary. Once cleanup is attempted, it is considered complete from
/// the ownership perspective even when Blender reports an error: the handle is never retried by a
/// later `close` or by [`Drop`]. This avoids a use-after-free or double-free when Blender has
/// already released a temporary before reporting a `to_mesh_clear` failure. The wrapper has no raw
/// mesh accessor, generated-object base trait, `Deref`, `AsRef`, or `Clone` implementation.
/// Geometry is available only through [`MeshGeometryExt`] with a verified [`SessionAccess`].
/// At most one temporary may be outstanding for a given evaluated object within one document
/// epoch; a nested acquisition fails before calling Blender's `to_mesh`. A failed clear poisons
/// that slot until document lifecycle invalidation, because its postcondition is unknown. A
/// Collection/object links and unlinks, object deletion, mode transitions, modifier-stack
/// changes, mesh-data replacement, and geometry-node tags also poison all outstanding slots: the
/// dependency-graph resync does not promise evaluated-pointer stability. In particular,
/// `MeshExt::from_data` keeps an evaluated handle usable when input or receiver preflight rejects
/// the call, but invalidates it once replacement dispatch begins, whether replacement succeeds or
/// returns a post-mutation error.
///
/// `Drop` is an owner-aware, non-panicking fallback. Call [`Self::close`] explicitly when the
/// operation's result must include cleanup diagnostics.
///
/// ```compile_fail
/// use blr::EvaluatedMesh;
///
/// fn requires_send<T: Send>() {}
/// requires_send::<EvaluatedMesh>();
/// ```
///
/// ```compile_fail
/// use blr::EvaluatedMesh;
///
/// fn requires_sync<T: Sync>() {}
/// requires_sync::<EvaluatedMesh>();
/// ```
#[must_use = "EvaluatedMesh must be explicitly closed or kept alive for best-effort Drop cleanup"]
pub struct EvaluatedMesh {
    evaluated_object: Option<Object>,
    mesh: Option<Mesh>,
    reservation: Option<EvaluatedMeshReservation>,
    /// Whether ownership of the cleanup attempt has been consumed.
    cleanup_attempted: bool,
    owner_thread: ThreadId,
    _not_send_sync: PhantomData<Rc<()>>,
}

impl EvaluatedMesh {
    /// Builds an owned evaluated temporary from the evaluated object and its `to_mesh` result.
    pub(crate) fn from_parts(
        access: SessionAccess<'_, '_>,
        evaluated_object: Object,
        mesh: Mesh,
        reservation: EvaluatedMeshReservation,
    ) -> Self {
        Self {
            evaluated_object: Some(evaluated_object),
            mesh: Some(mesh),
            reservation: Some(reservation),
            cleanup_attempted: false,
            owner_thread: access.owner_thread(),
            _not_send_sync: PhantomData,
        }
    }

    /// Builds a cleanup owner after `to_mesh` has been invoked but did not return a mesh.
    ///
    /// Blender may have allocated a temporary before returning a Python error. The caller must
    /// therefore make one best-effort [`Self::close`] attempt even though no mesh handle was
    /// extracted. The wrapper remains closed after that attempt, regardless of its result.
    pub(crate) fn from_evaluated_object(
        access: SessionAccess<'_, '_>,
        evaluated_object: Object,
        reservation: EvaluatedMeshReservation,
    ) -> Self {
        Self {
            evaluated_object: Some(evaluated_object),
            mesh: None,
            reservation: Some(reservation),
            cleanup_attempted: false,
            owner_thread: access.owner_thread(),
            _not_send_sync: PhantomData,
        }
    }

    /// Clears the Blender-owned temporary on its owning thread.
    ///
    /// Closing marks the wrapper closed before calling `to_mesh_clear`; a second close therefore
    /// returns `Ok(())` without touching Python. A `to_mesh_clear` error is terminal and is not
    /// retried by a later close or by [`Drop`]. If the document epoch has changed, the stale
    /// temporary is abandoned without touching a potentially pointer-reused Blender object. For
    /// a live handle, a wrong-owner access is rejected before any Python operation. Blender's native
    /// `Object.to_mesh_clear()` API has a void return, so the error path is only directly
    /// injectable through the fake Python objects used by host tests; live Blender coverage
    /// exercises unsupported-object `to_mesh` failures and recovery instead.
    pub fn close(&mut self, access: SessionAccess<'_, '_>) -> Result<()> {
        if self.cleanup_attempted {
            return Ok(());
        }
        self.ensure_owner(access)?;
        self.ensure_document_current()?;
        self.clear_once(access.raw_python())
    }

    /// Attempts the owner-side clear at most once.
    fn clear_once(&mut self, py: Python<'_>) -> Result<()> {
        // Consume both handles before entering Python. If `to_mesh_clear` panics or reports an
        // error after freeing the Blender temporary, Drop must not attempt a second clear.
        let Some(CleanupParts {
            evaluated_object,
            mesh,
            reservation,
        }) = self.take_cleanup_parts()
        else {
            return Ok(());
        };

        // Keep the returned mesh alive while Blender performs its owner-side clear.
        let result = evaluated_object
            .to_mesh_clear(py)
            .map(|_| ())
            .map_err(Into::into);
        match result {
            Ok(()) => {
                if let Some(reservation) = reservation {
                    reservation.release();
                }
            }
            Err(_) => {
                if let Some(reservation) = reservation {
                    reservation.poison();
                }
            }
        }
        drop(mesh);
        result
    }

    /// Consumes cleanup handles and reservation exactly once, preserving the returned mesh until
    /// the clear call finishes. An absent evaluated object still consumes and drops any cached
    /// mesh handle and releases its reservation.
    fn take_cleanup_parts(&mut self) -> Option<CleanupParts> {
        if self.cleanup_attempted {
            return None;
        }
        self.cleanup_attempted = true;
        let mesh = self.mesh.take();
        let reservation = self.reservation.take();
        match self.evaluated_object.take() {
            Some(evaluated_object) => Some(CleanupParts {
                evaluated_object,
                mesh,
                reservation,
            }),
            None => {
                drop(mesh);
                if let Some(reservation) = reservation {
                    reservation.release();
                }
                None
            }
        }
    }

    /// Abandons cleanup without entering Python, poisoning the slot for the current document.
    fn abandon_cleanup(&mut self) {
        if self.cleanup_attempted {
            return;
        }
        self.cleanup_attempted = true;
        if let Some(reservation) = self.reservation.take() {
            reservation.poison();
        }
    }

    fn check_document_current(&self) -> Result<()> {
        let Some(reservation) = self.reservation.as_ref() else {
            return Ok(());
        };
        let expected_epoch = reservation.key.document_epoch;
        let actual_epoch = match crate::runtime::current_document_epoch() {
            Ok(actual_epoch) => actual_epoch,
            Err(BlError::StaleDocument { actual_epoch, .. }) => {
                return Err(BlError::StaleDocument {
                    expected_epoch,
                    actual_epoch,
                });
            }
            Err(error) => return Err(error),
        };
        if actual_epoch != expected_epoch {
            return Err(BlError::StaleDocument {
                expected_epoch,
                actual_epoch: Some(actual_epoch),
            });
        }
        if !reservation.is_active() {
            return Err(BlError::ValueError(
                "evaluated mesh owner was invalidated; cleanup is unavailable".to_owned(),
            ));
        }
        Ok(())
    }

    fn ensure_document_current(&mut self) -> Result<()> {
        let result = self.check_document_current();
        if result.is_err() {
            self.abandon_cleanup();
        }
        result
    }

    fn open_mesh<'mesh>(&'mesh self, access: SessionAccess<'_, '_>) -> Result<&'mesh Mesh> {
        self.ensure_owner(access)?;
        if self.cleanup_attempted {
            return Err(BlError::ResourceClosed {
                resource: "EvaluatedMesh",
            });
        }
        self.check_document_current()?;
        match (self.evaluated_object.as_ref(), self.mesh.as_ref()) {
            (Some(_), Some(mesh)) => Ok(mesh),
            _ => Err(BlError::ResourceClosed {
                resource: "EvaluatedMesh",
            }),
        }
    }

    fn ensure_owner(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let current = thread::current().id();
        if current != self.owner_thread || access.owner_thread() != self.owner_thread {
            return Err(BlError::WrongOwner {
                resource: "EvaluatedMesh",
                owner: self.owner_thread,
                current,
            });
        }
        Ok(())
    }
}

struct CleanupParts {
    evaluated_object: Object,
    mesh: Option<Mesh>,
    reservation: Option<EvaluatedMeshReservation>,
}

impl Drop for EvaluatedMesh {
    fn drop(&mut self) {
        // Include owner checks, cleanup, and diagnostics in one unwind boundary: even a panicking
        // tracing subscriber must not turn resource teardown into a destructor panic.
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let current = thread::current().id();
            if current != self.owner_thread {
                self.abandon_cleanup();
                tracing::warn!(
                    resource = "evaluated_mesh",
                    operation = "drop",
                    owner_thread = ?self.owner_thread,
                    current_thread = ?current,
                    "evaluated mesh dropped from the wrong thread; Python cleanup skipped",
                );
                return;
            }

            // A document load clears the reservation cache. Do not call through an old Python
            // wrapper after that point: Blender may have reused its RNA pointer for a new object,
            // and the old wrapper could otherwise clear the new object's temporary slot.
            if self.ensure_document_current().is_err() {
                return;
            }

            // Consume both handles before entering Python. A failed clear is not retried by this
            // destructor because Blender may have freed the temporary before reporting the error.
            let Some(CleanupParts {
                evaluated_object,
                mesh,
                reservation,
            }) = self.take_cleanup_parts()
            else {
                return;
            };

            match Python::try_attach(|py| evaluated_object.to_mesh_clear(py).map(|_| ())) {
                Some(Ok(())) => {
                    if let Some(reservation) = reservation {
                        reservation.release();
                    }
                    tracing::debug!(
                        resource = "evaluated_mesh",
                        operation = "drop",
                        "evaluated mesh cleared during Drop"
                    );
                }
                Some(Err(error)) => {
                    if let Some(reservation) = reservation {
                        reservation.poison();
                    }
                    tracing::warn!(
                        resource = "evaluated_mesh",
                        operation = "drop",
                        error = %error,
                        "evaluated mesh cleanup failed during Drop"
                    );
                }
                None => {
                    if let Some(reservation) = reservation {
                        reservation.poison();
                    }
                    tracing::warn!(
                        resource = "evaluated_mesh",
                        operation = "drop",
                        "Python was unavailable; evaluated mesh cleanup was skipped"
                    );
                }
            }
            drop(mesh);
        }));
    }
}

/// Reads `len` ints from `collection.foreach_get(attr, buf)` via an `array.array('i')` out-buffer.
fn foreach_get_i32<'py>(
    collection: &Bound<'py, PyAny>,
    py: Python<'py>,
    attr: &str,
    len: usize,
) -> Result<Vec<i32>> {
    // Byte-buffer plumbing, for the reason documented on `new_zeroed_i32_array`: a Python list of
    // `len` integers costs one object per element on the way in and one on the way out.
    let buf = crate::utils::pyx::new_zeroed_i32_array(py, len)?;
    collection.call_method1(intern!(py, "foreach_get"), (attr, &buf))?;
    crate::utils::pyx::array_to_i32_vec(&buf)
}

fn checked_flat_len(rows: usize, components: usize, what: &str) -> Result<usize> {
    rows.checked_mul(components)
        .ok_or_else(|| BlError::ValueError(format!("{what} value count overflows usize")))
}

fn ensure_exact_buffer_len(actual: usize, expected: usize, what: &str) -> Result<()> {
    if actual != expected {
        return Err(BlError::ValueError(format!(
            "{what} buffer has {actual} value(s); expected exactly {expected}"
        )));
    }
    Ok(())
}

fn checked_triangle_index(
    index: i32,
    triangle: usize,
    corner: usize,
    vertex_count: usize,
) -> Result<u32> {
    let index = u32::try_from(index).map_err(|_| {
        BlError::ValueError(format!(
            "triangle {triangle} has invalid vertex index {index} at corner {corner}"
        ))
    })?;
    if !usize::try_from(index).is_ok_and(|index| index < vertex_count) {
        return Err(BlError::ValueError(format!(
            "triangle {triangle} has out-of-range vertex index {index} at corner {corner} (mesh has {vertex_count} vertices)"
        )));
    }
    Ok(index)
}

fn checked_polygon_index(
    index: i64,
    polygon: usize,
    corner: usize,
    vertex_count: usize,
) -> Result<u32> {
    let index = u32::try_from(index).map_err(|_| {
        BlError::ValueError(format!(
            "polygon {polygon} has invalid vertex index {index} at corner {corner}"
        ))
    })?;
    if !usize::try_from(index).is_ok_and(|index| index < vertex_count) {
        return Err(BlError::ValueError(format!(
            "polygon {polygon} has out-of-range vertex index {index} at corner {corner} (mesh has {vertex_count} vertices)"
        )));
    }
    Ok(index)
}

fn read_vec3(
    collection: &Bound<'_, PyAny>,
    py: Python<'_>,
    attr: &str,
    rows: usize,
    what: &str,
) -> Result<Vec<[f32; 3]>> {
    let expected = checked_flat_len(rows, 3, what)?;
    let flat = foreach_get_f32(collection, py, Some(attr), expected)?;
    ensure_exact_buffer_len(flat.len(), expected, what)?;
    Ok(flat.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect())
}

fn read_triangle_indices(
    collection: &Bound<'_, PyAny>,
    py: Python<'_>,
    triangles: usize,
    vertex_count: usize,
) -> Result<Vec<[u32; 3]>> {
    let expected = checked_flat_len(triangles, 3, "triangle")?;
    let flat = foreach_get_i32(collection, py, "vertices", expected)?;
    ensure_exact_buffer_len(flat.len(), expected, "triangle")?;
    flat.chunks_exact(3)
        .enumerate()
        .map(|(triangle, corners)| {
            let mut indices = [0_u32; 3];
            for (corner, &index) in corners.iter().enumerate() {
                indices[corner] = checked_triangle_index(index, triangle, corner, vertex_count)?;
            }
            Ok(indices)
        })
        .collect()
}

fn mesh_positions(mesh: &Mesh, access: SessionAccess<'_, '_>) -> Result<Vec<[f32; 3]>> {
    let py = access.raw_python();
    let vertices = mesh.bind(py).getattr(intern!(py, "vertices"))?;
    let n = vertices.len()?;
    read_vec3(&vertices, py, "co", n, "mesh position")
}

fn mesh_normals(mesh: &Mesh, access: SessionAccess<'_, '_>) -> Result<Vec<[f32; 3]>> {
    let py = access.raw_python();
    let vertices = mesh.bind(py).getattr(intern!(py, "vertices"))?;
    let n = vertices.len()?;
    read_vec3(&vertices, py, "normal", n, "mesh normal")
}

fn mesh_triangles(mesh: &Mesh, access: SessionAccess<'_, '_>) -> Result<Vec<[u32; 3]>> {
    let py = access.raw_python();
    let bound = mesh.bind(py);
    // Populate `loop_triangles` (a no-op if already current).
    bound.call_method0(intern!(py, "calc_loop_triangles"))?;
    let tris = bound.getattr(intern!(py, "loop_triangles"))?;
    let n = tris.len()?;
    let vertex_count = bound.getattr(intern!(py, "vertices"))?.len()?;
    read_triangle_indices(&tris, py, n, vertex_count)
}

fn read_polygon_indices(
    polygons: &Bound<'_, PyAny>,
    py: Python<'_>,
    vertex_count: usize,
) -> Result<Vec<Vec<u32>>> {
    let mut faces = Vec::new();
    for (polygon_index, polygon) in polygons.try_iter()?.enumerate() {
        let raw_indices: Vec<i64> = polygon?.getattr(intern!(py, "vertices"))?.extract()?;
        let indices = raw_indices
            .into_iter()
            .enumerate()
            .map(|(corner, index)| {
                checked_polygon_index(index, polygon_index, corner, vertex_count)
            })
            .collect::<Result<Vec<_>>>()?;
        faces.push(indices);
    }
    Ok(faces)
}

/// Measurement seam for `BLR-PERF-02`.
///
/// Compiled only under `--cfg blr_perf_probe`. The bulk candidate lives beside the production
/// reader so a comparison measures two real implementations of the same contract, and so adopting
/// it is a one-call change rather than a rewrite.
#[cfg(blr_perf_probe)]
#[doc(hidden)]
pub mod perf_probe {
    use super::{
        checked_polygon_index, ensure_exact_buffer_len, foreach_get_i32, mesh_polygon_indices,
        BlError, Mesh, Result, SessionAccess,
    };
    use blr_sys::PyObjectBase;
    use pyo3::prelude::*;
    use pyo3::{intern, Bound};

    /// The production per-polygon reader, reached through its real entry point.
    pub fn production_polygon_indices(
        mesh: &Mesh,
        access: SessionAccess<'_, '_>,
    ) -> Result<Vec<Vec<u32>>> {
        mesh_polygon_indices(mesh, access)
    }

    /// Candidate: three bulk `foreach_get` reads and a Rust-side split, instead of two Python
    /// round trips per polygon.
    ///
    /// Blender 5.2 exposes `MeshPolygon.loop_start`, `MeshPolygon.loop_total`, and
    /// `MeshLoop.vertex_index` (pinned RNA dump), so the corner span of every polygon is derivable
    /// without touching the polygon objects. Face order, winding, and per-face lengths come from
    /// the same fields the per-polygon path reads, and every span is bounds-checked against the
    /// loop buffer before use.
    pub fn bulk_polygon_indices(
        mesh: &Mesh,
        access: SessionAccess<'_, '_>,
    ) -> Result<Vec<Vec<u32>>> {
        let py = access.raw_python();
        let bound = mesh.bind(py);
        let vertex_count = bound.getattr(intern!(py, "vertices"))?.len()?;
        read_polygon_indices_bulk(bound, py, vertex_count)
    }

    fn read_polygon_indices_bulk(
        mesh: &Bound<'_, PyAny>,
        py: Python<'_>,
        vertex_count: usize,
    ) -> Result<Vec<Vec<u32>>> {
        let polygons = mesh.getattr(intern!(py, "polygons"))?;
        let loops = mesh.getattr(intern!(py, "loops"))?;
        let polygon_count = polygons.len()?;
        let loop_count = loops.len()?;

        let starts = foreach_get_i32(&polygons, py, "loop_start", polygon_count)?;
        ensure_exact_buffer_len(starts.len(), polygon_count, "polygon loop start")?;
        let totals = foreach_get_i32(&polygons, py, "loop_total", polygon_count)?;
        ensure_exact_buffer_len(totals.len(), polygon_count, "polygon loop total")?;
        let corners = foreach_get_i32(&loops, py, "vertex_index", loop_count)?;
        ensure_exact_buffer_len(corners.len(), loop_count, "mesh loop vertex index")?;

        let mut faces = Vec::with_capacity(polygon_count);
        for (polygon, (&start, &total)) in starts.iter().zip(totals.iter()).enumerate() {
            let span = span_of(start, total, polygon)?;
            let slice = corners.get(span.clone()).ok_or_else(|| {
                BlError::ValueError(format!(
                    "polygon {polygon} spans loops {}..{} but the mesh has {loop_count} loop(s)",
                    span.start, span.end
                ))
            })?;
            faces.push(
                slice
                    .iter()
                    .enumerate()
                    .map(|(corner, &index)| {
                        checked_polygon_index(i64::from(index), polygon, corner, vertex_count)
                    })
                    .collect::<Result<Vec<_>>>()?,
            );
        }
        Ok(faces)
    }

    /// Candidate buffer plumbing: allocate the `array.array` from a zeroed byte buffer and read it
    /// back with `tobytes`, instead of building a Python list of `len` integers and extracting the
    /// result element by element.
    ///
    /// `array.array` stores machine-native `i` values, so `from_ne_bytes` reproduces exactly what
    /// `extract::<Vec<i32>>()` produced; the length check below keeps a short or long buffer from
    /// silently becoming a shorter vector.
    fn foreach_get_i32_bytes(
        collection: &Bound<'_, PyAny>,
        py: Python<'_>,
        attr: &str,
        len: usize,
    ) -> Result<Vec<i32>> {
        let width = std::mem::size_of::<i32>();
        let bytes = len.checked_mul(width).ok_or_else(|| {
            BlError::ValueError(format!("{attr} buffer byte length overflows usize"))
        })?;
        let zeroed = pyo3::types::PyBytes::new(py, &vec![0_u8; bytes]);
        let buf = py
            .import(intern!(py, "array"))?
            .call_method1(intern!(py, "array"), ("i", zeroed))?;
        collection.call_method1(intern!(py, "foreach_get"), (attr, &buf))?;
        let raw: Vec<u8> = buf.call_method0(intern!(py, "tobytes"))?.extract()?;
        Ok(raw
            .chunks_exact(width)
            .map(|chunk| i32::from_ne_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
            .collect())
    }

    /// The bulk reader driven by the byte-buffer plumbing above.
    pub fn bulk_polygon_indices_bytes(
        mesh: &Mesh,
        access: SessionAccess<'_, '_>,
    ) -> Result<Vec<Vec<u32>>> {
        let py = access.raw_python();
        let bound = mesh.bind(py);
        let vertex_count = bound.getattr(intern!(py, "vertices"))?.len()?;
        let polygons = bound.getattr(intern!(py, "polygons"))?;
        let loops = bound.getattr(intern!(py, "loops"))?;
        let polygon_count = polygons.len()?;
        let loop_count = loops.len()?;

        let starts = foreach_get_i32_bytes(&polygons, py, "loop_start", polygon_count)?;
        ensure_exact_buffer_len(starts.len(), polygon_count, "polygon loop start")?;
        let totals = foreach_get_i32_bytes(&polygons, py, "loop_total", polygon_count)?;
        ensure_exact_buffer_len(totals.len(), polygon_count, "polygon loop total")?;
        let corners = foreach_get_i32_bytes(&loops, py, "vertex_index", loop_count)?;
        ensure_exact_buffer_len(corners.len(), loop_count, "mesh loop vertex index")?;

        split_polygon_corners(&starts, &totals, &corners, vertex_count)
    }

    fn split_polygon_corners(
        starts: &[i32],
        totals: &[i32],
        corners: &[i32],
        vertex_count: usize,
    ) -> Result<Vec<Vec<u32>>> {
        let loop_count = corners.len();
        let mut faces = Vec::with_capacity(starts.len());
        for (polygon, (&start, &total)) in starts.iter().zip(totals.iter()).enumerate() {
            let span = span_of(start, total, polygon)?;
            let slice = corners.get(span.clone()).ok_or_else(|| {
                BlError::ValueError(format!(
                    "polygon {polygon} spans loops {}..{} but the mesh has {loop_count} loop(s)",
                    span.start, span.end
                ))
            })?;
            faces.push(
                slice
                    .iter()
                    .enumerate()
                    .map(|(corner, &index)| {
                        checked_polygon_index(i64::from(index), polygon, corner, vertex_count)
                    })
                    .collect::<Result<Vec<_>>>()?,
            );
        }
        Ok(faces)
    }

    /// `BLR-PERF-01`: the production position reader, reached through its real entry point.
    pub fn production_positions(
        mesh: &Mesh,
        access: SessionAccess<'_, '_>,
    ) -> Result<Vec<[f32; 3]>> {
        super::mesh_positions(mesh, access)
    }

    /// The list-buffer plumbing production used before the 2026-09-03 baseline replaced it.
    ///
    /// Retained so the comparison stays runnable and a future regression back to per-element
    /// Python objects can be measured against the shape it would restore.
    pub fn prior_list_buffer_positions(
        mesh: &Mesh,
        access: SessionAccess<'_, '_>,
    ) -> Result<Vec<[f32; 3]>> {
        let py = access.raw_python();
        let vertices = mesh.bind(py).getattr(intern!(py, "vertices"))?;
        let rows = vertices.len()?;
        let expected = rows.checked_mul(3).ok_or_else(|| {
            BlError::ValueError("mesh position value count overflows usize".to_owned())
        })?;
        let buf = py
            .import(intern!(py, "array"))?
            .call_method1(intern!(py, "array"), ("f", vec![0.0_f32; expected]))?;
        vertices.call_method1(intern!(py, "foreach_get"), ("co", &buf))?;
        let flat = buf.extract::<Vec<f32>>()?;
        ensure_exact_buffer_len(flat.len(), expected, "mesh position")?;
        Ok(flat
            .chunks_exact(3)
            .map(|chunk| [chunk[0], chunk[1], chunk[2]])
            .collect())
    }

    fn span_of(start: i32, total: i32, polygon: usize) -> Result<std::ops::Range<usize>> {
        let start = usize::try_from(start).map_err(|_| {
            BlError::ValueError(format!("polygon {polygon} has invalid loop start {start}"))
        })?;
        let total = usize::try_from(total).map_err(|_| {
            BlError::ValueError(format!("polygon {polygon} has invalid loop total {total}"))
        })?;
        let end = start.checked_add(total).ok_or_else(|| {
            BlError::ValueError(format!("polygon {polygon} loop span overflows usize"))
        })?;
        Ok(start..end)
    }
}

fn mesh_polygon_indices(mesh: &Mesh, access: SessionAccess<'_, '_>) -> Result<Vec<Vec<u32>>> {
    let py = access.raw_python();
    let bound = mesh.bind(py);
    let polygons = bound.getattr(intern!(py, "polygons"))?;
    let vertex_count = bound.getattr(intern!(py, "vertices"))?.len()?;
    read_polygon_indices(&polygons, py, vertex_count)
}

/// Session-gated geometry reads for generated [`Mesh`] values and [`EvaluatedMesh`] temporaries.
pub trait MeshGeometryExt: Sized {
    /// Vertex positions in mesh-local space (`mesh.vertices.foreach_get("co")`).
    fn positions(&self, access: SessionAccess<'_, '_>) -> Result<Vec<[f32; 3]>>;
    /// Per-vertex normals in mesh-local space (`mesh.vertices.foreach_get("normal")`).
    ///
    /// Named `normals` (not `vertex_normals`) to avoid shadowing the generated
    /// `MeshMethods::vertex_normals` accessor when both traits are in scope via the prelude.
    fn normals(&self, access: SessionAccess<'_, '_>) -> Result<Vec<[f32; 3]>>;
    /// Triangulated faces as vertex-index triples. Calls `mesh.calc_loop_triangles()` first, then
    /// reads `mesh.loop_triangles.foreach_get("vertices")`.
    fn triangles(&self, access: SessionAccess<'_, '_>) -> Result<Vec<[u32; 3]>>;
    /// Per-polygon vertex indices (ngons, variable length) from `mesh.polygons`.
    fn polygon_indices(&self, access: SessionAccess<'_, '_>) -> Result<Vec<Vec<u32>>>;
}

impl MeshGeometryExt for Mesh {
    fn positions(&self, access: SessionAccess<'_, '_>) -> Result<Vec<[f32; 3]>> {
        mesh_positions(self, access)
    }

    fn normals(&self, access: SessionAccess<'_, '_>) -> Result<Vec<[f32; 3]>> {
        mesh_normals(self, access)
    }

    fn triangles(&self, access: SessionAccess<'_, '_>) -> Result<Vec<[u32; 3]>> {
        mesh_triangles(self, access)
    }

    fn polygon_indices(&self, access: SessionAccess<'_, '_>) -> Result<Vec<Vec<u32>>> {
        mesh_polygon_indices(self, access)
    }
}

impl MeshGeometryExt for EvaluatedMesh {
    fn positions(&self, access: SessionAccess<'_, '_>) -> Result<Vec<[f32; 3]>> {
        mesh_positions(self.open_mesh(access)?, access)
    }

    fn normals(&self, access: SessionAccess<'_, '_>) -> Result<Vec<[f32; 3]>> {
        mesh_normals(self.open_mesh(access)?, access)
    }

    fn triangles(&self, access: SessionAccess<'_, '_>) -> Result<Vec<[u32; 3]>> {
        mesh_triangles(self.open_mesh(access)?, access)
    }

    fn polygon_indices(&self, access: SessionAccess<'_, '_>) -> Result<Vec<Vec<u32>>> {
        mesh_polygon_indices(self.open_mesh(access)?, access)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    fn fake_collection<'py>(py: Python<'py>, values: &[f32]) -> Bound<'py, PyAny> {
        let globals = pyo3::types::PyDict::new(py);
        py.run(
            CString::new(concat!(
                "class FakeCollection:\n",
                "    def __init__(self, values): self.values = values\n",
                "    def foreach_get(self, _attr, out):\n",
                "        del out[:]\n",
                "        out.extend(self.values)\n",
            ))
            .expect("fake collection source has no interior NUL")
            .as_c_str(),
            Some(&globals),
            None,
        )
        .expect("define fake collection");
        globals
            .get_item("FakeCollection")
            .expect("FakeCollection lookup")
            .expect("FakeCollection defined")
            .call1((values.to_vec(),))
            .expect("construct fake collection")
            .unbind()
            .into_bound(py)
    }

    fn fake_integer_collection<'py>(py: Python<'py>, values: &[i32]) -> Bound<'py, PyAny> {
        let globals = pyo3::types::PyDict::new(py);
        py.run(
            CString::new(concat!(
                "class FakeCollection:\n",
                "    def __init__(self, values): self.values = values\n",
                "    def foreach_get(self, _attr, out):\n",
                "        del out[:]\n",
                "        out.extend(self.values)\n",
            ))
            .expect("fake integer collection source has no interior NUL")
            .as_c_str(),
            Some(&globals),
            None,
        )
        .expect("define fake integer collection");
        globals
            .get_item("FakeCollection")
            .expect("FakeCollection lookup")
            .expect("FakeCollection defined")
            .call1((values.to_vec(),))
            .expect("construct fake integer collection")
            .unbind()
            .into_bound(py)
    }

    #[test]
    fn geometry_lengths_are_checked_before_bulk_reads() {
        assert_eq!(checked_flat_len(4, 3, "position").unwrap(), 12);
        assert!(checked_flat_len(usize::MAX, 3, "position").is_err());
    }

    #[test]
    fn triangle_indices_reject_negative_values() {
        assert!(checked_triangle_index(-1, 0, 0, 8).is_err());
        assert_eq!(checked_triangle_index(7, 0, 0, 8).unwrap(), 7);
    }

    #[test]
    fn malformed_float_buffers_are_rejected_before_chunking() {
        Python::initialize();
        Python::attach(|py| {
            let collection = fake_collection(py, &[1.0, 2.0, 3.0, 4.0]);
            let result = read_vec3(&collection, py, "co", 2, "mesh position");
            assert!(matches!(result, Err(BlError::ValueError(_))));
        });
    }

    #[test]
    fn malformed_triangle_buffers_and_indices_are_rejected() {
        Python::initialize();
        Python::attach(|py| {
            let short = fake_integer_collection(py, &[0, 1]);
            assert!(matches!(
                read_triangle_indices(&short, py, 1, 2),
                Err(BlError::ValueError(_))
            ));

            let out_of_range = fake_integer_collection(py, &[0, 1, 2]);
            assert!(matches!(
                read_triangle_indices(&out_of_range, py, 1, 2),
                Err(BlError::ValueError(_))
            ));
        });
    }

    #[test]
    fn malformed_polygon_indices_are_rejected() {
        Python::initialize();
        Python::attach(|py| {
            let globals = pyo3::types::PyDict::new(py);
            py.run(
                CString::new(concat!(
                    "class FakePolygon:\n",
                    "    def __init__(self, vertices): self.vertices = vertices\n",
                    "polygons = [FakePolygon([0, 2])]\n",
                ))
                .expect("fake polygon source has no interior NUL")
                .as_c_str(),
                Some(&globals),
                None,
            )
            .expect("define fake polygon");
            let polygons = globals
                .get_item("polygons")
                .expect("polygons lookup")
                .expect("polygons defined");
            assert!(matches!(
                read_polygon_indices(&polygons, py, 2),
                Err(BlError::ValueError(_))
            ));
        });
    }

    #[test]
    fn graph_mutation_invalidates_every_evaluated_slot() {
        // Operator phase tests also inspect this process-wide registry before dispatch.
        let _python = crate::utils::test_tracing::python_test_lock();
        let epoch = 0x5e09_0000_0000_0003;
        let first = EvaluatedMeshReservation::reserve(epoch, 0x5e09, usize::MAX - 0x5e09_0003)
            .expect("first reservation");
        let second = EvaluatedMeshReservation::reserve(epoch, 0x5e0a, usize::MAX - 0x5e09_0003 - 1)
            .expect("second reservation");

        invalidate_all_evaluated_mesh_slots();
        assert!(
            !first.is_active(),
            "graph mutation must poison the first slot"
        );
        assert!(!second.is_active(), "graph mutation must poison every slot");
        drop(first);
        drop(second);
    }

    #[test]
    fn failed_dispatch_invalidates_every_evaluated_slot_before_error_readback() {
        let _python = crate::utils::test_tracing::python_test_lock();
        let epoch = 0x5e09_0000_0000_0004;
        let reservation =
            EvaluatedMeshReservation::reserve(epoch, 0x5e0b, usize::MAX - 0x5e09_0004)
                .expect("reservation");
        let error = invalidate_after_dispatch::<(), _>(Err(BlError::ValueError(
            "dispatch failed".to_owned(),
        )))
        .expect_err("failed dispatch must remain an error");
        assert!(matches!(error, BlError::ValueError(message) if message == "dispatch failed"));
        assert!(
            !reservation.is_active(),
            "a failed dispatch can still have resynchronized Blender's graph"
        );
        drop(reservation);
    }

    #[test]
    fn poisoned_reservation_lock_is_recovered() {
        let poisoned = std::panic::catch_unwind(|| {
            let _guard = evaluated_mesh_slots()
                .lock()
                .expect("reservation lock is healthy");
            panic!("poison the reservation lock");
        });
        assert!(poisoned.is_err());

        let reservation = EvaluatedMeshReservation::reserve(
            0x5e09_0000_0000_0002,
            0x5e09,
            usize::MAX - 0x5e09_0002,
        )
        .expect("poisoned reservation lock must recover");
        reservation.release();
    }
}

#[cfg(test)]
#[cfg(blr_perf_probe)]
mod perf_byte_tests {
    use super::{perf_probe::bulk_polygon_indices_bytes, BlError, Mesh};
    use crate::runtime::BlenderSession;
    use blr_sys::PyObjectBase;
    use pyo3::{prelude::*, types::PyDict};
    use std::{ffi::CString, process::Command};

    fn run_child(test_name: &str, variable: &str) {
        let status = Command::new(std::env::current_exe().expect("test binary path"))
            .arg(test_name)
            .arg("--exact")
            .arg("--nocapture")
            .env(variable, "1")
            .status()
            .expect("child test process should start");
        assert!(status.success(), "child test process failed: {status}");
    }

    fn install_fake_bpy(py: Python<'_>) {
        let globals = PyDict::new(py);
        let code = CString::new(
            r#"import array, sys, types
fake_bpy = types.ModuleType('bpy')
fake_bpy.app = types.SimpleNamespace()
fake_bpy.app.version = (5, 2, 0)
fake_bpy.app.handlers = types.SimpleNamespace()
fake_bpy.app.handlers.load_pre = []
fake_bpy.app.handlers.load_post = []
fake_bpy.app.handlers.load_post_fail = []
def persistent(callback):
    callback._bpy_persistent = None
    return callback
fake_bpy.app.handlers.persistent = persistent

class FakeCollection:
    def __init__(self, values, resize_attr, resize_mode):
        self.values = values
        self.resize_attr = resize_attr
        self.resize_mode = resize_mode
        self.array_i_calls = 0
        self.non_array_calls = 0
    def __len__(self):
        return len(next(iter(self.values.values())))
    def foreach_get(self, attr, out):
        if type(out) is array.array and out.typecode == 'i':
            self.array_i_calls += 1
        else:
            self.non_array_calls += 1
        values = list(self.values[attr])
        if attr == self.resize_attr and self.resize_mode == 'short':
            values = values[:-1]
        elif attr == self.resize_attr and self.resize_mode == 'long':
            values.append(0)
        del out[:]
        out.extend(values)

class Mesh:
    def __init__(self, vertex_count, starts, totals, corners,
                 polygon_resize_attr, polygon_resize_mode,
                 loop_resize_attr, loop_resize_mode):
        self.vertices = [None] * vertex_count
        self.polygons = FakeCollection(
            {'loop_start': starts, 'loop_total': totals},
            polygon_resize_attr, polygon_resize_mode)
        self.loops = FakeCollection(
            {'vertex_index': corners}, loop_resize_attr, loop_resize_mode)

fake_types = types.ModuleType('bpy.types')
fake_types.Mesh = Mesh
fake_bpy.types = fake_types
sys.modules['bpy'] = fake_bpy
sys.modules['bpy.types'] = fake_types
"#,
        )
        .expect("fake bpy source has no interior NUL");
        py.run(code.as_c_str(), Some(&globals), None)
            .expect("fake bpy module must install");
    }

    #[allow(clippy::too_many_arguments)]
    fn fake_mesh<'py>(
        py: Python<'py>,
        vertex_count: usize,
        starts: &[i32],
        totals: &[i32],
        corners: &[i32],
        polygon_resize_attr: &str,
        polygon_resize_mode: &str,
        loop_resize_attr: &str,
        loop_resize_mode: &str,
    ) -> PyResult<Mesh> {
        let mesh_type = py.import("bpy.types")?.getattr("Mesh")?;
        let mesh_obj = mesh_type.call1((
            vertex_count,
            starts,
            totals,
            corners,
            polygon_resize_attr,
            polygon_resize_mode,
            loop_resize_attr,
            loop_resize_mode,
        ))?;
        Mesh::from_py_any(mesh_obj)
    }

    fn assert_value_error<T>(result: crate::result::Result<T>, case: &str) {
        match result {
            Err(BlError::ValueError(_)) => {}
            Err(error) => panic!("{case} must return ValueError, got {error:?}"),
            Ok(_) => panic!("{case} unexpectedly succeeded"),
        }
    }

    #[test]
    fn byte_candidate_rejects_malformed_real_array_buffers() {
        const CHILD: &str = "BLR_PERF02_BYTE_NEGATIVE_CHILD";
        if std::env::var_os(CHILD).is_none() {
            run_child(
                "types::objects::mesh_geometry::perf_byte_tests::byte_candidate_rejects_malformed_real_array_buffers",
                CHILD,
            );
            return;
        }

        let _python = crate::utils::test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> crate::result::Result<()> {
            install_fake_bpy(py);
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;

            let valid = fake_mesh(
                py,
                5,
                &[0, 4],
                &[4, 3],
                &[0, 1, 2, 3, 0, 3, 4],
                "",
                "none",
                "",
                "none",
            )?;
            let faces = bulk_polygon_indices_bytes(&valid, access)?;
            assert_eq!(faces, vec![vec![0, 1, 2, 3], vec![0, 3, 4]]);
            let polygons = valid.bind(py).getattr("polygons")?;
            let loops = valid.bind(py).getattr("loops")?;
            assert_eq!(polygons.getattr("array_i_calls")?.extract::<usize>()?, 2);
            assert_eq!(loops.getattr("array_i_calls")?.extract::<usize>()?, 1);
            assert_eq!(polygons.getattr("non_array_calls")?.extract::<usize>()?, 0);
            assert_eq!(loops.getattr("non_array_calls")?.extract::<usize>()?, 0);

            for (
                case,
                polygon_resize_attr,
                polygon_resize_mode,
                loop_resize_attr,
                loop_resize_mode,
                starts,
                totals,
                corners,
            ) in [
                (
                    "short starts",
                    "loop_start",
                    "short",
                    "",
                    "none",
                    vec![0, 4],
                    vec![4, 3],
                    vec![0, 1, 2, 3, 0, 3, 4],
                ),
                (
                    "long starts",
                    "loop_start",
                    "long",
                    "",
                    "none",
                    vec![0, 4],
                    vec![4, 3],
                    vec![0, 1, 2, 3, 0, 3, 4],
                ),
                (
                    "short totals",
                    "loop_total",
                    "short",
                    "",
                    "none",
                    vec![0, 4],
                    vec![4, 3],
                    vec![0, 1, 2, 3, 0, 3, 4],
                ),
                (
                    "long totals",
                    "loop_total",
                    "long",
                    "",
                    "none",
                    vec![0, 4],
                    vec![4, 3],
                    vec![0, 1, 2, 3, 0, 3, 4],
                ),
                (
                    "short corners",
                    "",
                    "none",
                    "vertex_index",
                    "short",
                    vec![0, 4],
                    vec![4, 3],
                    vec![0, 1, 2, 3, 0, 3, 4],
                ),
                (
                    "long corners",
                    "",
                    "none",
                    "vertex_index",
                    "long",
                    vec![0, 4],
                    vec![4, 3],
                    vec![0, 1, 2, 3, 0, 3, 4],
                ),
                (
                    "negative loop start",
                    "",
                    "none",
                    "",
                    "none",
                    vec![-1, 4],
                    vec![4, 3],
                    vec![0, 1, 2, 3, 0, 3, 4],
                ),
                (
                    "negative loop total",
                    "",
                    "none",
                    "",
                    "none",
                    vec![0, 4],
                    vec![-4, 3],
                    vec![0, 1, 2, 3, 0, 3, 4],
                ),
                (
                    "loop span out of range",
                    "",
                    "none",
                    "",
                    "none",
                    vec![0, 5],
                    vec![4, 3],
                    vec![0, 1, 2, 3, 0, 3, 4],
                ),
                (
                    "negative vertex index",
                    "",
                    "none",
                    "",
                    "none",
                    vec![0, 4],
                    vec![4, 3],
                    vec![0, 1, -1, 3, 0, 3, 4],
                ),
                (
                    "vertex index out of range",
                    "",
                    "none",
                    "",
                    "none",
                    vec![0, 4],
                    vec![4, 3],
                    vec![0, 1, 2, 3, 0, 3, 5],
                ),
            ] {
                let mesh = fake_mesh(
                    py,
                    5,
                    &starts,
                    &totals,
                    &corners,
                    polygon_resize_attr,
                    polygon_resize_mode,
                    loop_resize_attr,
                    loop_resize_mode,
                )?;
                assert_value_error(bulk_polygon_indices_bytes(&mesh, access), case);
            }
            Ok(())
        })
        .expect("PERF-02 byte negative child must complete");
    }
}
