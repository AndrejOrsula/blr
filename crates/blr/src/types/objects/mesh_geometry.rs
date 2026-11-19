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
//! fn main() -> blr::BlResult<()> {
//!     let session = BlenderSession::initialize()?;
//!     let _blend = BlendProject::empty(&session)?;
//!     session
//!         .with_python(|access| {
//!             let py = access.raw_python();
//!             let cube = Object::new_mesh_primitive_cube(
//!                 access,
//!                 1.0,
//!                 PrimitiveUvs::Generate,
//!                 [0.0; 3],
//!                 [0.0; 3],
//!                 [1.0; 3],
//!             )?;
//!             // This is an explicit dynamic `bpy` operation, so it uses the raw Python token.
//!             let depsgraph = blr::bpy::evaluated_depsgraph_get(py)?;
//!             let mut evaluated = cube.evaluated_mesh(access, &depsgraph)?;
//!             let positions = evaluated.positions(access)?;
//!             let _normals = evaluated.normals(access)?;
//!             let _tris = evaluated.triangles(access)?;
//!             let _faces = evaluated.polygon_indices(access)?;
//!             evaluated.close(access)?;
//!             println!("{} vertices", positions.len());
//!             Ok(())
//!         })?;
//!     Ok(())
//! }
//! ```
use blr_sys::PyObjectBase;
use blr_sys::bpy::types::{Mesh, MeshMethods, Object, ObjectMethods};
use pyo3::intern;
use pyo3::prelude::{Bound, PyAny, PyErr, Python};
use pyo3::types::PyAnyMethods;
use std::collections::{HashMap, HashSet};
use std::marker::PhantomData;
use std::panic::AssertUnwindSafe;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::thread::ThreadId;

use super::mesh_attributes::{MeshAttributeExt, MeshAttributeSnapshot};
use crate::error::BlError;
use crate::result::Result;
use crate::runtime;
use crate::runtime::SessionAccess;
use crate::runtime::invalidation::{self, DocumentCache, EvaluatedMeshHooks};
pub(crate) use crate::runtime::{fenced, fenced_outcome};
use crate::utils::python_helpers;
use std::fmt::{Debug, Formatter};
use std::iter::FusedIterator;
use std::sync::MutexGuard;
use std::{fmt, panic};

fn log_evaluated_mesh_drop_cleanup_failure(_error: &PyErr) {
    tracing::warn!(
        resource = "evaluated_mesh",
        operation = "drop",
        category = "python",
        "evaluated mesh cleanup failed during Drop"
    );
}

/// Requested normal arrays in an owned mesh snapshot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MeshSnapshotNormals {
    /// Do not read normals.
    #[default]
    None,
    /// Read one normal per vertex.
    Vertex,
    /// Read one normal per loop/corner.
    Corner,
    /// Read both vertex and corner normals.
    Both,
}

/// Coordinate space for positions and requested normals in an owned snapshot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MeshCoordinateSpace {
    /// Blender mesh-local coordinates.
    #[default]
    Local,
    /// Object world coordinates.
    World,
}

/// Options for copying a mesh into Rust-owned values.
#[non_exhaustive]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MeshSnapshotOptions {
    /// Requested normal arrays.
    pub normals: MeshSnapshotNormals,
    /// Required named attributes to copy, in request order.
    pub attributes: Vec<String>,
    /// Ask Blender to preserve all data layers when producing evaluated geometry.
    pub preserve_all_data_layers: bool,
}

impl MeshSnapshotOptions {
    pub(crate) fn validate(&self) -> Result<()> {
        let mut seen = HashSet::new();
        seen.try_reserve(self.attributes.len()).map_err(|_| {
            BlError::ValueError(format!(
                "unable to allocate validation set for {} requested attribute(s)",
                self.attributes.len()
            ))
        })?;
        for name in &self.attributes {
            if name.is_empty() {
                return Err(BlError::ValueError(
                    "mesh snapshot attribute names must not be empty".to_owned(),
                ));
            }
            if !seen.insert(name) {
                return Err(BlError::ValueError(format!(
                    "duplicate mesh snapshot attribute name {name:?}"
                )));
            }
        }
        Ok(())
    }

    /// Select normal arrays.
    #[must_use]
    pub fn with_normals(mut self, normals: MeshSnapshotNormals) -> Self {
        self.normals = normals;
        self
    }

    /// Select required attributes while preserving their request order.
    #[must_use]
    pub fn with_attributes<I, S>(mut self, attributes: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.attributes = attributes.into_iter().map(Into::into).collect();
        self
    }

    /// Enable or disable preservation of all evaluated data layers.
    #[must_use]
    pub fn preserve_all_data_layers(mut self, preserve: bool) -> Self {
        self.preserve_all_data_layers = preserve;
        self
    }
}

/// A contiguous range of mesh loop indices owned by one polygon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeshPolygonRange {
    /// First loop index.
    pub start: u32,
    /// Number of loops.
    pub len: u32,
}

/// An owned copy of mesh geometry and explicitly requested data.
#[derive(Debug, Clone, PartialEq)]
pub struct MeshSnapshot {
    /// Vertex positions, in the coordinate space recorded by this snapshot.
    pub positions: Vec<[f32; 3]>,
    /// Edge endpoint vertex indices.
    pub edges: Vec<[u32; 2]>,
    /// Native Blender loop-triangle vertex indices, in native order.
    pub triangles: Vec<[u32; 3]>,
    /// Loop indices corresponding to each triangle corner.
    pub triangle_loops: Vec<[u32; 3]>,
    /// Polygon index corresponding to each triangle.
    pub triangle_polygons: Vec<u32>,
    /// Vertex index for each loop.
    pub loop_vertices: Vec<u32>,
    /// Edge index for each loop.
    pub loop_edges: Vec<u32>,
    /// Loop span for each polygon.
    pub polygon_loop_ranges: Vec<MeshPolygonRange>,
    /// Optional vertex normals, in the coordinate space recorded by this snapshot.
    pub vertex_normals: Option<Vec<[f32; 3]>>,
    /// Optional corner normals, in the coordinate space recorded by this snapshot.
    pub corner_normals: Option<Vec<[f32; 3]>>,
    /// Requested attribute copies, in request order.
    pub attributes: Vec<MeshAttributeSnapshot>,
    /// Coordinate space for positions and normals.
    pub space: MeshCoordinateSpace,
    /// True when the applied world transform has a negative linear determinant.
    pub mirrored: bool,
}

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
    PoisonedByGraphChange,
    PoisonedAfterCleanupFailure,
}

static EVALUATED_MESH_SLOTS: OnceLock<
    Mutex<HashMap<EvaluatedMeshSlotKey, EvaluatedMeshSlotState>>,
> = OnceLock::new();
static NEXT_EVALUATED_MESH_RESERVATION: AtomicU64 = AtomicU64::new(1);

fn evaluated_mesh_slots() -> &'static Mutex<HashMap<EvaluatedMeshSlotKey, EvaluatedMeshSlotState>> {
    EVALUATED_MESH_SLOTS.get_or_init(|| {
        // Object document clearing covers these slots after mode snapshots; the dispatch fence
        // reaches them through the runtime registry.
        invalidation::register_document_cache(
            DocumentCache::Objects,
            super::object::clear_mode_contexts,
        );
        invalidation::register_evaluated_meshes(EvaluatedMeshHooks {
            ensure_healthy: ensure_evaluated_mesh_registry_healthy,
            invalidate_all: invalidate_all_evaluated_mesh_slots,
        });
        Mutex::new(HashMap::new())
    })
}

fn lock_evaluated_mesh_slots()
-> Result<MutexGuard<'static, HashMap<EvaluatedMeshSlotKey, EvaluatedMeshSlotState>>> {
    match evaluated_mesh_slots().lock() {
        Ok(slots) => Ok(slots),
        Err(poisoned) => {
            runtime::mark_runtime_poisoned();
            drop(poisoned);
            Err(BlError::DependencyError(
                "evaluated mesh reservation state is poisoned; runtime is terminal".to_owned(),
            ))
        }
    }
}

/// Checks registry liveness without changing any evaluated-mesh reservation.
pub(crate) fn ensure_evaluated_mesh_registry_healthy() -> Result<()> {
    if EVALUATED_MESH_SLOTS.get().is_none() {
        return Ok(());
    }
    drop(lock_evaluated_mesh_slots()?);
    Ok(())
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

/// How to close the reservation for Blender's evaluated-mesh temporary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ReservationEnd {
    /// Release the slot after successful cleanup.
    Release,
    /// Block reuse of the slot when cleanup is uncertain.
    Poison,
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
        let mut slots = lock_evaluated_mesh_slots()?;
        if let Some(state) = slots.get(&key) {
            let message = match state {
                EvaluatedMeshSlotState::Reserved(_) => {
                    "evaluated object already has an outstanding mesh temporary"
                }
                EvaluatedMeshSlotState::PoisonedByGraphChange => {
                    "evaluated mesh reservation was invalidated by a dependency-graph change"
                }
                EvaluatedMeshSlotState::PoisonedAfterCleanupFailure => {
                    "evaluated mesh temporary slot is uncertain after cleanup failure"
                }
            };
            return Err(BlError::ValueError(message.to_owned()));
        }

        let token = loop {
            let current = NEXT_EVALUATED_MESH_RESERVATION.load(Ordering::Acquire);
            let next = current.checked_add(1).ok_or_else(|| {
                BlError::ValueError("evaluated mesh reservation id overflowed".to_owned())
            })?;
            if NEXT_EVALUATED_MESH_RESERVATION
                .compare_exchange_weak(current, next, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                break current;
            }
        };
        slots.insert(key, EvaluatedMeshSlotState::Reserved(token));
        Ok(Self {
            key,
            token,
            completed: false,
        })
    }

    pub(crate) fn is_active(&self) -> Result<bool> {
        let slots = lock_evaluated_mesh_slots()?;
        Ok(matches!(
            slots.get(&self.key),
            Some(EvaluatedMeshSlotState::Reserved(token)) if *token == self.token
        ))
    }

    fn finish(&mut self, end: ReservationEnd) -> Result<()> {
        if self.completed {
            return Ok(());
        }
        let mut slots = match lock_evaluated_mesh_slots() {
            Ok(slots) => slots,
            Err(error) => {
                self.completed = true;
                return Err(error);
            }
        };
        let owned = matches!(
            slots.get(&self.key),
            Some(EvaluatedMeshSlotState::Reserved(token)) if *token == self.token
        );
        if owned {
            if end == ReservationEnd::Poison {
                slots.insert(
                    self.key,
                    EvaluatedMeshSlotState::PoisonedAfterCleanupFailure,
                );
            } else {
                slots.remove(&self.key);
            }
        }
        self.completed = true;
        Ok(())
    }

    fn release(mut self) -> Result<()> {
        self.finish(ReservationEnd::Release)
    }

    fn poison(mut self) -> Result<()> {
        self.finish(ReservationEnd::Poison)
    }
}

impl Drop for EvaluatedMeshReservation {
    fn drop(&mut self) {
        // An interrupted clear is unsafe to retry: Blender may have released the temporary before
        // reporting its error. Keep the key unavailable until document lifecycle invalidation.
        let _ = self.finish(ReservationEnd::Poison);
    }
}

/// Clears all evaluated-mesh slot reservations before Blender replaces its current document.
pub(crate) fn clear_document_cache() -> Result<()> {
    if let Some(slots) = EVALUATED_MESH_SLOTS.get() {
        let mut slots = match slots.lock() {
            Ok(slots) => slots,
            Err(poisoned) => {
                runtime::mark_runtime_poisoned();
                drop(poisoned);
                return Err(BlError::DependencyError(
                    "evaluated mesh reservation state is poisoned; runtime is terminal".to_owned(),
                ));
            }
        };
        slots.clear();
    }
    Ok(())
}

/// Seeds live and uncertain slots and returns their post-transition assertions.
/// Caller must run in an isolated test process; the synthetic identities never enter Python.
#[cfg(test)]
pub(crate) fn document_cache_probe_for_test() -> impl FnOnce() {
    let old = EvaluatedMeshReservation::reserve(1, 34, 34).expect("live slot");
    drop(EvaluatedMeshReservation::reserve(1, 35, 35).expect("uncertain slot"));
    assert!(
        old.is_active().expect("reservation registry healthy"),
        "live reservation should remain active"
    );
    assert!(
        matches!(EvaluatedMeshReservation::reserve(1, 35, 35),
        Err(BlError::ValueError(message)) if message.contains("uncertain")),
        "uncertain reservation should reject reuse"
    );
    move || {
        assert!(
            !old.is_active().expect("reservation registry healthy"),
            "document clearing should invalidate the old reservation"
        );
        // Reuse the exact old key to distinguish clearing from mere epoch separation.
        let fresh = EvaluatedMeshReservation::reserve(1, 34, 34).expect("cleared live slot");
        drop(old);
        assert!(
            fresh.is_active().expect("reservation registry healthy"),
            "old token must not poison its replacement"
        );
        fresh.release().expect("reservation remains healthy");
        EvaluatedMeshReservation::reserve(1, 35, 35)
            .expect("cleared uncertain slot")
            .release()
            .expect("reservation remains healthy");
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
/// unrelated cache state; once `from_data` starts its `clear/from_pydata` replacement dispatch,
/// success and every later failure poison every outstanding reservation before post-dispatch
/// readback.
pub(crate) fn invalidate_all_evaluated_mesh_slots() -> Result<()> {
    if let Some(slots) = EVALUATED_MESH_SLOTS.get() {
        let mut slots = match slots.lock() {
            Ok(slots) => slots,
            Err(poisoned) => {
                runtime::mark_runtime_poisoned();
                drop(poisoned);
                return Err(BlError::DependencyError(
                    "evaluated mesh reservation state is poisoned; runtime is terminal".to_owned(),
                ));
            }
        };
        for state in slots.values_mut() {
            if matches!(state, EvaluatedMeshSlotState::Reserved(_)) {
                *state = EvaluatedMeshSlotState::PoisonedByGraphChange;
            }
        }
    }
    Ok(())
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

/// Formats lifecycle state only; it never calls into Python.
impl Debug for EvaluatedMesh {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("EvaluatedMesh")
            .field("closed", &self.mesh.is_none())
            .field("cleanup_attempted", &self.cleanup_attempted)
            .finish_non_exhaustive()
    }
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
    ///
    /// # Errors
    ///
    /// Returns [`BlError::WrongOwner`] for a live handle used from another thread or with another
    /// owner's access, and [`BlError::StaleDocument`] when the document changed; the stale
    /// temporary is then abandoned. A Python error from `to_mesh_clear` is propagated and is
    /// terminal. A poisoned reservation registry returns [`BlError::DependencyError`] and
    /// terminally invalidates safe runtime access. If poison is detected before Python cleanup
    /// begins, cleanup is skipped; if detected while finalizing an attempted clear, the clear
    /// remains terminal and is never retried.
    pub fn close(&mut self, access: SessionAccess<'_, '_>) -> Result<()> {
        if self.cleanup_attempted {
            return Ok(());
        }
        self.ensure_owner(access)?;
        self.ensure_document_current()?;
        self.clear_once(access.checked_python()?)
    }

    /// Attempts the owner-side clear at most once.
    fn clear_once(&mut self, py: Python<'_>) -> Result<()> {
        // Consume both handles before entering Python. If `to_mesh_clear` panics or reports an
        // error after freeing the Blender temporary, Drop must not attempt a second clear.
        let Some(CleanupParts {
            evaluated_object,
            mesh,
            reservation,
        }) = self.take_cleanup_parts()?
        else {
            return Ok(());
        };

        // Keep the returned mesh alive while Blender performs its owner-side clear.
        let result = evaluated_object
            .to_mesh_clear(py)
            .map(|_| ())
            .map_err(Into::into);
        let reservation_result = reservation.map_or(Ok(()), |reservation| {
            if result.is_ok() {
                reservation.release()
            } else {
                reservation.poison()
            }
        });
        drop(mesh);
        python_helpers::finish_with_cleanup(result, reservation_result)
    }

    /// Consumes cleanup handles and reservation exactly once, preserving the returned mesh until
    /// the clear call finishes. An absent evaluated object still consumes and drops any cached
    /// mesh handle and releases its reservation.
    fn take_cleanup_parts(&mut self) -> Result<Option<CleanupParts>> {
        if self.cleanup_attempted {
            return Ok(None);
        }
        self.cleanup_attempted = true;
        let mesh = self.mesh.take();
        let reservation = self.reservation.take();
        let Some(evaluated_object) = self.evaluated_object.take() else {
            drop(mesh);
            if let Some(reservation) = reservation {
                reservation.release()?;
            }
            return Ok(None);
        };
        Ok(Some(CleanupParts {
            evaluated_object,
            mesh,
            reservation,
        }))
    }

    /// Abandons cleanup without entering Python, poisoning the slot for the current document.
    fn abandon_cleanup(&mut self) {
        if self.cleanup_attempted {
            return;
        }
        self.cleanup_attempted = true;
        if let Some(reservation) = self.reservation.take() {
            let _ = reservation.poison();
        }
    }

    fn check_document_current(&self) -> Result<()> {
        let Some(reservation) = self.reservation.as_ref() else {
            return Ok(());
        };
        let expected_epoch = reservation.key.document_epoch;
        let actual_epoch = match runtime::current_document_epoch() {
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
        if !reservation.is_active()? {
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
        let _ = panic::catch_unwind(AssertUnwindSafe(|| {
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

            // A terminal runtime invalidation disables even best-effort Python cleanup. Check
            // before consuming the handles or attaching the interpreter: clearing through a
            // runtime that lost its persistent guards could target unrelated Blender state.
            if let Err(error) = runtime::ensure_live_if_initialized() {
                self.abandon_cleanup();
                tracing::warn!(
                    resource = "evaluated_mesh",
                    operation = "drop",
                    cleanup_category = error.tracing_category(),
                    "evaluated mesh dropped after runtime invalidation; Python cleanup skipped",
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
            }) = self.take_cleanup_parts().ok().flatten()
            else {
                return;
            };

            match Python::try_attach(|py| evaluated_object.to_mesh_clear(py).map(|_| ())) {
                Some(Ok(())) => {
                    if let Some(reservation) = reservation {
                        let _ = reservation.release();
                    }
                    tracing::debug!(
                        resource = "evaluated_mesh",
                        operation = "drop",
                        "evaluated mesh cleared during Drop"
                    );
                }
                Some(Err(error)) => {
                    if let Some(reservation) = reservation {
                        let _ = reservation.poison();
                    }
                    log_evaluated_mesh_drop_cleanup_failure(&error);
                }
                None => {
                    if let Some(reservation) = reservation {
                        let _ = reservation.poison();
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
    let buf = python_helpers::new_zeroed_i32_array(py, len)?;
    collection.call_method1(intern!(py, "foreach_get"), (attr, &buf))?;
    python_helpers::array_to_i32_vec(&buf)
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
    let flat = python_helpers::foreach_get_f32(collection, py, Some(attr), expected)?;
    ensure_exact_buffer_len(flat.len(), expected, what)?;
    let mut values = reserve_snapshot(rows, what)?;
    values.extend_from_slice(flat.as_chunks::<3>().0);
    Ok(values)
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
    flat.as_chunks::<3>()
        .0
        .iter()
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
    let py = access.checked_python()?;
    let vertices = mesh.vertices(py)?;
    let n = vertices.len(py)?;
    read_vec3(vertices.bind(py), py, "co", n, "mesh position")
}

fn mesh_normals(mesh: &Mesh, access: SessionAccess<'_, '_>) -> Result<Vec<[f32; 3]>> {
    let py = access.checked_python()?;
    let vertices = mesh.vertices(py)?;
    let n = vertices.len(py)?;
    read_vec3(vertices.bind(py), py, "normal", n, "mesh normal")
}

fn mesh_triangles(mesh: &Mesh, access: SessionAccess<'_, '_>) -> Result<Vec<[u32; 3]>> {
    let py = access.checked_python()?;
    let bound = mesh.bind(py);
    // Populate `loop_triangles` (a no-op if already current).
    bound.call_method0(intern!(py, "calc_loop_triangles"))?;
    let tris = bound.getattr(intern!(py, "loop_triangles"))?;
    let n = tris.len()?;
    let vertex_count = mesh.vertices(py)?.len(py)?;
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
    use super::{BlError, Mesh, MeshMethods, Result, SessionAccess};
    use blr_sys::PyObjectBase;
    use pyo3::intern;
    use pyo3::prelude::{Bound, PyAny, Python};
    use pyo3::types::{PyAnyMethods, PyBytes};
    use std::ops::Range;

    /// The production per-polygon reader, reached through its real entry point.
    pub fn production_polygon_indices(
        mesh: &Mesh,
        access: SessionAccess<'_, '_>,
    ) -> Result<Vec<Vec<u32>>> {
        super::mesh_polygon_indices(mesh, access)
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
        let py = access.checked_python()?;
        let bound = mesh.bind(py);
        let vertex_count = mesh.vertices(py)?.len(py)?;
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

        let starts = super::foreach_get_i32(&polygons, py, "loop_start", polygon_count)?;
        super::ensure_exact_buffer_len(starts.len(), polygon_count, "polygon loop start")?;
        let totals = super::foreach_get_i32(&polygons, py, "loop_total", polygon_count)?;
        super::ensure_exact_buffer_len(totals.len(), polygon_count, "polygon loop total")?;
        let corners = super::foreach_get_i32(&loops, py, "vertex_index", loop_count)?;
        super::ensure_exact_buffer_len(corners.len(), loop_count, "mesh loop vertex index")?;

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
                        super::checked_polygon_index(
                            i64::from(index),
                            polygon,
                            corner,
                            vertex_count,
                        )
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
        let width = size_of::<i32>();
        let bytes = len.checked_mul(width).ok_or_else(|| {
            BlError::ValueError(format!("{attr} buffer byte length overflows usize"))
        })?;
        let zeroed = PyBytes::new(py, &vec![0_u8; bytes]);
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
        let py = access.checked_python()?;
        let bound = mesh.bind(py);
        let vertex_count = mesh.vertices(py)?.len(py)?;
        let polygons = bound.getattr(intern!(py, "polygons"))?;
        let loops = bound.getattr(intern!(py, "loops"))?;
        let polygon_count = polygons.len()?;
        let loop_count = loops.len()?;

        let starts = foreach_get_i32_bytes(&polygons, py, "loop_start", polygon_count)?;
        super::ensure_exact_buffer_len(starts.len(), polygon_count, "polygon loop start")?;
        let totals = foreach_get_i32_bytes(&polygons, py, "loop_total", polygon_count)?;
        super::ensure_exact_buffer_len(totals.len(), polygon_count, "polygon loop total")?;
        let corners = foreach_get_i32_bytes(&loops, py, "vertex_index", loop_count)?;
        super::ensure_exact_buffer_len(corners.len(), loop_count, "mesh loop vertex index")?;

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
                        super::checked_polygon_index(
                            i64::from(index),
                            polygon,
                            corner,
                            vertex_count,
                        )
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
        let py = access.checked_python()?;
        let vertices_collection = mesh.vertices(py)?;
        let vertices = vertices_collection.bind(py);
        let rows = vertices.len()?;
        let expected = rows.checked_mul(3).ok_or_else(|| {
            BlError::ValueError("mesh position value count overflows usize".to_owned())
        })?;
        let buf = py
            .import(intern!(py, "array"))?
            .call_method1(intern!(py, "array"), ("f", vec![0.0_f32; expected]))?;
        vertices.call_method1(intern!(py, "foreach_get"), ("co", &buf))?;
        let flat = buf.extract::<Vec<f32>>()?;
        super::ensure_exact_buffer_len(flat.len(), expected, "mesh position")?;
        Ok(flat.as_chunks::<3>().0.to_vec())
    }

    fn span_of(start: i32, total: i32, polygon: usize) -> Result<Range<usize>> {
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
    let py = access.checked_python()?;
    let bound = mesh.bind(py);
    let polygons = bound.getattr(intern!(py, "polygons"))?;
    let vertex_count = mesh.vertices(py)?.len(py)?;
    read_polygon_indices(&polygons, py, vertex_count)
}

fn reserve_snapshot<T>(count: usize, what: &str) -> Result<Vec<T>> {
    let mut values = Vec::new();
    values.try_reserve_exact(count).map_err(|_| {
        BlError::ValueError(format!(
            "unable to allocate {what} snapshot ({count} item(s))"
        ))
    })?;
    Ok(values)
}

fn checked_snapshot_count(count: usize, what: &str) -> Result<u32> {
    u32::try_from(count).map_err(|_| {
        BlError::ValueError(format!(
            "{what} count {count} exceeds the snapshot index range"
        ))
    })
}

fn checked_snapshot_index(index: i32, count: usize, what: &str, item: usize) -> Result<u32> {
    let index = u32::try_from(index)
        .map_err(|_| BlError::ValueError(format!("{what} {item} has invalid index {index}")))?;
    if usize::try_from(index).map_or(true, |index| index >= count) {
        return Err(BlError::ValueError(format!(
            "{what} {item} has out-of-range index {index} (count {count})"
        )));
    }
    Ok(index)
}

fn read_pairs(
    collection: &Bound<'_, PyAny>,
    py: Python<'_>,
    attr: &str,
    rows: usize,
    what: &str,
    index_count: usize,
) -> Result<Vec<[u32; 2]>> {
    let expected = checked_flat_len(rows, 2, what)?;
    let flat = foreach_get_i32(collection, py, attr, expected)?;
    ensure_exact_buffer_len(flat.len(), expected, what)?;
    let mut output = reserve_snapshot(rows, what)?;
    for (item, &[first, second]) in flat.as_chunks::<2>().0.iter().enumerate() {
        output.push([
            checked_snapshot_index(first, index_count, what, item)?,
            checked_snapshot_index(second, index_count, what, item)?,
        ]);
    }
    Ok(output)
}

fn read_triples(
    collection: &Bound<'_, PyAny>,
    py: Python<'_>,
    attr: &str,
    rows: usize,
    what: &str,
    index_count: usize,
) -> Result<Vec<[u32; 3]>> {
    let expected = checked_flat_len(rows, 3, what)?;
    let flat = foreach_get_i32(collection, py, attr, expected)?;
    ensure_exact_buffer_len(flat.len(), expected, what)?;
    let mut output = reserve_snapshot(rows, what)?;
    for (item, &[first, second, third]) in flat.as_chunks::<3>().0.iter().enumerate() {
        output.push([
            checked_snapshot_index(first, index_count, what, item)?,
            checked_snapshot_index(second, index_count, what, item)?,
            checked_snapshot_index(third, index_count, what, item)?,
        ]);
    }
    Ok(output)
}

fn read_scalar_indices(
    collection: &Bound<'_, PyAny>,
    py: Python<'_>,
    attr: &str,
    count: usize,
    what: &str,
    index_count: usize,
) -> Result<Vec<u32>> {
    let flat = foreach_get_i32(collection, py, attr, count)?;
    ensure_exact_buffer_len(flat.len(), count, what)?;
    let mut output = reserve_snapshot(count, what)?;
    for (item, index) in flat.into_iter().enumerate() {
        output.push(checked_snapshot_index(index, index_count, what, item)?);
    }
    Ok(output)
}

fn read_polygon_ranges(
    polygons: &Bound<'_, PyAny>,
    py: Python<'_>,
    polygon_count: usize,
    loop_count: usize,
) -> Result<Vec<MeshPolygonRange>> {
    let starts = foreach_get_i32(polygons, py, "loop_start", polygon_count)?;
    let totals = foreach_get_i32(polygons, py, "loop_total", polygon_count)?;
    ensure_exact_buffer_len(starts.len(), polygon_count, "polygon loop start")?;
    ensure_exact_buffer_len(totals.len(), polygon_count, "polygon loop total")?;
    let mut ranges = reserve_snapshot(polygon_count, "polygon loop range")?;
    let mut next_loop = 0_usize;
    for (polygon, (&start, &total)) in starts.iter().zip(&totals).enumerate() {
        let start = usize::try_from(start).map_err(|_| {
            BlError::ValueError(format!("polygon {polygon} has invalid loop start {start}"))
        })?;
        let len = usize::try_from(total).map_err(|_| {
            BlError::ValueError(format!("polygon {polygon} has invalid loop total {total}"))
        })?;
        let end = start.checked_add(len).ok_or_else(|| {
            BlError::ValueError(format!("polygon {polygon} loop range overflows usize"))
        })?;
        if start != next_loop || end > loop_count {
            return Err(BlError::ValueError(format!(
                "polygon {polygon} loop range {start}..{end} is not the next valid span (expected start {next_loop}, loop count {loop_count})"
            )));
        }
        ranges.push(MeshPolygonRange {
            start: checked_snapshot_count(start, "polygon loop start")?,
            len: checked_snapshot_count(len, "polygon loop length")?,
        });
        next_loop = end;
    }
    if next_loop != loop_count {
        return Err(BlError::ValueError(format!(
            "polygon loop ranges cover {next_loop} loop(s); mesh has {loop_count}"
        )));
    }
    Ok(ranges)
}

#[expect(
    clippy::too_many_lines,
    reason = "one snapshot read validates and copies every topology array in Blender's order"
)]
fn read_mesh_snapshot(
    mesh: &Mesh,
    access: SessionAccess<'_, '_>,
    options: &MeshSnapshotOptions,
) -> Result<MeshSnapshot> {
    options.validate()?;
    let py = access.checked_python()?;
    let bound = mesh.bind(py);

    if bound
        .getattr(intern!(py, "is_editmode"))?
        .extract::<bool>()?
    {
        return Err(BlError::ValueError(
            "cannot snapshot an original mesh while it is in Edit Mode".to_owned(),
        ));
    }

    // Resolve all requested data before allocating the potentially large geometry arrays.
    let mut attributes = reserve_snapshot(options.attributes.len(), "attribute")?;
    for name in &options.attributes {
        let value = mesh
            .read_attribute(access, name)?
            .ok_or_else(|| BlError::ValueError(format!("mesh attribute {name:?} was not found")))?;
        attributes.push(value);
    }

    let vertices_collection = mesh.vertices(py)?;
    let vertices = vertices_collection.bind(py);
    let edges_collection = bound.getattr(intern!(py, "edges"))?;
    let loops = bound.getattr(intern!(py, "loops"))?;
    let polygons = bound.getattr(intern!(py, "polygons"))?;
    let vertex_count = vertices.len()?;
    let edge_count = edges_collection.len()?;
    let loop_count = loops.len()?;
    let polygon_count = polygons.len()?;
    checked_snapshot_count(vertex_count, "vertex")?;
    checked_snapshot_count(edge_count, "edge")?;
    checked_snapshot_count(loop_count, "loop")?;
    checked_snapshot_count(polygon_count, "polygon")?;

    let positions = read_vec3(vertices, py, "co", vertex_count, "mesh position")?;
    let edges = read_pairs(
        &edges_collection,
        py,
        "vertices",
        edge_count,
        "mesh edge",
        vertex_count,
    )?;
    let loop_vertices = read_scalar_indices(
        &loops,
        py,
        "vertex_index",
        loop_count,
        "mesh loop vertex index",
        vertex_count,
    )?;
    let loop_edges = read_scalar_indices(
        &loops,
        py,
        "edge_index",
        loop_count,
        "mesh loop edge index",
        edge_count,
    )?;
    let polygon_loop_ranges = read_polygon_ranges(&polygons, py, polygon_count, loop_count)?;

    for (loop_index, (&vertex, &edge)) in loop_vertices.iter().zip(&loop_edges).enumerate() {
        let [a, b] = edges[edge as usize];
        if vertex != a && vertex != b {
            return Err(BlError::ValueError(format!(
                "mesh loop {loop_index} vertex {vertex} is not an endpoint of edge {edge} ({a}, {b})"
            )));
        }
    }

    bound.call_method0(intern!(py, "calc_loop_triangles"))?;
    let loop_triangles = bound.getattr(intern!(py, "loop_triangles"))?;
    let triangle_count = loop_triangles.len()?;
    checked_snapshot_count(triangle_count, "triangle")?;
    let triangles = read_triples(
        &loop_triangles,
        py,
        "vertices",
        triangle_count,
        "mesh triangle vertex index",
        vertex_count,
    )?;
    let triangle_loops = read_triples(
        &loop_triangles,
        py,
        "loops",
        triangle_count,
        "mesh triangle loop index",
        loop_count,
    )?;
    let triangle_polygons = read_scalar_indices(
        &loop_triangles,
        py,
        "polygon_index",
        triangle_count,
        "mesh triangle polygon index",
        polygon_count,
    )?;

    for triangle in 0..triangle_count {
        let polygon = triangle_polygons[triangle] as usize;
        let range = polygon_loop_ranges[polygon];
        let start = range.start as usize;
        let end = start + range.len as usize;
        for corner in 0..3 {
            let loop_index = triangle_loops[triangle][corner];
            if (loop_index as usize) < start || (loop_index as usize) >= end {
                return Err(BlError::ValueError(format!(
                    "mesh triangle {triangle} loop {loop_index} does not belong to polygon {polygon}"
                )));
            }
            let loop_vertex = loop_vertices[loop_index as usize];
            if loop_vertex != triangles[triangle][corner] {
                return Err(BlError::ValueError(format!(
                    "mesh triangle {triangle} corner {corner} vertex {} disagrees with loop {loop_index} vertex {loop_vertex}",
                    triangles[triangle][corner]
                )));
            }
        }
    }

    let (vertex_normals, corner_normals) = match options.normals {
        MeshSnapshotNormals::None => (None, None),
        MeshSnapshotNormals::Vertex => {
            let collection = bound.getattr(intern!(py, "vertex_normals"))?;
            (
                Some(read_vec3(
                    &collection,
                    py,
                    "vector",
                    vertex_count,
                    "vertex normal",
                )?),
                None,
            )
        }
        MeshSnapshotNormals::Corner => {
            let collection = bound.getattr(intern!(py, "corner_normals"))?;
            (
                None,
                Some(read_vec3(
                    &collection,
                    py,
                    "vector",
                    loop_count,
                    "corner normal",
                )?),
            )
        }
        MeshSnapshotNormals::Both => {
            let vertex_collection = bound.getattr(intern!(py, "vertex_normals"))?;
            let corner_collection = bound.getattr(intern!(py, "corner_normals"))?;
            (
                Some(read_vec3(
                    &vertex_collection,
                    py,
                    "vector",
                    vertex_count,
                    "vertex normal",
                )?),
                Some(read_vec3(
                    &corner_collection,
                    py,
                    "vector",
                    loop_count,
                    "corner normal",
                )?),
            )
        }
    };

    let snapshot = MeshSnapshot {
        positions,
        edges,
        triangles,
        triangle_loops,
        triangle_polygons,
        loop_vertices,
        loop_edges,
        polygon_loop_ranges,
        vertex_normals,
        corner_normals,
        attributes,
        space: MeshCoordinateSpace::Local,
        mirrored: false,
    };
    validate_snapshot_topology(&snapshot)?;
    Ok(snapshot)
}

#[expect(
    clippy::too_many_lines,
    reason = "one validator checks every cross-array snapshot topology invariant in sequence"
)]
fn validate_snapshot_topology(snapshot: &MeshSnapshot) -> Result<()> {
    let vertex_count = snapshot.positions.len();
    let loop_count = snapshot.loop_vertices.len();
    for (name, values, expected) in [
        ("loop edge", snapshot.loop_edges.len(), loop_count),
        (
            "triangle loop",
            snapshot.triangle_loops.len(),
            snapshot.triangles.len(),
        ),
        (
            "triangle polygon",
            snapshot.triangle_polygons.len(),
            snapshot.triangles.len(),
        ),
    ] {
        if values != expected {
            return Err(BlError::ValueError(format!(
                "snapshot {name} count is {values}; expected {expected}"
            )));
        }
    }
    if snapshot
        .vertex_normals
        .as_ref()
        .is_some_and(|values| values.len() != vertex_count)
    {
        return Err(BlError::ValueError(
            "snapshot vertex normal count does not match positions".to_owned(),
        ));
    }
    if snapshot
        .corner_normals
        .as_ref()
        .is_some_and(|values| values.len() != loop_count)
    {
        return Err(BlError::ValueError(
            "snapshot corner normal count does not match loops".to_owned(),
        ));
    }

    for (edge_index, [a, b]) in snapshot.edges.iter().copied().enumerate() {
        if a as usize >= vertex_count || b as usize >= vertex_count {
            return Err(BlError::ValueError(format!(
                "snapshot edge {edge_index} has vertex outside 0..{vertex_count}"
            )));
        }
    }
    let mut next_loop = 0_usize;
    for (polygon, range) in snapshot.polygon_loop_ranges.iter().enumerate() {
        let start = range.start as usize;
        let end = start.checked_add(range.len as usize).ok_or_else(|| {
            BlError::ValueError(format!(
                "snapshot polygon {polygon} loop range overflows usize"
            ))
        })?;
        if start != next_loop || end > loop_count {
            return Err(BlError::ValueError(format!(
                "snapshot polygon {polygon} loop range {start}..{end} is not the next valid span"
            )));
        }
        next_loop = end;
    }
    if next_loop != loop_count {
        return Err(BlError::ValueError(format!(
            "snapshot polygon ranges cover {next_loop} loop(s); snapshot has {loop_count}"
        )));
    }
    for (loop_index, (&vertex, &edge)) in snapshot
        .loop_vertices
        .iter()
        .zip(&snapshot.loop_edges)
        .enumerate()
    {
        let [a, b] = snapshot.edges.get(edge as usize).copied().ok_or_else(|| {
            BlError::ValueError(format!(
                "snapshot loop {loop_index} has invalid edge {edge}"
            ))
        })?;
        if vertex as usize >= vertex_count || (vertex != a && vertex != b) {
            return Err(BlError::ValueError(format!(
                "snapshot loop {loop_index} vertex {vertex} is not a valid endpoint of edge {edge}"
            )));
        }
    }
    for triangle in 0..snapshot.triangles.len() {
        let polygon = snapshot.triangle_polygons[triangle] as usize;
        let range = snapshot.polygon_loop_ranges.get(polygon).ok_or_else(|| {
            BlError::ValueError(format!(
                "snapshot triangle {triangle} has invalid polygon {polygon}"
            ))
        })?;
        let start = range.start as usize;
        let end = start.checked_add(range.len as usize).ok_or_else(|| {
            BlError::ValueError(format!(
                "snapshot polygon {polygon} loop range overflows usize"
            ))
        })?;
        for corner in 0..3 {
            let vertex = snapshot.triangles[triangle][corner];
            let loop_index = snapshot.triangle_loops[triangle][corner];
            if vertex as usize >= vertex_count {
                return Err(BlError::ValueError(format!(
                    "snapshot triangle {triangle} has invalid vertex {vertex}"
                )));
            }
            if (loop_index as usize) < start || (loop_index as usize) >= end {
                return Err(BlError::ValueError(format!(
                    "snapshot triangle {triangle} loop {loop_index} does not belong to polygon {polygon}"
                )));
            }
            if snapshot.loop_vertices[loop_index as usize] != vertex {
                return Err(BlError::ValueError(format!(
                    "snapshot triangle {triangle} corner {corner} vertex {vertex} disagrees with loop {loop_index}"
                )));
            }
        }
    }
    Ok(())
}

fn finite_f32(value: f64, what: &str, index: usize) -> Result<f32> {
    if !value.is_finite() || value.abs() > f64::from(f32::MAX) {
        return Err(BlError::ValueError(format!(
            "world-transformed {what} component {index} is not representable as finite f32"
        )));
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "`value` is finite with magnitude at most `f32::MAX` (checked above), so the \
                  cast only rounds to f32 precision"
    )]
    let converted = value as f32;
    if !converted.is_finite() {
        return Err(BlError::ValueError(format!(
            "world-transformed {what} component {index} is not representable as finite f32"
        )));
    }
    Ok(converted)
}

fn determinant3(a: [[f64; 3]; 3]) -> f64 {
    a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1])
        - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0])
        + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0])
}

fn transform_points(points: &[[f32; 3]], rows: [[f64; 4]; 4], what: &str) -> Result<Vec<[f32; 3]>> {
    let mut transformed = reserve_snapshot(points.len(), what)?;
    for (point_index, point) in points.iter().enumerate() {
        let mut output = [0.0_f32; 3];
        for row in 0..3 {
            let value = rows[row][0] * f64::from(point[0])
                + rows[row][1] * f64::from(point[1])
                + rows[row][2] * f64::from(point[2])
                + rows[row][3];
            output[row] = finite_f32(value, what, point_index * 3 + row)?;
        }
        transformed.push(output);
    }
    Ok(transformed)
}

fn transform_normals(
    normals: &[[f32; 3]],
    inverse_transpose: [[f64; 3]; 3],
    what: &str,
) -> Result<Vec<[f32; 3]>> {
    let mut transformed = reserve_snapshot(normals.len(), what)?;
    for (normal_index, normal) in normals.iter().enumerate() {
        let mut source = normal.map(f64::from);
        let source_length = source[0].hypot(source[1]).hypot(source[2]);
        if source_length == 0.0 {
            transformed.push([0.0; 3]);
            continue;
        }
        for component in &mut source {
            *component /= source_length;
        }

        let mut value = [0.0_f64; 3];
        let mut row_scales = [0.0_f64; 3];
        for row in 0..3 {
            row_scales[row] = inverse_transpose[row]
                .iter()
                .fold(0.0_f64, |scale, coefficient| scale.max(coefficient.abs()));
            if row_scales[row] != 0.0 {
                value[row] = inverse_transpose[row][0] / row_scales[row] * source[0]
                    + inverse_transpose[row][1] / row_scales[row] * source[1]
                    + inverse_transpose[row][2] / row_scales[row] * source[2];
            }
        }
        let scale = row_scales.into_iter().fold(0.0_f64, f64::max);
        for row in 0..3 {
            value[row] *= row_scales[row] / scale;
        }
        let length = value[0].hypot(value[1]).hypot(value[2]);
        if length == 0.0 || !length.is_finite() {
            return Err(BlError::ValueError(format!(
                "world transform could not represent nonzero {what} {normal_index}"
            )));
        }
        for component in &mut value {
            *component /= length;
        }
        transformed.push([
            finite_f32(value[0], what, normal_index * 3)?,
            finite_f32(value[1], what, normal_index * 3 + 1)?,
            finite_f32(value[2], what, normal_index * 3 + 2)?,
        ]);
    }
    Ok(transformed)
}

#[expect(
    clippy::float_cmp,
    reason = "an affine matrix's final row must be exactly [0, 0, 0, 1]"
)]
fn world_transform_parts(rows: [[f64; 4]; 4]) -> Result<(f64, [[f64; 3]; 3])> {
    if rows.iter().flatten().any(|value| !value.is_finite()) {
        return Err(BlError::ValueError(
            "world matrix must contain only finite values".to_owned(),
        ));
    }
    if rows[3] != [0.0, 0.0, 0.0, 1.0] {
        return Err(BlError::ValueError(
            "world matrix must be affine with final row [0, 0, 0, 1]".to_owned(),
        ));
    }
    let linear = [
        [rows[0][0], rows[0][1], rows[0][2]],
        [rows[1][0], rows[1][1], rows[1][2]],
        [rows[2][0], rows[2][1], rows[2][2]],
    ];
    let determinant = determinant3(linear);
    if !determinant.is_finite() {
        return Err(BlError::ValueError(
            "world matrix linear determinant is not finite".to_owned(),
        ));
    }
    if determinant == 0.0 {
        return Err(BlError::ValueError("world matrix is singular".to_owned()));
    }

    // The cofactor matrix divided by det(A) is inverse-transpose(A).
    let cofactors = [
        [
            linear[1][1] * linear[2][2] - linear[1][2] * linear[2][1],
            linear[1][2] * linear[2][0] - linear[1][0] * linear[2][2],
            linear[1][0] * linear[2][1] - linear[1][1] * linear[2][0],
        ],
        [
            linear[0][2] * linear[2][1] - linear[0][1] * linear[2][2],
            linear[0][0] * linear[2][2] - linear[0][2] * linear[2][0],
            linear[0][1] * linear[2][0] - linear[0][0] * linear[2][1],
        ],
        [
            linear[0][1] * linear[1][2] - linear[0][2] * linear[1][1],
            linear[0][2] * linear[1][0] - linear[0][0] * linear[1][2],
            linear[0][0] * linear[1][1] - linear[0][1] * linear[1][0],
        ],
    ];
    let mut inverse_transpose = cofactors;
    for row in &mut inverse_transpose {
        for value in row {
            *value /= determinant;
            if !value.is_finite() {
                return Err(BlError::ValueError(
                    "world matrix inverse-transpose is not finite".to_owned(),
                ));
            }
        }
    }
    Ok((determinant, inverse_transpose))
}

pub(crate) fn validate_world_transform(rows: [[f64; 4]; 4]) -> Result<()> {
    world_transform_parts(rows).map(|_| ())
}

impl MeshSnapshot {
    /// Borrow each polygon's vertex-index slice in polygon order.
    ///
    /// This validates that every public polygon loop range fits within `loop_vertices` before
    /// returning the iterator. It does not revalidate the snapshot's other topology or index
    /// invariants. Iteration allocates no polygon buffers and each yielded slice borrows this
    /// snapshot.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if a range cannot be represented as a `usize`, its end
    /// overflows `usize`, or it extends beyond `loop_vertices`.
    #[expect(
        clippy::missing_panics_doc,
        reason = "the immutable borrow preserves bounds proven before constructing the iterator"
    )]
    pub fn polygon_indices(
        &self,
    ) -> Result<impl ExactSizeIterator<Item = &[u32]> + DoubleEndedIterator + FusedIterator + '_>
    {
        let loop_count = self.loop_vertices.len();
        for (polygon, range) in self.polygon_loop_ranges.iter().enumerate() {
            let start = usize::try_from(range.start).map_err(|_| {
                BlError::ValueError(format!(
                    "snapshot polygon {polygon} loop range start cannot be represented as usize"
                ))
            })?;
            let len = usize::try_from(range.len).map_err(|_| {
                BlError::ValueError(format!(
                    "snapshot polygon {polygon} loop range length cannot be represented as usize"
                ))
            })?;
            let end = start.checked_add(len).ok_or_else(|| {
                BlError::ValueError(format!(
                    "snapshot polygon {polygon} loop range overflows usize"
                ))
            })?;
            if end > loop_count {
                return Err(BlError::ValueError(format!(
                    "snapshot polygon {polygon} loop range {start}..{end} exceeds loop count {loop_count}"
                )));
            }
        }

        let loop_vertices = self.loop_vertices.as_slice();
        Ok(self.polygon_loop_ranges.iter().map(move |range| {
            let start = usize::try_from(range.start)
                .expect("validated polygon loop range start fits usize");
            let len =
                usize::try_from(range.len).expect("validated polygon loop range length fits usize");
            let end = start
                .checked_add(len)
                .expect("validated polygon loop range end fits usize");
            loop_vertices
                .get(start..end)
                .expect("validated polygon loop range fits loop_vertices")
        }))
    }

    /// Apply a finite affine world matrix to positions and requested normals.
    ///
    /// All transformed arrays are validated before any field changes. Triangle and loop slots
    /// remain in Blender's original order, including under reflection.
    pub(crate) fn transform_world(&mut self, rows: [[f64; 4]; 4]) -> Result<()> {
        if self.space != MeshCoordinateSpace::Local {
            return Err(BlError::ValueError(
                "mesh snapshot is already in world coordinates".to_owned(),
            ));
        }
        let (determinant, inverse_transpose) = world_transform_parts(rows)?;

        let positions = transform_points(&self.positions, rows, "position")?;
        let vertex_normals = self
            .vertex_normals
            .as_deref()
            .map(|values| transform_normals(values, inverse_transpose, "vertex normal"))
            .transpose()?;
        let corner_normals = self
            .corner_normals
            .as_deref()
            .map(|values| transform_normals(values, inverse_transpose, "corner normal"))
            .transpose()?;

        self.positions = positions;
        self.vertex_normals = vertex_normals;
        self.corner_normals = corner_normals;
        self.space = MeshCoordinateSpace::World;
        self.mirrored = determinant < 0.0;
        Ok(())
    }
}

/// Session-gated geometry reads for generated [`Mesh`] values and [`EvaluatedMesh`] temporaries.
pub trait MeshGeometryExt: Sized {
    /// Copy mesh topology, optional normals, and requested attributes into Rust-owned values.
    ///
    /// The result is in local coordinates. Use the object's snapshot method to select world
    /// coordinates because a mesh alone has no object transform.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] for invalid `options` (empty or duplicate attribute
    /// names), an original mesh in Edit Mode, a missing requested attribute, element counts
    /// beyond the `u32` index range, an allocation failure, a buffer of the wrong length, or
    /// out-of-range or inconsistent topology indices. Python exceptions from reading the mesh,
    /// its attributes or `calc_loop_triangles` are propagated.
    ///
    /// For an [`EvaluatedMesh`], [`BlError::WrongOwner`], [`BlError::ResourceClosed`] or
    /// [`BlError::StaleDocument`] is returned first when the access is for another owner,
    /// the temporary is closed, or its document changed.
    fn snapshot(
        &self,
        access: SessionAccess<'_, '_>,
        options: &MeshSnapshotOptions,
    ) -> Result<MeshSnapshot>;
    /// Vertex positions in mesh-local space (`mesh.vertices.foreach_get("co")`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] when the value count overflows, the result cannot be
    /// allocated or `foreach_get` returns a buffer of the wrong length. Python exceptions from
    /// reading `mesh.vertices` are propagated.
    ///
    /// For an [`EvaluatedMesh`], [`BlError::WrongOwner`], [`BlError::ResourceClosed`] or
    /// [`BlError::StaleDocument`] is returned first when the access is for another owner,
    /// the temporary is closed, or its document changed.
    fn positions(&self, access: SessionAccess<'_, '_>) -> Result<Vec<[f32; 3]>>;
    /// Per-vertex normals in mesh-local space (`mesh.vertices.foreach_get("normal")`).
    ///
    /// Named `normals` (not `vertex_normals`) to avoid shadowing the generated
    /// `MeshMethods::vertex_normals` accessor when both traits are in scope via the prelude.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] when the value count overflows, the result cannot be
    /// allocated or `foreach_get` returns a buffer of the wrong length. Python exceptions from
    /// reading `mesh.vertices` are propagated.
    ///
    /// For an [`EvaluatedMesh`], [`BlError::WrongOwner`], [`BlError::ResourceClosed`] or
    /// [`BlError::StaleDocument`] is returned first when the access is for another owner,
    /// the temporary is closed, or its document changed.
    fn normals(&self, access: SessionAccess<'_, '_>) -> Result<Vec<[f32; 3]>>;
    /// Triangulated faces as vertex-index triples. Calls `mesh.calc_loop_triangles()` first, then
    /// reads `mesh.loop_triangles.foreach_get("vertices")`.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] when the value count overflows, a buffer has the wrong
    /// length, or a triangle references an invalid or out-of-range vertex. Python exceptions from
    /// `calc_loop_triangles` or reading the mesh are propagated.
    ///
    /// For an [`EvaluatedMesh`], [`BlError::WrongOwner`], [`BlError::ResourceClosed`] or
    /// [`BlError::StaleDocument`] is returned first when the access is for another owner,
    /// the temporary is closed, or its document changed.
    fn triangles(&self, access: SessionAccess<'_, '_>) -> Result<Vec<[u32; 3]>>;
    /// Per-polygon vertex indices (ngons, variable length) from `mesh.polygons`.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] when a polygon references a negative or out-of-range
    /// vertex. Python exceptions from iterating `mesh.polygons` or extracting its indices are
    /// propagated.
    ///
    /// For an [`EvaluatedMesh`], [`BlError::WrongOwner`], [`BlError::ResourceClosed`] or
    /// [`BlError::StaleDocument`] is returned first when the access is for another owner,
    /// the temporary is closed, or its document changed.
    fn polygon_indices(&self, access: SessionAccess<'_, '_>) -> Result<Vec<Vec<u32>>>;
}

impl MeshGeometryExt for Mesh {
    fn snapshot(
        &self,
        access: SessionAccess<'_, '_>,
        options: &MeshSnapshotOptions,
    ) -> Result<MeshSnapshot> {
        read_mesh_snapshot(self, access, options)
    }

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
    fn snapshot(
        &self,
        access: SessionAccess<'_, '_>,
        options: &MeshSnapshotOptions,
    ) -> Result<MeshSnapshot> {
        read_mesh_snapshot(self.open_mesh(access)?, access, options)
    }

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
    use crate::runtime::BlenderSession;
    use crate::runtime::invalidation::invalidate_after_dispatch;
    use crate::utils::transaction::DispatchOutcome;
    use crate::utils::{test_child, test_tracing, transaction};
    use pyo3::exceptions::PyRuntimeError;
    use pyo3::types::{PyDict, PyDictMethods};
    use std::cell::{Cell, RefCell};
    use std::env;
    use std::ffi::CString;

    fn install_fake_bpy(py: Python<'_>) {
        let code = CString::new(concat!(
            "import sys, types\n",
            "fake_bpy = types.ModuleType('bpy')\n",
            "fake_bpy.__path__ = []\n",
            "fake_bpy.app = types.SimpleNamespace()\n",
            "fake_bpy.app.version = (5, 2, 2)\n",
            "fake_bpy.app.handlers = types.SimpleNamespace()\n",
            "fake_bpy.app.handlers.load_pre = []\n",
            "fake_bpy.app.handlers.load_post = []\n",
            "fake_bpy.app.handlers.load_post_fail = []\n",
            "def persistent(callback):\n",
            "    callback._bpy_persistent = None\n",
            "    return callback\n",
            "fake_bpy.app.handlers.persistent = persistent\n",
            "class FakeObject:\n",
            "    def __init__(self): self.clear_calls = 0\n",
            "    def as_pointer(self): return id(self)\n",
            "    def to_mesh_clear(self): self.clear_calls += 1\n",
            "fake_types = types.ModuleType('bpy.types')\n",
            "fake_types.Object = FakeObject\n",
            "fake_types.Mesh = type('FakeMesh', (), {})\n",
            "fake_bpy.types = fake_types\n",
            "fake_bpy.data = types.SimpleNamespace()\n",
            "sys.modules['bpy'] = fake_bpy\n",
            "sys.modules['bpy.types'] = fake_types\n",
        ))
        .expect("fake bpy source has no interior NUL");
        py.run(code.as_c_str(), None, None)
            .expect("fake bpy module must install");
    }

    #[test]
    fn evaluated_mesh_cleanup_trace_omits_python_error_path() {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|_| {
            let secret_path = "/private/users/alice/evaluated.blend";
            let error = PyRuntimeError::new_err(format!("cleanup failed at {secret_path}"));
            let ((), capture) = test_tracing::with_capture(|| {
                log_evaluated_mesh_drop_cleanup_failure(&error);
            });
            let event = capture.events_named("evaluated mesh cleanup failed during Drop")[0];
            assert_eq!(event.field("category"), Some("python"));
            assert!(
                !format!("{event:?}").contains(secret_path),
                "cleanup trace should omit the python error path"
            );
            assert!(
                error.to_string().contains(secret_path),
                "source error should retain its path"
            );
        });
    }

    fn fake_collection<'py>(py: Python<'py>, values: &[f32]) -> Bound<'py, PyAny> {
        let globals = PyDict::new(py);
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
        let globals = PyDict::new(py);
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
        assert_eq!(
            checked_flat_len(4, 3, "position")
                .expect("small position buffer length must fit usize"),
            12
        );
        assert!(
            checked_flat_len(usize::MAX, 3, "position").is_err(),
            "overflowing position buffer length should be rejected"
        );
    }

    #[test]
    fn triangle_indices_reject_negative_values() {
        assert!(
            checked_triangle_index(-1, 0, 0, 8).is_err(),
            "negative triangle vertex index should be rejected"
        );
        assert_eq!(
            checked_triangle_index(7, 0, 0, 8)
                .expect("in-range triangle vertex index must be accepted"),
            7
        );
    }

    #[test]
    fn malformed_float_buffers_are_rejected_before_chunking() {
        Python::initialize();
        Python::attach(|py| {
            let collection = fake_collection(py, &[1.0, 2.0, 3.0, 4.0]);
            let result = read_vec3(&collection, py, "co", 2, "mesh position");
            assert!(
                matches!(result, Err(BlError::ValueError(_))),
                "malformed float buffer should be rejected"
            );
        });
    }

    #[test]
    fn malformed_triangle_buffers_and_indices_are_rejected() {
        Python::initialize();
        Python::attach(|py| {
            let short = fake_integer_collection(py, &[0, 1]);
            assert!(
                matches!(
                    read_triangle_indices(&short, py, 1, 2),
                    Err(BlError::ValueError(_))
                ),
                "short triangle buffer should be rejected"
            );

            let out_of_range = fake_integer_collection(py, &[0, 1, 2]);
            assert!(
                matches!(
                    read_triangle_indices(&out_of_range, py, 1, 2),
                    Err(BlError::ValueError(_))
                ),
                "out-of-range triangle index should be rejected"
            );
        });
    }

    #[test]
    fn malformed_polygon_indices_are_rejected() {
        Python::initialize();
        Python::attach(|py| {
            let globals = PyDict::new(py);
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
            assert!(
                matches!(
                    read_polygon_indices(&polygons, py, 2),
                    Err(BlError::ValueError(_))
                ),
                "malformed polygon indices should be rejected"
            );
        });
    }

    #[test]
    fn graph_mutation_invalidates_every_evaluated_slot() {
        // Operator phase tests also inspect this process-wide registry before dispatch.
        let _python = test_tracing::python_test_lock();
        let epoch = 0x5e09_0000_0000_0003;
        let first = EvaluatedMeshReservation::reserve(epoch, 0x5e09, usize::MAX - 0x5e09_0003)
            .expect("first reservation");
        let second = EvaluatedMeshReservation::reserve(epoch, 0x5e0a, usize::MAX - 0x5e09_0003 - 1)
            .expect("second reservation");

        invalidate_all_evaluated_mesh_slots().expect("slot registry is healthy");
        assert!(
            !first.is_active().expect("reservation registry healthy"),
            "graph mutation must poison the first slot"
        );
        assert!(
            !second.is_active().expect("reservation registry healthy"),
            "graph mutation must poison every slot"
        );
        drop(first);
        drop(second);
    }

    #[test]
    fn failed_dispatch_invalidates_every_evaluated_slot_before_error_readback() {
        let _python = test_tracing::python_test_lock();
        let epoch = 0x5e09_0000_0000_0004;
        let reservation =
            EvaluatedMeshReservation::reserve(epoch, 0x5e0b, usize::MAX - 0x5e09_0004)
                .expect("reservation");
        let error = fenced(|| Err::<(), _>(BlError::ValueError("dispatch failed".to_owned())))
            .expect_err("failed dispatch must remain an error");
        assert!(
            matches!(error, BlError::ValueError(message) if message == "dispatch failed"),
            "failed dispatch should preserve its original error"
        );
        assert!(
            !reservation
                .is_active()
                .expect("reservation registry healthy"),
            "a failed dispatch can still have resynchronized Blender's graph"
        );
        drop(reservation);
    }

    #[test]
    fn fenced_dispatch_invalidates_before_and_after_the_call() {
        let _python = test_tracing::python_test_lock();
        let epoch = 0x5e09_0000_0000_0005;
        let held = EvaluatedMeshReservation::reserve(epoch, 0x5e0c, usize::MAX - 0x5e09_0005)
            .expect("held reservation");
        let created = fenced(|| {
            assert!(
                !held.is_active().expect("registry is healthy"),
                "leading dispatch fence should invalidate held reservation"
            );
            Ok::<_, BlError>(
                EvaluatedMeshReservation::reserve(epoch, 0x5e0d, usize::MAX - 0x5e09_0006)
                    .expect("reservation created by callback"),
            )
        })
        .expect("dispatch and both fences succeed");
        assert!(
            !created.is_active().expect("registry is healthy"),
            "trailing dispatch fence should invalidate created reservation"
        );
        drop((held, created));
    }

    #[test]
    fn fenced_dispatch_still_invalidates_after_an_unwind() {
        let _python = test_tracing::python_test_lock();
        let epoch = 0x5e09_0000_0000_0007;
        let created = RefCell::new(None);
        let unwound = panic::catch_unwind(AssertUnwindSafe(|| {
            let _: Result<()> = fenced(|| -> Result<()> {
                *created.borrow_mut() = Some(
                    EvaluatedMeshReservation::reserve(epoch, 0x5e0e, usize::MAX - 0x5e09_0007)
                        .expect("reservation created before panic"),
                );
                panic!("dispatch unwound");
            });
        }));
        assert!(unwound.is_err(), "dispatch callback should unwind");
        let created = created.into_inner().expect("call created a reservation");
        assert!(
            !created.is_active().expect("registry is healthy"),
            "trailing fence should invalidate reservation after unwind"
        );
    }

    #[test]
    fn graph_change_and_cleanup_failure_have_distinct_reservation_messages() {
        let _python = test_tracing::python_test_lock();
        let epoch = 0x5e09_0000_0000_0008;
        let graph_change = EvaluatedMeshReservation::reserve(epoch, 0x5e0f, usize::MAX - 8)
            .expect("graph-change reservation");
        invalidate_all_evaluated_mesh_slots().expect("registry is healthy");
        let cleanup_failure = EvaluatedMeshReservation::reserve(epoch, 0x5e10, usize::MAX - 9)
            .expect("cleanup-failure reservation");
        drop(cleanup_failure);
        assert!(
            matches!(
                EvaluatedMeshReservation::reserve(epoch, 0x5e0f, usize::MAX - 8),
                Err(BlError::ValueError(message)) if message == "evaluated mesh reservation was invalidated by a dependency-graph change"
            ),
            "graph change should poison the evaluated mesh slot"
        );
        assert!(
            matches!(
                EvaluatedMeshReservation::reserve(epoch, 0x5e10, usize::MAX - 9),
                Err(BlError::ValueError(message)) if message == "evaluated mesh temporary slot is uncertain after cleanup failure"
            ),
            "cleanup failure should poison the evaluated mesh slot"
        );
        drop(graph_change);
    }

    #[test]
    fn registry_health_probe_preserves_existing_reservations() {
        let _python = test_tracing::python_test_lock();
        let key = (0x5e09_0000_0000_0009, 0x5e0c, usize::MAX - 0x5e09_0009);
        let reservation =
            EvaluatedMeshReservation::reserve(key.0, key.1, key.2).expect("reservation");
        ensure_evaluated_mesh_registry_healthy().expect("registry is healthy");
        assert!(
            reservation.is_active().expect("registry is healthy"),
            "health probe should preserve the reservation"
        );
        assert!(
            matches!(
                EvaluatedMeshReservation::reserve(key.0, key.1, key.2),
                Err(BlError::ValueError(message)) if message.contains("outstanding")
            ),
            "duplicate reservation should be rejected"
        );
        reservation.release().expect("reservation remains healthy");
    }

    #[test]
    fn poisoned_reservation_lock_fails_closed_before_dispatch() {
        const CHILD: &str = "BLR_POISONED_MESH_BEFORE_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::objects::mesh_geometry::tests::poisoned_reservation_lock_fails_closed_before_dispatch",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_fake_bpy(py);
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            assert!(access.checked_python().is_ok(), "session access should start healthy");
            let reservation = EvaluatedMeshReservation::reserve(7, 8, 9)?;

            thread::scope(|scope| {
                let worker = scope.spawn(|| {
                    let _guard = evaluated_mesh_slots()
                        .lock()
                        .expect("reservation lock is healthy");
                    panic!("poison the reservation lock");
                });
                assert!(worker.join().is_err(), "worker should poison reservation lock");
            });
            assert!(matches!(
                ensure_evaluated_mesh_registry_healthy(),
                Err(BlError::DependencyError(_))
            ), "poisoned registry health check should fail");
            assert!(matches!(
                reservation.release(),
                Err(BlError::DependencyError(_))
            ), "reservation release should report poisoned registry");

            let mut dispatched = false;
            let outcome = fenced_outcome(|| {
                dispatched = true;
                Ok::<_, BlError>(())
            });
            let DispatchOutcome::Blocked(error) = outcome else {
                panic!("poisoned slot registry must reject before dispatch");
            };
            assert!(!dispatched, "poisoned state must prevent dispatch");
            assert!(matches!(error, BlError::DependencyError(_)), "poisoned registry should block dispatch");

            let mut transaction_dispatched = false;
            let transaction_error = transaction::run(
                "blocked fenced transaction",
                |runner| {
                    runner.non_restorable_dispatch(|| {
                        fenced_outcome(|| {
                            transaction_dispatched = true;
                            Ok::<_, BlError>(())
                        })
                    })
                },
            )
            .expect_err("a poisoned leading fence must stop the transaction");
            assert!(!transaction_dispatched, "transaction must not dispatch");
            assert!(
                matches!(transaction_error, BlError::DependencyError(_)),
                "a blocked first mutation must remain an ordinary terminal error: {transaction_error:?}"
            );
            assert!(matches!(
                access.checked_python(),
                Err(BlError::DependencyError(_))
            ), "poisoned runtime should reject python access");
            assert!(matches!(
                EvaluatedMeshReservation::reserve(7, 8, 9),
                Err(BlError::DependencyError(_))
            ), "poisoned runtime should reject new reservations");
            Ok(())
        })
        .expect("poisoned mesh lock must terminalize the runtime");
    }

    #[test]
    fn trailing_fence_failure_after_dispatch_remains_attempted_and_partial() {
        const CHILD: &str = "BLR_POISONED_MESH_AFTER_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::objects::mesh_geometry::tests::trailing_fence_failure_after_dispatch_remains_attempted_and_partial",
                CHILD,
                "1",
            );
            return;
        }

        let mut dispatched = false;
        let error = transaction::run("trailing fence", |runner| {
            runner.non_restorable_dispatch(|| {
                fenced_outcome(|| {
                    dispatched = true;
                    let worker = thread::spawn(|| {
                        let _guard = evaluated_mesh_slots()
                            .lock()
                            .expect("reservation lock is healthy before the callback");
                        panic!("poison reservation lock before the trailing fence");
                    });
                    assert!(
                        worker.join().is_err(),
                        "worker should poison reservation lock"
                    );
                    Ok::<_, BlError>(())
                })
            })
        })
        .expect_err("a failed trailing fence after dispatch must be partial");
        assert!(
            dispatched,
            "the callback ran before the trailing fence failed"
        );
        assert!(
            matches!(
                error,
                BlError::PartialMutation {
                    operation: "trailing fence",
                    source,
                    ..
                } if matches!(*source, BlError::DependencyError(_))
            ),
            "trailing fence failure should report partial mutation"
        );
    }

    #[test]
    fn close_preserves_first_poison_error_and_skips_python_cleanup() {
        const CHILD: &str = "BLR_POISONED_MESH_CLOSE_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::objects::mesh_geometry::tests::close_preserves_first_poison_error_and_skips_python_cleanup",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_fake_bpy(py);
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let fake_types = py.import("bpy")?.getattr("types")?;
            let fake_object = fake_types.getattr("Object")?.call0()?;
            let evaluated_object = Object::from_py_any(fake_object.clone())?;
            let pointer = fake_object.call_method0("as_pointer")?.extract::<usize>()?;
            let mesh = Mesh::from_py_any(fake_types.getattr("Mesh")?.call0()?)?;
            let reservation = EvaluatedMeshReservation::reserve(
                runtime::current_document_epoch()?,
                0x5e0d,
                pointer,
            )?;
            let mut evaluated =
                EvaluatedMesh::from_parts(access, evaluated_object, mesh, reservation);

            thread::scope(|scope| {
                let worker = scope.spawn(|| {
                    let _guard = evaluated_mesh_slots()
                        .lock()
                        .expect("reservation lock is healthy before poisoning");
                    panic!("poison the reservation lock before first close");
                });
                assert!(
                    worker.join().is_err(),
                    "worker should poison reservation lock"
                );
            });

            assert!(
                matches!(
                    evaluated.close(access),
                    Err(BlError::DependencyError(message))
                        if message.contains("evaluated mesh reservation state is poisoned")
                ),
                "close should report poisoned reservation state"
            );
            assert!(
                evaluated.cleanup_attempted,
                "close should record attempted cleanup"
            );
            assert!(
                matches!(access.checked_python(), Err(BlError::DependencyError(_))),
                "poisoned runtime should reject python access"
            );
            assert_eq!(
                fake_object.getattr("clear_calls")?.extract::<usize>()?,
                0,
                "poison detected before cleanup must skip Python"
            );

            evaluated.close(access)?;
            drop(evaluated);
            assert_eq!(
                fake_object.getattr("clear_calls")?.extract::<usize>()?,
                0,
                "repeated close and Drop must not retry cleanup"
            );
            Ok(())
        })
        .expect("poisoned close child must retain DependencyError and skip cleanup");
    }

    #[test]
    fn poisoned_reservation_lock_pairs_dispatch_error_after_dispatch() {
        const CHILD: &str = "BLR_POISONED_MESH_AFTER_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::objects::mesh_geometry::tests::poisoned_reservation_lock_pairs_dispatch_error_after_dispatch",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_fake_bpy(py);
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;

            thread::scope(|scope| {
                let worker = scope.spawn(|| {
                    let _guard = evaluated_mesh_slots()
                        .lock()
                        .expect("reservation lock is healthy before poisoning");
                    panic!("poison the reservation lock");
                });
                assert!(worker.join().is_err(), "worker should poison reservation lock");
            });

            let success = invalidate_after_dispatch::<()>(Ok::<(), BlError>(()))
                .expect_err("successful mutation with poisoned invalidation is uncertain");
            assert!(matches!(success, BlError::DependencyError(_)), "invalidation failure should be reported");
            assert!(matches!(
                access.checked_python(),
                Err(BlError::DependencyError(_))
            ), "poisoned runtime should reject python access");

            let error = invalidate_after_dispatch::<()>(Err(BlError::ValueError(
                "dispatch failed".to_owned(),
            )))
            .expect_err("dispatch error and poisoned invalidation must both be reported");
            assert!(matches!(
                error,
                BlError::PrimaryAndCleanup { primary, cleanup }
                    if matches!(primary.as_ref(), BlError::ValueError(message) if message == "dispatch failed")
                        && matches!(cleanup.as_ref(), BlError::DependencyError(_))
            ), "dispatch and invalidation errors should both be preserved");
            Ok(())
        })
        .expect("poisoned mesh lock must terminalize the runtime");
    }

    #[test]
    fn poisoned_mesh_slot_stops_transaction_rollback_and_preserves_errors() {
        const CHILD: &str = "BLR_POISONED_MESH_ROLLBACK_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::objects::mesh_geometry::tests::poisoned_mesh_slot_stops_transaction_rollback_and_preserves_errors",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_fake_bpy(py);
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            assert!(access.checked_python().is_ok(), "session access should start healthy");

            let inverse_calls = Cell::new(0);
            let mut dispatched = false;
            let result = transaction::run("poisoned mesh rollback", |runner| {
                runner.step(|| Ok(()))?;
                let inverse_calls = &inverse_calls;
                runner.register_rollback(move || {
                    inverse_calls.set(inverse_calls.get() + 1);
                    Ok(())
                });

                thread::scope(|scope| {
                    let worker = scope.spawn(|| {
                        let _guard = evaluated_mesh_slots()
                            .lock()
                            .expect("reservation lock is healthy before poisoning");
                        panic!("poison the reservation lock");
                    });
                    assert!(worker.join().is_err(), "worker should poison reservation lock");
                });
                assert!(matches!(
                    ensure_evaluated_mesh_registry_healthy(),
                    Err(BlError::DependencyError(_))
                ), "poisoned registry health check should fail");
                assert!(matches!(
                    access.checked_python(),
                    Err(BlError::DependencyError(_))
                ), "poisoned runtime should reject python access");

                let before_dispatch = fenced_outcome(|| {
                    dispatched = true;
                    Ok::<_, BlError>(())
                });
                assert!(matches!(
                    before_dispatch,
                    DispatchOutcome::Blocked(BlError::DependencyError(_))
                ), "poisoned registry should block dispatch");
                invalidate_after_dispatch::<()>(Err(BlError::ValueError(
                    "dispatch failed".to_owned(),
                )))
            });

            assert_eq!(inverse_calls.get(), 0);
            assert!(!dispatched, "poison must block later dispatch");
            assert!(matches!(
                access.checked_python(),
                Err(BlError::DependencyError(_))
            ), "poisoned runtime should reject python access");
            let Err(BlError::PrimaryAndCleanup { primary, cleanup }) = result else {
                panic!("rollback skip must retain primary and cleanup: {result:?}");
            };
            let BlError::PartialMutation {
                operation,
                completed_steps,
                source,
            } = *primary
            else {
                panic!("skipped inverse must report partial mutation");
            };
            assert_eq!(operation, "poisoned mesh rollback");
            assert_eq!(completed_steps, 1);
            assert!(matches!(
                *source,
                BlError::PrimaryAndCleanup { primary, cleanup }
                    if matches!(primary.as_ref(), BlError::ValueError(message) if message == "dispatch failed")
                        && matches!(cleanup.as_ref(), BlError::DependencyError(_))
            ), "rollback failure should retain both dispatch and cleanup errors");
            assert!(
                cleanup.to_string().contains("rollback skipped 1 remaining action"),
                "poisoned rollback should report skipped inverse"
            );
            Ok(())
        })
        .expect("poisoned mesh rollback must retain terminal and partial state");
    }
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;

    fn triangle_snapshot() -> MeshSnapshot {
        MeshSnapshot {
            positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            edges: vec![[0, 1], [1, 2], [2, 0]],
            triangles: vec![[0, 1, 2]],
            triangle_loops: vec![[0, 1, 2]],
            triangle_polygons: vec![0],
            loop_vertices: vec![0, 1, 2],
            loop_edges: vec![0, 1, 2],
            polygon_loop_ranges: vec![MeshPolygonRange { start: 0, len: 3 }],
            vertex_normals: Some(vec![[0.0, 0.0, 1.0]; 3]),
            corner_normals: Some(vec![[0.0, 0.0, 1.0]; 3]),
            attributes: Vec::new(),
            space: MeshCoordinateSpace::Local,
            mirrored: false,
        }
    }

    fn identity() -> [[f64; 4]; 4] {
        [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ]
    }

    #[test]
    fn topology_validation_rejects_bad_loop_ownership_and_spans() {
        let mut snapshot = triangle_snapshot();
        snapshot.triangle_loops[0][1] = 2;
        assert!(
            matches!(
                validate_snapshot_topology(&snapshot),
                Err(BlError::ValueError(message)) if message.contains("disagrees")
            ),
            "triangle loop ownership mismatch should be rejected"
        );

        let mut snapshot = triangle_snapshot();
        snapshot.polygon_loop_ranges[0].start = 1;
        assert!(
            matches!(
                validate_snapshot_topology(&snapshot),
                Err(BlError::ValueError(message)) if message.contains("loop range")
            ),
            "invalid polygon loop span should be rejected"
        );
    }

    #[test]
    fn snapshot_options_default_requests_no_normals_attributes_or_layer_preservation() {
        let options = MeshSnapshotOptions::default();
        assert_eq!(options.normals, MeshSnapshotNormals::None);
        assert_eq!(options.attributes, Vec::<String>::new());
        assert!(
            !options.preserve_all_data_layers,
            "snapshot options should default to no layer preservation"
        );
        assert_eq!(MeshSnapshotNormals::default(), MeshSnapshotNormals::None);
    }

    #[test]
    fn snapshot_options_setters_change_only_their_own_field() {
        let base = MeshSnapshotOptions::default()
            .with_normals(MeshSnapshotNormals::Corner)
            .with_attributes(["first"])
            .preserve_all_data_layers(true);
        assert_eq!(base.normals, MeshSnapshotNormals::Corner);
        assert_eq!(base.attributes, ["first"]);
        assert!(
            base.preserve_all_data_layers,
            "builder should enable layer preservation"
        );

        for normals in [
            MeshSnapshotNormals::None,
            MeshSnapshotNormals::Vertex,
            MeshSnapshotNormals::Corner,
            MeshSnapshotNormals::Both,
        ] {
            let options = base.clone().with_normals(normals);
            assert_eq!(options.normals, normals);
            assert_eq!(options.attributes, base.attributes);
            assert_eq!(
                options.preserve_all_data_layers,
                base.preserve_all_data_layers
            );
        }

        let options = base.clone().preserve_all_data_layers(false);
        assert!(
            !options.preserve_all_data_layers,
            "builder should disable layer preservation"
        );
        assert_eq!(options.normals, base.normals);
        assert_eq!(options.attributes, base.attributes);
        assert!(
            options
                .preserve_all_data_layers(true)
                .preserve_all_data_layers,
            "builder should re-enable layer preservation"
        );

        let options = base
            .clone()
            .with_attributes(vec!["zeta".to_owned(), "alpha".to_owned()]);
        assert_eq!(options.attributes, ["zeta", "alpha"]);
        assert_eq!(options.normals, base.normals);
        assert_eq!(
            options.preserve_all_data_layers,
            base.preserve_all_data_layers
        );
        assert_eq!(
            base.with_attributes(Vec::<String>::new()).attributes,
            Vec::<String>::new()
        );
    }

    #[test]
    fn options_validation_rejects_duplicate_and_empty_names_before_python_access() {
        let duplicate = MeshSnapshotOptions {
            attributes: vec!["value".to_owned(), "value".to_owned()],
            ..MeshSnapshotOptions::default()
        };
        assert!(
            matches!(
                duplicate.validate(),
                Err(BlError::ValueError(message)) if message.contains("duplicate")
            ),
            "duplicate attribute names should be rejected"
        );
        let empty = MeshSnapshotOptions {
            attributes: vec![String::new()],
            ..MeshSnapshotOptions::default()
        };
        assert!(
            matches!(
                empty.validate(),
                Err(BlError::ValueError(message)) if message.contains("empty")
            ),
            "empty attribute names should be rejected"
        );
    }

    #[test]
    #[allow(
        clippy::float_cmp,
        reason = "exactly representable inputs transform to exactly representable f32 results"
    )]
    fn world_transform_applies_translation_scale_and_inverse_transpose_normals() {
        let mut snapshot = triangle_snapshot();
        snapshot.vertex_normals = Some(vec![[1.0, 1.0, 0.0]; 3]);
        let matrix = [
            [2.0, 0.0, 0.0, 10.0],
            [0.0, 3.0, 0.0, -4.0],
            [0.0, 0.0, 4.0, 7.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        snapshot
            .transform_world(matrix)
            .expect("finite nonsingular affine transform");
        assert_eq!(snapshot.positions[0], [10.0, -4.0, 7.0]);
        assert_eq!(snapshot.positions[1], [12.0, -4.0, 7.0]);
        let normal = snapshot
            .vertex_normals
            .as_ref()
            .expect("triangle snapshot includes vertex normals")[0];
        let norm = 13.0_f32.sqrt();
        assert!(
            (normal[0] - 3.0 / norm).abs() < 1.0e-6,
            "inverse transpose should transform normal x"
        );
        assert!(
            (normal[1] - 2.0 / norm).abs() < 1.0e-6,
            "inverse transpose should transform normal y"
        );
        assert_eq!(normal[2], 0.0);
        assert_eq!(snapshot.space, MeshCoordinateSpace::World);
        assert!(
            !snapshot.mirrored,
            "positive determinant should not mark snapshot mirrored"
        );
        assert_eq!(snapshot.triangles, [[0, 1, 2]]);
        assert_eq!(snapshot.triangle_loops, [[0, 1, 2]]);
    }

    #[test]
    #[allow(
        clippy::float_cmp,
        reason = "exactly representable inputs transform to exactly representable f32 results"
    )]
    fn reflection_preserves_slots_and_marks_mirrored_without_flipping_normals_again() {
        let mut snapshot = triangle_snapshot();
        snapshot.vertex_normals = Some(vec![[1.0, 0.0, 0.0]; 3]);
        let mut matrix = identity();
        matrix[0][0] = -2.0;
        snapshot
            .transform_world(matrix)
            .expect("reflection is invertible");
        assert!(
            snapshot.mirrored,
            "negative determinant should mark snapshot mirrored"
        );
        assert_eq!(snapshot.positions[1], [-2.0, 0.0, 0.0]);
        assert_eq!(
            snapshot
                .vertex_normals
                .as_ref()
                .expect("triangle snapshot includes vertex normals")[0],
            [-1.0, 0.0, 0.0]
        );
        assert_eq!(snapshot.triangles, [[0, 1, 2]]);
        assert_eq!(snapshot.triangle_loops, [[0, 1, 2]]);
    }

    #[test]
    fn transform_rejects_singular_nonfinite_and_nonaffine_matrices_atomically() {
        for matrix in [
            [
                [0.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            [
                [f64::NAN, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.25, 1.0],
            ],
        ] {
            let mut snapshot = triangle_snapshot();
            let before = snapshot.clone();
            assert!(
                snapshot.transform_world(matrix).is_err(),
                "invalid world transform should be rejected"
            );
            assert_eq!(snapshot, before);
        }

        let mut without_normals = triangle_snapshot();
        without_normals.vertex_normals = None;
        without_normals.corner_normals = None;
        let before = without_normals.clone();
        assert!(
            without_normals
                .transform_world([
                    [0.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0],
                    [0.0, 0.0, 0.0, 1.0],
                ])
                .is_err(),
            "singular transform should be rejected without normals"
        );
        assert_eq!(without_normals, before);
    }

    #[test]
    fn transform_rejects_unrepresentable_positions_and_extreme_valid_scale_is_finite() {
        let mut overflowing = triangle_snapshot();
        let before = overflowing.clone();
        let mut matrix = identity();
        matrix[0][3] = f64::MAX;
        assert!(
            overflowing.transform_world(matrix).is_err(),
            "unrepresentable positions should be rejected"
        );
        assert_eq!(overflowing, before);

        let mut extreme = triangle_snapshot();
        let mut matrix = identity();
        matrix[0][0] = 1.0e30;
        matrix[1][1] = 1.0e-30;
        extreme
            .transform_world(matrix)
            .expect("well-conditioned diagonal determinant is one");
        assert!(
            extreme
                .positions
                .iter()
                .flatten()
                .all(|value| value.is_finite()),
            "extreme valid scale should keep positions finite"
        );
        assert!(
            extreme
                .vertex_normals
                .as_ref()
                .expect("extreme transform preserves vertex normals")
                .iter()
                .flatten()
                .all(|value| value.is_finite()),
            "extreme valid scale should keep normals finite"
        );
    }
}

#[cfg(test)]
#[cfg(blr_perf_probe)]
mod perf_byte_tests {
    use super::perf_probe::bulk_polygon_indices_bytes;
    use super::{BlError, Mesh};
    use crate::result;
    use crate::runtime::BlenderSession;
    use crate::utils::{test_child, test_tracing};
    use blr_sys::PyObjectBase;
    use pyo3::prelude::{PyResult, Python};
    use pyo3::types::{PyAnyMethods, PyDict};
    use std::env;
    use std::ffi::CString;

    fn install_fake_bpy(py: Python<'_>) {
        let globals = PyDict::new(py);
        let code = CString::new(
            r"import array, sys, types
fake_bpy = types.ModuleType('bpy')
fake_bpy.app = types.SimpleNamespace()
fake_bpy.app.version = (5, 2, 2)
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
",
        )
        .expect("fake bpy source has no interior NUL");
        py.run(code.as_c_str(), Some(&globals), None)
            .expect("fake bpy module must install");
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "each argument is an independent fake-mesh fault knob"
    )]
    fn fake_mesh(
        py: Python<'_>,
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

    fn assert_value_error<T>(result: result::Result<T>, case: &str) {
        match result {
            Err(BlError::ValueError(_)) => {}
            Err(error) => panic!("{case} must return ValueError, got {error:?}"),
            Ok(_) => panic!("{case} unexpectedly succeeded"),
        }
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one isolated child checks every malformed real-array buffer shape"
    )]
    fn byte_candidate_rejects_malformed_real_array_buffers() {
        const CHILD: &str = "BLR_PERF02_BYTE_NEGATIVE_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::objects::mesh_geometry::perf_byte_tests::byte_candidate_rejects_malformed_real_array_buffers",
                CHILD,
                "1",
            );
            return;
        }

        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> result::Result<()> {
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
