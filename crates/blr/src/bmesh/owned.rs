//! The owned [`BMesh`] handle, its element wrappers and [`BmGeom`] operator results, with
//! identity checks that reject elements from another bmesh.

use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::utils::thread_safety;
use blr_sys::PyObjectBase;
use blr_sys::bpy::types::Mesh;
use pyo3::intern;
use pyo3::prelude::{Bound, Py, PyAny, PyErr, PyModule, PyResult, Python};
use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods, PyList};
use std::any::Any;
use std::collections::HashSet;
use std::fmt::{Debug, Formatter};
use std::marker::PhantomData;
use std::panic::AssertUnwindSafe;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::ThreadId;

fn log_bmesh_operator_failure(error: &BlError) {
    tracing::warn!(
        status = "error",
        category = error.tracing_category(),
        "bmesh operator failed"
    );
}

fn log_bmesh_cleanup_failure(_error: &PyErr, bmesh_id: u64, generation: u64) {
    tracing::warn!(
        resource = "bmesh",
        operation = "free",
        bmesh_id,
        generation,
        category = "python",
        "bmesh cleanup failed; error ignored"
    );
}

fn log_bmesh_cleanup_panic(payload: &(dyn Any + Send), bmesh_id: u64, generation: u64) {
    tracing::warn!(
        resource = "bmesh",
        operation = "free",
        bmesh_id,
        generation,
        panic_category = panic_payload_category(payload),
        "bmesh cleanup panicked; error ignored"
    );
}

/// Process-wide source of unique [`BMesh`] identities, so a [`BmGeom`] or [`BmVert`] captured from
/// one bmesh is rejected by operators run on another. Starts at 1 so the `owner_id: 0` default of an
/// unstamped [`BmGeom`] can never collide with a real bmesh identity.
static NEXT_BMESH_ID: AtomicU64 = AtomicU64::new(1);

/// Reserves the next identity from `ids`. Identities are never reused: on exhaustion the counter
/// stays at `u64::MAX` and every later reservation fails instead of wrapping to an identity that a
/// live [`BmGeom`] or [`BmVert`] may still carry.
fn reserve_bmesh_id(ids: &AtomicU64) -> Result<u64> {
    let mut current = ids.load(Ordering::Relaxed);
    loop {
        let next = current.checked_add(1).ok_or_else(|| {
            BlError::ValueError("the process-wide BMesh identity space is exhausted".to_owned())
        })?;
        match ids.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(id) => return Ok(id),
            Err(actual) => current = actual,
        }
    }
}

/// Imports `bmesh`, bootstrapping `bpy` first.
///
/// In an embedded `bpy` build the auxiliary C modules (`bmesh`, `mathutils`, ...) are registered in
/// `sys.modules` only as a side effect of importing `bpy`; an `import bmesh` issued before the first
/// `import bpy` raises `ModuleNotFoundError`. Every `bmesh` entry point routes through here so the
/// API is call-order independent — e.g. `BMesh::try_new` works even as the very first Blender
/// interaction in a process, not only after some unrelated `bpy.data` access has imported `bpy`.
fn import_bmesh(py: Python<'_>) -> Result<Bound<'_, PyModule>> {
    py.import(intern!(py, "bpy"))?;
    Ok(py.import(intern!(py, "bmesh"))?)
}

use super::bmesh_scope::BMeshScope;
use crate::runtime;
use crate::types::objects::mesh_geometry;
use crate::utils::python_helpers;
use crate::utils::transaction::DispatchOutcome;
use std::{fmt, panic, thread};

/// Partitions an iterable of bmesh elements into a [`BmGeom`] by element kind, deduping by wrapper
/// identity (`as_ptr`). Shared by every operator that returns geometry: it collapses each op's
/// dict-of-lists result (whatever keys it uses) into one uniform set. Elements of no known kind are
/// ignored.
fn partition<'py>(
    py: Python<'py>,
    elems: impl IntoIterator<Item = Bound<'py, PyAny>>,
) -> Result<BmGeom> {
    let types = import_bmesh(py)?.getattr(intern!(py, "types"))?;
    let vert_ty = types.getattr(intern!(py, "BMVert"))?;
    let edge_ty = types.getattr(intern!(py, "BMEdge"))?;
    let face_ty = types.getattr(intern!(py, "BMFace"))?;
    let mut geom = BmGeom::default();
    let mut seen: HashSet<usize> = HashSet::new();
    for elem in elems {
        // Dedup by wrapper pointer. bmesh caches one Python wrapper per element and returns that
        // same object across every key of a result dict, so a multi-key op (e.g. subdivide_edges'
        // overlapping geom_inner/geom_split/geom) yields the SAME `as_ptr()` for a repeated element
        // and this collapses the duplicates. (Verified in Blender 5.2: two wrappers of one element
        // share both `id()` and `hash()`; the raw subdivide result of 438 handles dedups to 210.)
        if !seen.insert(elem.as_ptr() as usize) {
            continue;
        }
        if elem.is_instance(&vert_ty)? {
            geom.verts.push(elem.unbind());
        } else if elem.is_instance(&edge_ty)? {
            geom.edges.push(elem.unbind());
        } else if elem.is_instance(&face_ty)? {
            geom.faces.push(elem.unbind());
        }
    }
    Ok(geom)
}

/// An opaque, `Copy` handle to a vertex created in a [`BMesh`].
///
/// Returned by [`BMesh::add_vert`] and passed back to [`BMesh::add_edge`] / [`BMesh::add_face`].
/// It carries the identity and topology generation of the owning `BMesh`, so it only ever resolves
/// to the vertex it actually names:
/// - a token from a **different** `BMesh` is rejected (owner-id mismatch);
/// - a token reused **after a mutating operator** — which may have freed the underlying C vertex —
///   is rejected as stale (generation mismatch), closing a use-after-free reachable from safe Rust;
/// - an out-of-range index is rejected on bounds.
///
/// Every rejection is a clean [`BlError::ValueError`] — never a panic or undefined behaviour. As with
/// [`BmGeom`], rebuild or re-snapshot after an operator to keep editing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BmVert {
    /// Index into the owning `BMesh`'s vertex list.
    index: usize,
    /// Identity of the owning `BMesh`; guards against cross-bmesh reuse.
    owner_id: u64,
    /// Topology generation at which this vertex was created; guards against reuse across a mutating
    /// operator that may have freed it.
    generation: u64,
}

/// An RAII wrapper over a `bmesh.new()` object for procedural mesh construction.
///
/// Freed automatically on drop. See the [`crate::bmesh`] module docs for the lifecycle.
///
/// This resource is deliberately neither [`Send`] nor [`Sync`].
///
/// ```compile_fail
/// use blr::BMesh;
///
/// fn requires_send<T: Send>() {}
/// requires_send::<BMesh>();
/// ```
///
/// ```compile_fail
/// use blr::BMesh;
///
/// fn requires_sync<T: Sync>() {}
/// requires_sync::<BMesh>();
/// ```
#[must_use = "BMesh must be explicitly closed or kept alive for best-effort Drop cleanup"]
pub struct BMesh {
    /// The owner thread recorded by the [`SessionAccess`] which created this bmesh.
    owner_thread: ThreadId,
    /// The live object returned by `bmesh.new()`, or `None` after [`BMesh::close`].
    obj: Option<Py<PyAny>>,
    /// The `BMVert` Python handles in the current topology generation; a [`BmVert`] is an index
    /// into this vector. Cleared on topology invalidation and explicit close.
    verts: Vec<Py<PyAny>>,
    /// Unique identity of this bmesh (see [`NEXT_BMESH_ID`]); stamped onto every [`BmGeom`] it
    /// produces so a snapshot cannot be used against a different bmesh.
    id: u64,
    /// Topology generation, bumped by every mutating operator. A [`BmGeom`] captured at an older
    /// generation is rejected, closing the use-after-free from reusing a snapshot across a
    /// destructive op.
    generation: u64,
    /// Set if the topology generation cannot be advanced without wrapping. In that state all
    /// existing vertex tokens and geometry snapshots are rejected.
    generation_exhausted: bool,
    /// Makes the Blender-owned handle thread-affine despite `Py<T>` being `Send`/`Sync`.
    _not_send_sync: PhantomData<Rc<()>>,
}

/// Formats identity and lifecycle state only; it never calls into Python.
impl Debug for BMesh {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("BMesh")
            .field("id", &self.id)
            .field("generation", &self.generation)
            .field("generation_exhausted", &self.generation_exhausted)
            .field("closed", &self.obj.is_none())
            .field("vertex_tokens", &self.verts.len())
            .finish_non_exhaustive()
    }
}

impl BMesh {
    /// Creates a new, empty bmesh (`bmesh.new()`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] when called off the session's owner thread or when the
    /// process-wide bmesh identity space is exhausted. Python exceptions from importing `bmesh` or
    /// calling `bmesh.new()` are propagated.
    pub fn try_new(access: SessionAccess<'_, '_>) -> Result<Self> {
        ensure_access_thread(access)?;
        let id = reserve_bmesh_id(&NEXT_BMESH_ID)?;
        let py = access.checked_python()?;
        let obj = import_bmesh(py)?.call_method0(intern!(py, "new"))?.unbind();
        Ok(Self::from_owned(access, obj, id))
    }

    fn from_owned(access: SessionAccess<'_, '_>, obj: Py<PyAny>, id: u64) -> Self {
        Self {
            owner_thread: access.owner_thread(),
            obj: Some(obj),
            verts: Vec::new(),
            id,
            generation: 0,
            generation_exhausted: false,
            _not_send_sync: PhantomData,
        }
    }

    /// Adds a vertex at `co` and returns its handle (`bm.verts.new(co)`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `access` belongs to a different owner or thread, the
    /// bmesh is closed, its topology generation is exhausted, or a component of `co` is not finite
    /// and representable as a Blender float. Python exceptions from `bm.verts.new` are propagated.
    pub fn add_vert(&mut self, access: SessionAccess<'_, '_>, co: [f64; 3]) -> Result<BmVert> {
        let py = self.checked_python(access)?;
        self.ensure_generation_available("BmVert")?;
        super::ops::validate_blender_vector(co, "vertex coordinate")?;
        let vert = self
            .live_object(py)?
            .getattr(intern!(py, "verts"))?
            .call_method1(intern!(py, "new"), (co,))?
            .unbind();
        let index = self.verts.len();
        self.verts.push(vert);
        Ok(BmVert {
            index,
            owner_id: self.id,
            generation: self.generation,
        })
    }

    /// Resolves a [`BmVert`] token to its stored `BMVert` handle.
    ///
    /// Rejects — as a clean [`BlError::ValueError`], never a panic or use-after-free — a token that
    /// is foreign (created by a different bmesh), stale (created before a mutating operator that may
    /// have freed the vertex), or out of range.
    fn resolve<'py>(&self, py: Python<'py>, v: BmVert) -> Result<Bound<'py, PyAny>> {
        if v.owner_id != self.id {
            return Err(BlError::ValueError(
                "BmVert belongs to a different BMesh".to_string(),
            ));
        }
        self.ensure_generation_available("BmVert")?;
        if v.generation != self.generation {
            return Err(BlError::ValueError(
                "BmVert is stale: a bmesh operator ran after this vertex was created (which may \
                 have freed it); rebuild the vertex on the current bmesh"
                    .to_string(),
            ));
        }
        self.verts
            .get(v.index)
            .map(|handle| handle.bind(py).clone())
            .ok_or_else(|| {
                BlError::ValueError(format!(
                    "BmVert index {} is out of range for this BMesh ({} verts)",
                    v.index,
                    self.verts.len()
                ))
            })
    }

    /// Adds an edge between two vertices (`bm.edges.new((a, b))`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `access` belongs to a different owner or thread, the
    /// bmesh is closed, or either vertex token is foreign, stale or out of range. Python
    /// exceptions from `bm.edges.new` are propagated.
    pub fn add_edge(&mut self, access: SessionAccess<'_, '_>, a: BmVert, b: BmVert) -> Result<()> {
        let py = self.checked_python(access)?;
        let a = self.resolve(py, a)?;
        let b = self.resolve(py, b)?;
        self.obj
            .as_ref()
            .ok_or_else(|| BlError::ValueError("BMesh is already closed".to_string()))?
            .bind(py)
            .getattr(intern!(py, "edges"))?
            .call_method1(intern!(py, "new"), ((a, b),))?;
        Ok(())
    }

    /// Adds a face from three or more vertices (`bm.faces.new((v, ...))`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `access` belongs to a different owner or thread, the
    /// bmesh is closed, or any vertex token is foreign, stale or out of range. Python exceptions
    /// from `bm.faces.new` are propagated, including Blender's rejection of the vertex list.
    pub fn add_face(&mut self, access: SessionAccess<'_, '_>, verts: &[BmVert]) -> Result<()> {
        let py = self.checked_python(access)?;
        let handles = verts
            .iter()
            .map(|&v| self.resolve(py, v))
            .collect::<Result<Vec<_>>>()?;
        self.obj
            .as_ref()
            .ok_or_else(|| BlError::ValueError("BMesh is already closed".to_string()))?
            .bind(py)
            .getattr(intern!(py, "faces"))?
            .call_method1(intern!(py, "new"), (handles,))?;
        Ok(())
    }

    /// Writes the bmesh geometry into an existing mesh data-block (`bm.to_mesh(mesh)`).
    ///
    /// Takes `&self` so the free-on-drop still runs afterward. The mesh is a valid data-block
    /// after this call; Blender computes normals from the geometry, so no explicit recalculation
    /// is needed for basic construction. Access, live-handle, and method lookup errors are
    /// preflight failures and preserve evaluated-mesh reservations. Once the method is called,
    /// reservations are invalidated on success or error; an error is reported as
    /// [`BlError::PartialMutation`] because Blender may have changed the mesh before raising. If
    /// the leading reservation fence blocks the call, that error remains an ordinary error.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `access` belongs to a different owner or thread or the
    /// bmesh is closed, and propagates Python errors from looking up `to_mesh`. A failure of the
    /// dispatched `to_mesh` call is returned as [`BlError::PartialMutation`].
    pub fn to_mesh(&self, access: SessionAccess<'_, '_>, mesh: &Mesh) -> Result<()> {
        let py = self.checked_python(access)?;
        let callable = self.live_object(py)?.getattr(intern!(py, "to_mesh"))?;
        match mesh_geometry::fenced_outcome(|| callable.call1((mesh.bind(py),))) {
            DispatchOutcome::Blocked(error) => Err(error),
            DispatchOutcome::Attempted(result) => {
                result
                    .map(|_| ())
                    .map_err(|source| BlError::PartialMutation {
                        operation: "BMesh::to_mesh",
                        completed_steps: 0,
                        source: Box::new(source),
                    })
            }
        }
    }

    /// Creates a bmesh populated from an existing mesh data-block, ready for editing
    /// (`bmesh.new(); bm.from_mesh(mesh)`).
    ///
    /// Geometry loaded this way is reached through the [`BmGeom`] selectors
    /// ([`BMesh::all_faces`] etc.), not through [`BmVert`] (which is only for `add_vert`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] when called off the session's owner thread or when the
    /// process-wide bmesh identity space is exhausted. Python exceptions from `bmesh.new()` or
    /// `bm.from_mesh(mesh)` are propagated; if population fails and freeing the new bmesh also
    /// fails, both are returned as [`BlError::PrimaryAndCleanup`].
    pub fn from_mesh(access: SessionAccess<'_, '_>, mesh: &Mesh) -> Result<Self> {
        ensure_access_thread(access)?;
        let id = reserve_bmesh_id(&NEXT_BMESH_ID)?;
        let py = access.checked_python()?;
        // Move the result of `bmesh.new()` into the owner before any fallible population call. If
        // `from_mesh` fails, the guard below can still free the allocator-owned object and preserve
        // both the population and cleanup diagnostics.
        let obj = import_bmesh(py)?.call_method0(intern!(py, "new"))?.unbind();
        let mut bmesh = Self::from_owned(access, obj, id);
        let primary = (|| -> Result<()> {
            bmesh
                .live_object(py)?
                .call_method1(intern!(py, "from_mesh"), (mesh.bind(py),))?;
            Ok(())
        })();

        match primary {
            Ok(()) => Ok(bmesh),
            Err(primary) => {
                python_helpers::finish_with_cleanup::<Self>(Err(primary), bmesh.close(access))
            }
        }
    }

    /// Runs an operation with this bmesh, then closes its owner.
    ///
    /// Owner and live-handle validation runs before the callback. On every normal callback return,
    /// `close` is attempted exactly once; callback and cleanup failures are both preserved. A
    /// callback panic is resumed after cleanup is attempted. If cleanup also fails during a panic,
    /// that failure is logged because Rust can resume only the original panic. Calling `close`
    /// inside the callback is allowed and remains at-most-once. This method does not call
    /// [`BMesh::to_mesh`]; writeback remains explicit.
    ///
    /// The callback receives a borrowed [`BMeshScope`] so it can edit the bmesh without replacing
    /// or extracting the owner that `with` must close.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before `operation` runs if `access` belongs to a different
    /// owner or thread or the bmesh is already closed. Otherwise returns the error from
    /// `operation` or from closing the bmesh; when both fail, [`BlError::PrimaryAndCleanup`]
    /// carries both.
    ///
    /// ```compile_fail
    /// use blr::{BMesh, BlResult, SessionAccess};
    ///
    /// fn replace_owner(access: SessionAccess<'_, '_>) -> BlResult<()> {
    ///     BMesh::try_new(access)?.with(access, |access, scope| {
    ///         let replacement = BMesh::try_new(access)?;
    ///         let original = std::mem::replace(&mut **scope, replacement);
    ///         drop(original);
    ///         Ok(())
    ///     })
    /// }
    /// ```
    ///
    /// ```compile_fail
    /// use blr::{BMesh, BlResult, SessionAccess};
    ///
    /// fn return_owner(access: SessionAccess<'_, '_>) -> BlResult<BMesh> {
    ///     BMesh::try_new(access)?.with(access, |_access, scope| Ok(**scope))
    /// }
    /// ```
    ///
    /// ```compile_fail
    /// use blr::{BMesh, BlResult, SessionAccess};
    ///
    /// fn return_borrowed_owner<'a>(access: SessionAccess<'_, '_>) -> BlResult<&'a BMesh> {
    ///     BMesh::try_new(access)?.with(access, |_access, scope| Ok(&**scope))
    /// }
    /// ```
    pub fn with<R>(
        mut self,
        access: SessionAccess<'_, '_>,
        operation: impl FnOnce(SessionAccess<'_, '_>, &mut BMeshScope<'_>) -> Result<R>,
    ) -> Result<R> {
        self.checked_python(access)?;
        let callback = {
            let mut scope = BMeshScope::new(&mut self);
            panic::catch_unwind(AssertUnwindSafe(|| operation(access, &mut scope)))
        };
        let cleanup = if self.obj.is_some() {
            self.close(access)
        } else {
            Ok(())
        };

        match callback {
            Ok(primary) => python_helpers::finish_with_cleanup(primary, cleanup),
            Err(payload) => {
                if let Err(error) = cleanup {
                    log_bmesh_cleanup_after_callback_panic(&error, self.id, self.generation);
                }
                panic::resume_unwind(payload);
            }
        }
    }

    /// Frees the live bmesh object using an owner-checked session access.
    ///
    /// The handle is marked closed before Python's `free()` call, so a cleanup
    /// error cannot leave a resource which safe Rust might try to use again; cached vertex handles
    /// are released as part of that same transition. Repeated calls after close return `Ok(())`
    /// without accessing Python, including after a failed `free()`. While the handle is live, an
    /// access for a different owner or thread is rejected, and terminal runtime invalidation is
    /// returned as [`BlError::DependencyError`].
    ///
    /// # Errors
    ///
    /// While the handle is live, returns [`BlError::ValueError`] if `access` belongs to a
    /// different owner or thread, and [`BlError::DependencyError`] after terminal runtime
    /// invalidation. Python exceptions from `free()` are propagated, and a panic during `free()` is
    /// returned as [`BlError::DependencyError`].
    pub fn close(&mut self, access: SessionAccess<'_, '_>) -> Result<()> {
        if self.obj.is_none() {
            self.verts.clear();
            return Ok(());
        }

        let py = self.checked_python(access)?;
        let Some(obj) = self.obj.take() else {
            return Ok(());
        };
        // Release every cached BMVert as part of the same state transition as the owning bmesh.
        // This also runs when Python's free() reports an error; the object is intentionally not
        // retained for a retry, so Drop cannot repeat the explicit cleanup attempt.
        self.verts.clear();

        let result = panic::catch_unwind(AssertUnwindSafe(|| -> PyResult<()> {
            obj.bind(py).call_method0(intern!(py, "free"))?;
            Ok(())
        }));

        match result {
            Ok(result) => result.map_err(BlError::from),
            Err(payload) => Err(BlError::DependencyError(format!(
                "BMesh close panicked: {}",
                panic_payload_message(payload.as_ref()),
            ))),
        }
    }
}

fn log_bmesh_cleanup_after_callback_panic(error: &BlError, bmesh_id: u64, generation: u64) {
    tracing::warn!(
        resource = "bmesh",
        operation = "free",
        bmesh_id,
        generation,
        category = error.tracing_category(),
        "bmesh cleanup failed after callback panic"
    );
}

/// The number of vertices, edges and faces in a [`BmGeom`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ElementCounts {
    /// Number of vertices.
    pub vertices: usize,
    /// Number of edges.
    pub edges: usize,
    /// Number of faces.
    pub faces: usize,
}

/// An owned, heterogeneous set of bmesh elements (verts, edges, faces).
///
/// Produced by the whole-collection selectors ([`BMesh::all_verts`] etc.) and returned by the
/// editing operators; passed back into operators to chain edits. Holds `Py<PyAny>` handles
/// (GIL-independent).
///
/// A `BmGeom` is a **snapshot** taken at one bmesh topology generation. A topology-changing operator
/// (delete, dissolve, remove-doubles, subdivide, triangulate, …) frees the underlying C elements,
/// which would leave an earlier snapshot dangling. To keep the safe API sound, every `BmGeom` is
/// stamped with its owning bmesh's identity and generation, and **every** mutating operator bumps
/// the generation — a deliberately conservative superset of the element-freeing ones, so no unsound
/// case can slip through. An operator therefore **rejects** a snapshot that is stale (captured
/// before any mutating op — even a non-freeing one such as `translate`) or foreign (from another
/// bmesh) with a clean [`BlError::ValueError`] — never undefined behaviour. To continue a chain,
/// re-snapshot (e.g. [`BMesh::all_faces`]) or use the geometry the operator returned.
///
/// This Blender-owned snapshot is deliberately neither [`Send`] nor [`Sync`].
///
/// ```compile_fail
/// use blr::BmGeom;
///
/// fn requires_send<T: Send>() {}
/// requires_send::<BmGeom>();
/// ```
///
/// ```compile_fail
/// use blr::BmGeom;
///
/// fn requires_sync<T: Sync>() {}
/// requires_sync::<BmGeom>();
/// ```
#[derive(Default)]
pub struct BmGeom {
    verts: Vec<Py<PyAny>>,
    edges: Vec<Py<PyAny>>,
    faces: Vec<Py<PyAny>>,
    /// Identity of the owning [`BMesh`] (0 until stamped); guards against cross-bmesh reuse.
    owner_id: u64,
    /// Topology generation at capture; guards against reuse across a mutating op.
    generation: u64,
    /// Makes the Blender-owned snapshot thread-affine despite `Py<T>` being `Send`/`Sync`.
    _not_send_sync: PhantomData<Rc<()>>,
}

/// Formats identity and element counts only; it never calls into Python.
impl Debug for BmGeom {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("BmGeom")
            .field("owner_id", &self.owner_id)
            .field("generation", &self.generation)
            .field("verts", &self.verts.len())
            .field("edges", &self.edges.len())
            .field("faces", &self.faces.len())
            .finish_non_exhaustive()
    }
}

/// Refcount-only clones of `handles`; this does not inspect Blender state.
fn clone_handles(access: SessionAccess<'_, '_>, handles: &[Py<PyAny>]) -> Vec<Py<PyAny>> {
    let py = access.raw_python();
    handles.iter().map(|h| h.clone_ref(py)).collect()
}

impl BmGeom {
    /// A set with these handles and this set's owner and generation stamps.
    fn subset(&self, verts: Vec<Py<PyAny>>, edges: Vec<Py<PyAny>>, faces: Vec<Py<PyAny>>) -> Self {
        Self {
            verts,
            edges,
            faces,
            owner_id: self.owner_id,
            generation: self.generation,
            _not_send_sync: PhantomData,
        }
    }

    /// A subset containing only this set's vertices (chainable into an operator).
    #[must_use]
    pub fn verts(&self, access: SessionAccess<'_, '_>) -> Self {
        self.subset(clone_handles(access, &self.verts), Vec::new(), Vec::new())
    }

    /// A subset containing only this set's edges.
    #[must_use]
    pub fn edges(&self, access: SessionAccess<'_, '_>) -> Self {
        self.subset(Vec::new(), clone_handles(access, &self.edges), Vec::new())
    }

    /// A subset containing only this set's faces.
    #[must_use]
    pub fn faces(&self, access: SessionAccess<'_, '_>) -> Self {
        self.subset(Vec::new(), Vec::new(), clone_handles(access, &self.faces))
    }

    /// The number of vertices, edges and faces in this set.
    #[must_use]
    pub fn counts(&self) -> ElementCounts {
        ElementCounts {
            vertices: self.verts.len(),
            edges: self.edges.len(),
            faces: self.faces.len(),
        }
    }

    /// True when the set holds no elements of any kind.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.verts.is_empty() && self.edges.is_empty() && self.faces.is_empty()
    }

    /// This set's vertices as bound handles, for building a `bmesh.ops` argument list.
    pub(super) fn verts_bound<'py>(&self, py: Python<'py>) -> Vec<Bound<'py, PyAny>> {
        self.verts.iter().map(|h| h.bind(py).clone()).collect()
    }

    /// This set's edges as bound handles.
    pub(super) fn edges_bound<'py>(&self, py: Python<'py>) -> Vec<Bound<'py, PyAny>> {
        self.edges.iter().map(|h| h.bind(py).clone()).collect()
    }

    /// This set's faces as bound handles.
    pub(super) fn faces_bound<'py>(&self, py: Python<'py>) -> Vec<Bound<'py, PyAny>> {
        self.faces.iter().map(|h| h.bind(py).clone()).collect()
    }

    /// Every element across all kinds as bound handles (verts, then edges, then faces).
    pub(super) fn all<'py>(&self, py: Python<'py>) -> Vec<Bound<'py, PyAny>> {
        self.verts
            .iter()
            .chain(&self.edges)
            .chain(&self.faces)
            .map(|h| h.bind(py).clone())
            .collect()
    }
}

impl BMesh {
    /// Snapshots a live bmesh collection (`bm.<coll>`, e.g. `"verts"`) into owned handles.
    fn snapshot(&self, py: Python<'_>, coll: &str) -> Result<Vec<Py<PyAny>>> {
        let collection = self.live_object(py)?.getattr(coll)?;
        let mut out = Vec::new();
        for elem in collection.try_iter()? {
            out.push(elem?.unbind());
        }
        Ok(out)
    }

    /// All vertices currently in the bmesh, as a [`BmGeom`] (`list(bm.verts)`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `access` belongs to a different owner or thread or the
    /// bmesh is closed. Python exceptions from iterating `bm.verts` are propagated.
    pub fn all_verts(&self, access: SessionAccess<'_, '_>) -> Result<BmGeom> {
        let py = self.checked_python(access)?;
        Ok(self.stamp(BmGeom {
            verts: self.snapshot(py, "verts")?,
            ..Default::default()
        }))
    }

    /// All edges currently in the bmesh, as a [`BmGeom`] (`list(bm.edges)`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `access` belongs to a different owner or thread or the
    /// bmesh is closed. Python exceptions from iterating `bm.edges` are propagated.
    pub fn all_edges(&self, access: SessionAccess<'_, '_>) -> Result<BmGeom> {
        let py = self.checked_python(access)?;
        Ok(self.stamp(BmGeom {
            edges: self.snapshot(py, "edges")?,
            ..Default::default()
        }))
    }

    /// All faces currently in the bmesh, as a [`BmGeom`] (`list(bm.faces)`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `access` belongs to a different owner or thread or the
    /// bmesh is closed. Python exceptions from iterating `bm.faces` are propagated.
    pub fn all_faces(&self, access: SessionAccess<'_, '_>) -> Result<BmGeom> {
        let py = self.checked_python(access)?;
        Ok(self.stamp(BmGeom {
            faces: self.snapshot(py, "faces")?,
            ..Default::default()
        }))
    }

    /// Calls a geometry-returning `bmesh.ops` operator and normalizes its result dict into one
    /// [`BmGeom`]. The bmesh is passed as the first positional arg; `kwargs` carries the rest.
    pub(super) fn run_op_returning(
        &mut self,
        py: Python<'_>,
        name: &str,
        geom: &BmGeom,
        kwargs: &Bound<'_, PyDict>,
    ) -> Result<BmGeom> {
        let input = geom.counts();
        let span = tracing::debug_span!(
            "blr.bmesh.operator",
            bmesh_operator = name,
            returns_geometry = true,
            keyword_count = kwargs.len(),
            input_verts = input.vertices,
            input_edges = input.edges,
            input_faces = input.faces,
            generation = self.generation,
        );
        let _entered = span.enter();
        let result: Result<BmGeom> = (|| {
            self.check_geom(geom)?;
            // Resolve the operation before poisoning snapshots. Lookup is preflight and cannot
            // have changed the bmesh; once the callable is found, every error in the attempted
            // call or result harvest remains uncertain and must retain the poison transition.
            let ops = import_bmesh(py)?.getattr(intern!(py, "ops"))?;
            let function = ops.getattr(name)?;
            self.invalidate_geom();
            let result = (|| -> Result<BmGeom> {
                let result = function.call((self.live_object(py)?,), Some(kwargs))?;
                let dict = result.cast_into::<PyDict>().map_err(|e| {
                    BlError::TypeError(format!("bmesh.ops.{name} did not return a dict: {e}"))
                })?;
                let mut all: Vec<Bound<'_, PyAny>> = Vec::new();
                for (_key, value) in dict.iter() {
                    // Harvest only list-valued entries. Some ops (e.g. triangulate) also return
                    // dict-valued metadata (face_map / face_map_double) whose iteration would
                    // yield spurious "result" elements; those are not geometry, so skip any
                    // non-list value.
                    if value.is_instance_of::<PyList>() {
                        for elem in value.try_iter()? {
                            all.push(elem?);
                        }
                    }
                }
                let result = partition(py, all)?;
                Ok(self.stamp(result))
            })();
            result.map_err(|source| BlError::PartialMutation {
                operation: "bmesh operator",
                completed_steps: 0,
                source: Box::new(source),
            })
        })();

        match &result {
            Ok(output) => {
                let output_counts = output.counts();
                // Distinct from the in-place "bmesh operator completed": the tracing contract
                // requires one field shape per event message, and only this variant reports
                // output geometry counts.
                tracing::debug!(
                    output_verts = output_counts.vertices,
                    output_edges = output_counts.edges,
                    output_faces = output_counts.faces,
                    "bmesh operator returned geometry"
                );
            }
            Err(error) => log_bmesh_operator_failure(error),
        }
        result
    }

    /// Calls an in-place `bmesh.ops` operator (one that returns no geometry, e.g. translate/delete).
    pub(super) fn run_op_inplace(
        &mut self,
        py: Python<'_>,
        name: &str,
        geom: &BmGeom,
        kwargs: &Bound<'_, PyDict>,
    ) -> Result<()> {
        let input = geom.counts();
        let span = tracing::debug_span!(
            "blr.bmesh.operator",
            bmesh_operator = name,
            returns_geometry = false,
            keyword_count = kwargs.len(),
            input_verts = input.vertices,
            input_edges = input.edges,
            input_faces = input.faces,
            generation = self.generation,
        );
        let _entered = span.enter();
        let result: Result<()> = (|| {
            self.check_geom(geom)?;
            // Keep lookup outside the poison boundary. Once a callable is resolved, the
            // generation is bumped before invocation so a free-then-raise operation cannot leave
            // a snapshot captured before this call looking current.
            let ops = import_bmesh(py)?.getattr(intern!(py, "ops"))?;
            let function = ops.getattr(name)?;
            self.invalidate_geom();
            let result = function.call((self.live_object(py)?,), Some(kwargs));
            result
                .map(|_| ())
                .map_err(BlError::from)
                .map_err(|source| BlError::PartialMutation {
                    operation: "bmesh operator",
                    completed_steps: 0,
                    source: Box::new(source),
                })
        })();

        match &result {
            Ok(()) => tracing::debug!("bmesh operator completed"),
            Err(error) => log_bmesh_operator_failure(error),
        }
        result
    }

    /// Verifies a [`BmGeom`] belongs to this bmesh and was captured at the current topology
    /// generation; a foreign or stale snapshot yields [`BlError::ValueError`] instead of feeding a
    /// dangling element handle into `bmesh.ops`.
    fn check_geom(&self, geom: &BmGeom) -> Result<()> {
        if geom.owner_id != self.id {
            return Err(BlError::ValueError(
                "BmGeom belongs to a different BMesh".to_string(),
            ));
        }
        self.ensure_generation_available("BmGeom")?;
        if geom.generation != self.generation {
            return Err(BlError::ValueError(
                "BmGeom is stale: a bmesh operator ran after it was captured; \
                 re-snapshot (e.g. `all_faces`) or use the geometry the operator returned"
                    .to_string(),
            ));
        }
        Ok(())
    }

    /// Records that a mutating operator was dispatched, invalidating every previously captured
    /// [`BmGeom`] and [`BmVert`]. Drop cached wrappers now; operator arguments keep their own
    /// references alive until the Python call and result handling finish.
    fn invalidate_geom(&mut self) {
        self.verts.clear();
        if let Some(generation) = self.generation.checked_add(1) {
            self.generation = generation;
        } else {
            self.generation_exhausted = true;
        }
    }

    fn ensure_generation_available(&self, element: &str) -> Result<()> {
        if self.generation_exhausted {
            return Err(BlError::ValueError(format!(
                "{element} is stale: the BMesh topology generation is exhausted"
            )));
        }
        Ok(())
    }

    /// Stamps a freshly built [`BmGeom`] with this bmesh's identity and current generation.
    fn stamp(&self, mut geom: BmGeom) -> BmGeom {
        geom.owner_id = self.id;
        geom.generation = self.generation;
        geom
    }

    /// Returns the raw Python token after checking that the session access belongs to this live
    /// bmesh and that the current thread is its owner. This is the single guard used by every
    /// public Blender-touching method.
    pub(super) fn checked_python<'py>(
        &self,
        access: SessionAccess<'_, 'py>,
    ) -> Result<Python<'py>> {
        if access.owner_thread() != self.owner_thread {
            return Err(BlError::ValueError(
                "BMesh belongs to a different Blender session or owner thread".to_string(),
            ));
        }
        thread_safety::ensure_current_thread(self.owner_thread)?;
        if self.obj.is_none() {
            return Err(BlError::ValueError(
                "BMesh is already closed; its Blender object cannot be used".to_string(),
            ));
        }
        access.checked_python()
    }

    /// Returns the live Python object. Callers must perform the public access check first.
    fn live_object<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyAny>> {
        self.obj
            .as_ref()
            .ok_or_else(|| BlError::ValueError("BMesh is already closed".to_string()))
            .map(|obj| obj.bind(py).clone())
    }
}

impl Drop for BMesh {
    fn drop(&mut self) {
        let _ = panic::catch_unwind(AssertUnwindSafe(|| {
            // Take ownership before any interpreter attach attempt. Once Drop starts cleanup is
            // best-effort and must never make a second free attempt after an attach failure.
            let Some(obj) = self.obj.take() else {
                return;
            };

            let current_thread = thread::current().id();
            if current_thread != self.owner_thread {
                tracing::warn!(
                    resource = "bmesh",
                    operation = "free",
                    bmesh_id = self.id,
                    generation = self.generation,
                    current_thread = ?current_thread,
                    owner_thread = ?self.owner_thread,
                    "bmesh cleanup skipped on the wrong thread",
                );
                return;
            }

            if let Err(error) = runtime::ensure_live_if_initialized() {
                tracing::warn!(
                    resource = "bmesh",
                    operation = "free",
                    bmesh_id = self.id,
                    generation = self.generation,
                    category = error.tracing_category(),
                    "bmesh cleanup skipped after runtime invalidation",
                );
                return;
            }

            let result = panic::catch_unwind(AssertUnwindSafe(|| {
                Python::try_attach(|py| -> PyResult<()> {
                    self.verts.clear();
                    obj.bind(py).call_method0(intern!(py, "free"))?;
                    Ok(())
                })
            }));

            match result {
                Ok(Some(Ok(()))) => {}
                Ok(Some(Err(error))) => log_bmesh_cleanup_failure(&error, self.id, self.generation),
                Ok(None) => tracing::warn!(
                    resource = "bmesh",
                    operation = "free",
                    bmesh_id = self.id,
                    generation = self.generation,
                    "bmesh cleanup skipped because Python was unavailable",
                ),
                Err(payload) => log_bmesh_cleanup_panic(payload.as_ref(), self.id, self.generation),
            }
        }));
    }
}

fn ensure_access_thread(access: SessionAccess<'_, '_>) -> Result<()> {
    thread_safety::ensure_current_thread(access.owner_thread())
}

fn panic_payload_message(payload: &(dyn Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<String>() {
        return message.clone();
    }
    if let Some(message) = payload.downcast_ref::<&str>() {
        return (*message).to_string();
    }

    "unknown panic payload".to_string()
}

fn panic_payload_category(payload: &(dyn Any + Send)) -> &'static str {
    if payload.is::<String>() || payload.is::<&str>() {
        "text"
    } else {
        "unknown"
    }
}

#[cfg(test)]
mod tests {
    use super::{BMesh, Mesh};
    use crate::error::BlError;
    use crate::result::Result;
    use crate::runtime::BlenderSession;
    use crate::types::objects::mesh_geometry::EvaluatedMeshReservation;
    use crate::utils::{test_child, test_tracing};
    use pyo3::exceptions::{PyReferenceError, PyRuntimeError};
    use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods, PyList};
    use pyo3::{Bound, Python};
    use std::cell::Cell;
    use std::ffi::CString;
    use std::panic::AssertUnwindSafe;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::{env, panic};

    #[test]
    fn counts_name_each_element_kind() {
        Python::initialize();
        Python::attach(|py| {
            let geom = super::BmGeom {
                verts: vec![py.None()],
                edges: vec![py.None(), py.None()],
                faces: vec![py.None(), py.None(), py.None()],
                ..Default::default()
            };
            assert_eq!(
                geom.counts(),
                super::ElementCounts {
                    vertices: 1,
                    edges: 2,
                    faces: 3,
                }
            );
            assert_eq!(
                super::BmGeom::default().counts(),
                super::ElementCounts::default()
            );
        });
    }

    #[test]
    fn bmesh_identities_fail_closed_instead_of_wrapping() {
        let ids = AtomicU64::new(u64::MAX - 1);
        assert_eq!(
            super::reserve_bmesh_id(&ids).expect("available BMesh identity must be reserved"),
            u64::MAX - 1
        );
        for _ in 0..2 {
            let error = super::reserve_bmesh_id(&ids)
                .expect_err("exhausted BMesh identity space must reject reservations");
            assert!(
                matches!(&error, BlError::ValueError(message)
                    if message == "the process-wide BMesh identity space is exhausted"),
                "{error:?}"
            );
            assert_eq!(ids.load(Ordering::Relaxed), u64::MAX);
        }
    }

    #[test]
    fn bmesh_failure_traces_keep_categories_and_omit_private_paths() {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|_| {
            let secret_path = "/private/users/alice/mesh.blend";
            let operator_error = BlError::ValueError(format!("operator failed at {secret_path}"));
            let cleanup_error = PyRuntimeError::new_err(format!("cleanup failed at {secret_path}"));
            let panic_payload = Box::new(format!("cleanup panic at {secret_path}"));

            let ((), capture) = test_tracing::with_capture(|| {
                super::log_bmesh_operator_failure(&operator_error);
                super::log_bmesh_cleanup_failure(&cleanup_error, 9, 4);
                super::log_bmesh_cleanup_panic(panic_payload.as_ref(), 9, 4);
            });
            assert_eq!(capture.warn_events().len(), 3);
            let operator = capture.events_named("bmesh operator failed")[0];
            assert_eq!(operator.field("status"), Some("error"));
            assert_eq!(operator.field("category"), Some("value"));
            let cleanup = capture.events_named("bmesh cleanup failed; error ignored")[0];
            assert_eq!(cleanup.field("category"), Some("python"));
            assert_eq!(cleanup.field("bmesh_id"), Some("9"));
            assert_eq!(cleanup.field("generation"), Some("4"));
            let panic = capture.events_named("bmesh cleanup panicked; error ignored")[0];
            assert_eq!(panic.field("panic_category"), Some("text"));
            assert!(
                !format!("{capture:?}").contains(secret_path),
                "captured tracing output must redact the secret path"
            );
            assert!(
                operator_error.to_string().contains(secret_path),
                "operator error must retain the secret path"
            );
            assert!(
                cleanup_error.to_string().contains(secret_path),
                "cleanup error must retain the secret path"
            );
        });
    }

    fn install_fake_bmesh(py: Python<'_>) -> Result<Bound<'_, PyDict>> {
        let globals = PyDict::new(py);
        let code = CString::new(concat!(
            "import sys, types\n",
            "stats = {'new': 0, 'from_mesh': 0, 'free': 0, 'free_error': False, 'vertex_dropped': 0, 'vertex_dropped_at_free': 0}\n",
            "class Mesh: pass\n",
            "class TrackedVertex:\n",
            "    def __del__(self):\n",
            "        stats['vertex_dropped'] += 1\n",
            "class VertCollection:\n",
            "    def new(self, co):\n",
            "        return TrackedVertex()\n",
            "class FakeBMesh:\n",
            "    def __init__(self):\n",
            "        self.verts = VertCollection()\n",
            "    def from_mesh(self, mesh):\n",
            "        stats['from_mesh'] += 1\n",
            "        raise RuntimeError('from_mesh failure')\n",
            "    def free(self):\n",
            "        stats['free'] += 1\n",
            "        stats['vertex_dropped_at_free'] = stats['vertex_dropped']\n",
            "        if stats['free_error']:\n",
            "            raise RuntimeError('free failure')\n",
            "def new():\n",
            "    stats['new'] += 1\n",
            "    return FakeBMesh()\n",
            "fake_types = types.ModuleType('bpy.types')\n",
            "fake_types.Mesh = Mesh\n",
            "fake_bpy = types.ModuleType('bpy')\n",
            "fake_handlers = types.SimpleNamespace(\n",
            "    load_pre=[], load_post=[], load_post_fail=[],\n",
            ")\n",
            "def persistent(callback):\n",
            "    callback._bpy_persistent = None\n",
            "    return callback\n",
            "fake_handlers.persistent = persistent\n",
            "fake_bpy.app = types.SimpleNamespace(version=(5, 3, 0), handlers=fake_handlers)\n",
            "fake_bpy.types = fake_types\n",
            "fake_bmesh = types.ModuleType('bmesh')\n",
            "fake_bmesh.new = new\n",
            "sys.modules['bpy'] = fake_bpy\n",
            "sys.modules['bpy.types'] = fake_types\n",
            "sys.modules['bmesh'] = fake_bmesh\n",
        ))
        .expect("fake bmesh source has no interior NUL");
        py.run(code.as_c_str(), Some(&globals), None)?;
        let stats = globals
            .get_item("stats")?
            .ok_or_else(|| BlError::ValueError("fake bmesh stats were not created".to_string()))?;
        Ok(stats
            .cast::<PyDict>()
            .map_err(|error| BlError::TypeError(error.to_string()))?
            .clone())
    }

    fn stat(stats: &Bound<'_, PyDict>, key: &str) -> Result<usize> {
        Ok(stats
            .get_item(key)?
            .ok_or_else(|| BlError::ValueError(format!("missing fake bmesh stat {key}")))?
            .extract()?)
    }

    fn install_fake_bmesh_operator_failure(py: Python<'_>) -> Result<Bound<'_, PyDict>> {
        let stats = install_fake_bmesh(py)?;
        stats.set_item("mutated", false)?;
        stats.set_item("returning_mutated", false)?;
        stats.set_item("returning_malformed", 0)?;
        let globals = PyDict::new(py);
        globals.set_item("stats", stats.clone())?;
        let code = CString::new(concat!(
            "import types\n",
            "def mutate_then_raise(_bmesh, **_kwargs):\n",
            "    stats['mutated'] = True\n",
            "    raise RuntimeError('mutating bmesh op failure')\n",
            "def returning_mutate_then_raise(_bmesh, **_kwargs):\n",
            "    stats['returning_mutated'] = True\n",
            "    raise RuntimeError('returning mutating bmesh op failure')\n",
            "def returning_malformed(_bmesh, **_kwargs):\n",
            "    stats['returning_malformed'] += 1\n",
            "    return []\n",
            "fake_bmesh_ops = types.SimpleNamespace(\n",
            "    mutate_then_raise=mutate_then_raise,\n",
            "    returning_mutate_then_raise=returning_mutate_then_raise,\n",
            "    returning_malformed=returning_malformed,\n",
            ")\n",
        ))
        .expect("fake bmesh operator source has no interior NUL");
        py.run(code.as_c_str(), Some(&globals), None)?;
        let ops = globals
            .get_item("fake_bmesh_ops")?
            .ok_or_else(|| BlError::ValueError("fake bmesh ops were not created".to_owned()))?;
        py.import("bmesh")?.setattr("ops", ops)?;
        Ok(stats)
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one process per test) inside the bpy container"]
    fn drop_releases_real_bmesh_handle_without_gc() -> Result<()> {
        let session = BlenderSession::initialize()?;
        session.with_python(|access| -> Result<()> {
            let py = access.checked_python()?;

            // Keep a Python reference after Rust drops BMesh. This makes Blender's deterministic
            // use-after-free guard observable without depending on Python garbage collection.
            let mut bmesh = BMesh::try_new(access)?;
            let raw = bmesh
                .obj
                .as_ref()
                .expect("new BMesh must retain its Python object")
                .clone_ref(py);
            bmesh.add_vert(access, [0.0, 0.0, 0.0])?;
            drop(bmesh);

            let released = raw.bind(py).getattr("verts");
            match released {
                Err(error) => assert!(
                    error.is_instance_of::<PyReferenceError>(py),
                    "dropped BMesh must report ReferenceError, got {error}"
                ),
                Ok(_) => panic!("BMesh::Drop did not release the real Blender handle"),
            }
            Ok(())
        })
    }

    #[test]
    fn acquisition_guard_and_close_release_contract() {
        const CHILD: &str = "BLR_BMESH_ACQUISITION_GUARD_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "bmesh::owned::tests::acquisition_guard_and_close_release_contract",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let stats = install_fake_bmesh(py)?;
            let session = BlenderSession::from_attached(py)?;
            session.with_python(|access| -> Result<()> {
                let mesh_obj = py.import("bpy.types")?.getattr("Mesh")?.call0()?;
                let mesh = Mesh::from_py_any(mesh_obj)?;

                let first = BMesh::from_mesh(access, &mesh);
                assert!(
                    matches!(first, Err(BlError::PyError(_))),
                    "from_mesh failure must preserve the python error"
                );
                assert_eq!(stat(&stats, "new")?, 1);
                assert_eq!(stat(&stats, "from_mesh")?, 1);
                assert_eq!(stat(&stats, "free")?, 1);

                stats.set_item("free_error", true)?;
                let second = BMesh::from_mesh(access, &mesh);
                match second {
                    Err(BlError::PrimaryAndCleanup { primary, cleanup }) => {
                        assert!(
                            primary.to_string().contains("from_mesh failure"),
                            "from_mesh failure must remain the primary error"
                        );
                        assert!(
                            cleanup.to_string().contains("free failure"),
                            "free failure must remain the cleanup error"
                        );
                    }
                    _ => panic!("from_mesh and free failures must both be preserved"),
                }
                assert_eq!(stat(&stats, "new")?, 2);
                assert_eq!(stat(&stats, "from_mesh")?, 2);
                assert_eq!(stat(&stats, "free")?, 2);

                stats.set_item("free_error", false)?;
                let mut closed = BMesh::try_new(access)?;
                let _ = closed.add_vert(access, [0.0, 0.0, 0.0])?;
                closed.close(access)?;
                py.import("gc")?.call_method0("collect")?;
                assert_eq!(stat(&stats, "free")?, 3);
                assert_eq!(stat(&stats, "vertex_dropped")?, 1);
                assert!(closed.close(access).is_ok(), "close is idempotent");
                assert_eq!(stat(&stats, "free")?, 3, "repeat close must not call free");
                drop(closed);
                assert_eq!(stat(&stats, "free")?, 3);

                stats.set_item("free_error", true)?;
                let mut failed_close = BMesh::try_new(access)?;
                let _ = failed_close.add_vert(access, [0.0, 0.0, 0.0])?;
                assert!(
                    failed_close.close(access).is_err(),
                    "free failure must be returned on close"
                );
                py.import("gc")?.call_method0("collect")?;
                assert_eq!(stat(&stats, "free")?, 4);
                assert_eq!(stat(&stats, "vertex_dropped")?, 2);
                assert!(
                    failed_close.close(access).is_ok(),
                    "failed close is idempotent"
                );
                assert_eq!(stat(&stats, "free")?, 4, "repeat close must not retry free");
                drop(failed_close);
                assert_eq!(stat(&stats, "free")?, 4);
                Ok(())
            })
        })
        .expect("BMesh guard test child must complete");
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one child-process test enumerates every `with` cleanup scenario in a single match"
    )]
    fn scoped_with_checks_cleanup_contract() {
        const CHILD: &str = "BLR_BMESH_WITH_CHILD";
        let Some(scenario) = env::var_os(CHILD) else {
            for scenario in [
                "success",
                "body-error",
                "cleanup-error",
                "both-errors",
                "panic",
                "panic-cleanup-error",
                "early-close",
                "closed-input",
            ] {
                test_child::run_exact_child(
                    "bmesh::owned::tests::scoped_with_checks_cleanup_contract",
                    CHILD,
                    scenario,
                );
            }
            return;
        };
        let scenario = scenario.to_string_lossy();

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let stats = install_fake_bmesh(py)?;
            let session = BlenderSession::from_attached(py)?;
            session.with_python(|access| -> Result<()> {
                let mut bmesh = BMesh::try_new(access)?;
                if matches!(
                    scenario.as_ref(),
                    "cleanup-error" | "both-errors" | "panic-cleanup-error"
                ) {
                    stats.set_item("free_error", true)?;
                }

                match scenario.as_ref() {
                    "success" => {
                        let result = bmesh.with(access, |access, bm| {
                            let _vertex = bm.add_vert(access, [0.0, 0.0, 0.0])?;
                            Ok(17)
                        })?;
                        assert_eq!(result, 17);
                    }
                    "body-error" => {
                        let result = bmesh.with(access, |_access, _bm| -> Result<()> {
                            Err(BlError::ValueError("callback failure".to_owned()))
                        });
                        assert!(matches!(result, Err(BlError::ValueError(message)) if message == "callback failure"), "callback error must survive cleanup");
                    }
                    "cleanup-error" => {
                        let result = bmesh.with(access, |_access, _bm| Ok(()));
                        assert!(matches!(result, Err(BlError::PyError(error)) if error.to_string().contains("free failure")), "cleanup error must be returned after a successful callback");
                    }
                    "both-errors" => {
                        let result = bmesh.with(access, |_access, _bm| -> Result<()> {
                            Err(BlError::ValueError("callback failure".to_owned()))
                        });
                        match result {
                            Err(BlError::PrimaryAndCleanup { primary, cleanup }) => {
                                assert!(primary.to_string().contains("callback failure"), "callback failure must remain the primary error");
                                assert!(cleanup.to_string().contains("free failure"), "free failure must remain the cleanup error");
                            }
                            other => panic!("callback and cleanup failures must both survive: {other:?}"),
                        }
                    }
                    "panic" | "panic-cleanup-error" => {
                        let (panic, capture) = test_tracing::with_capture(|| {
                            panic::catch_unwind(AssertUnwindSafe(|| {
                                let _ = bmesh.with(access, |_access, _bm| -> Result<()> {
                                    panic!("callback panic")
                                });
                            }))
                        });
                        assert!(panic.is_err(), "callback panic must resume after cleanup");
                        if scenario == "panic-cleanup-error" {
                            assert_eq!(
                                capture
                                    .events_named("bmesh cleanup failed after callback panic")
                                    .len(),
                                1,
                                "cleanup failure during panic must be logged"
                            );
                        }
                    }
                    "early-close" => {
                        bmesh.with(access, |access, bm| {
                            bm.close(access)?;
                            Ok(())
                        })?;
                    }
                    "closed-input" => {
                        bmesh.close(access)?;
                        let callback_ran = Cell::new(false);
                        let result = bmesh.with(access, |_access, _bm| {
                            callback_ran.set(true);
                            Ok(())
                        });
                        assert!(matches!(result, Err(BlError::ValueError(_))), "closed bmesh must reject the callback");
                        assert!(!callback_ran.get(), "closed owner must be rejected before callback");
                    }
                    other => panic!("unknown scoped BMesh scenario {other}"),
                }

                assert_eq!(stat(&stats, "free")?, 1, "free must be attempted at most once");
                Ok(())
            })
        })
        .expect("scoped BMesh test child must complete");
    }

    #[test]
    fn drop_releases_cached_vertices_before_free() {
        const CHILD: &str = "BLR_BMESH_DROP_CACHE_ORDER_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "bmesh::owned::tests::drop_releases_cached_vertices_before_free",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let stats = install_fake_bmesh(py)?;
            let session = BlenderSession::from_attached(py)?;
            session.with_python(|access| -> Result<()> {
                let mut bmesh = BMesh::try_new(access)?;
                let _ = bmesh.add_vert(access, [0.0, 0.0, 0.0])?;

                drop(bmesh);

                assert_eq!(stat(&stats, "vertex_dropped_at_free")?, 1);
                assert_eq!(stat(&stats, "free")?, 1);
                Ok(())
            })
        })
        .expect("BMesh implicit-drop ordering test must initialize Python");
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "linear child-process scenario checks lookup, failure and poisoning in sequence"
    )]
    fn operator_failure_poisoning_stays_after_lookup_preflight() {
        const CHILD: &str = "BLR_BMESH_OPERATOR_FAILURE_PHASE_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "bmesh::owned::tests::operator_failure_poisoning_stays_after_lookup_preflight",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let stats = install_fake_bmesh_operator_failure(py)?;
            let session = BlenderSession::from_attached(py)?;
            session.with_python(|access| -> Result<()> {
                let mut bmesh = BMesh::try_new(access)?;
                let geom = bmesh.stamp(super::BmGeom {
                    verts: vec![py.None()],
                    ..Default::default()
                });
                let kwargs = PyDict::new(py);

                // An absent callable is proven lookup preflight. It must not poison the
                // snapshot, so the generation remains usable for the subsequent dispatch.
                let lookup = bmesh
                    .run_op_inplace(py, "missing", &geom, &kwargs)
                    .expect_err("missing bmesh callable must fail during lookup");
                assert!(matches!(lookup, BlError::PyError(_)), "missing operator lookup must return a Python error");
                assert_eq!(bmesh.generation, 0);

                // The fake operation records a mutation before raising. Once its callable was
                // resolved, the generation bump is retained and the native Python error remains
                // nested below the structural partial outcome.
                let failure = bmesh
                    .run_op_inplace(py, "mutate_then_raise", &geom, &kwargs)
                    .expect_err("mutating bmesh failure must be reported");
                assert!(matches!(
                    failure,
                    BlError::PartialMutation {
                        operation: "bmesh operator",
                        completed_steps: 0,
                        source,
                    } if matches!(*source, BlError::PyError(_))
                ), "mutating operator failure must report partial mutation");
                assert!(
                    stats
                        .get_item("mutated")?
                        .ok_or_else(|| BlError::ValueError(
                            "missing fake bmesh mutation marker".to_owned()
                        ))?
                        .extract::<bool>()?,
                    "fake bmesh operator must cross its mutation point before raising"
                );
                assert_eq!(bmesh.generation, 1);

                let stale = bmesh
                    .translate(access, [0.0; 3], &geom)
                    .expect_err("old geometry must be rejected after the failed dispatch");
                assert!(matches!(
                    stale,
                    BlError::ValueError(message) if message.contains("BmGeom is stale")
                ), "failed operator dispatch must stale its geometry snapshot");

                // Geometry-returning operators use the same poison boundary. The callable runs
                // past its mutation point before raising, so its native Python error stays nested
                // under PartialMutation and the input snapshot is stale afterward.
                let returning_geom = bmesh.stamp(super::BmGeom {
                    verts: vec![py.None()],
                    ..Default::default()
                });
                let returning_failure = bmesh
                    .run_op_returning(
                        py,
                        "returning_mutate_then_raise",
                        &returning_geom,
                        &kwargs,
                    )
                    .expect_err("returning bmesh failure must be reported");
                assert!(matches!(
                    returning_failure,
                    BlError::PartialMutation {
                        operation: "bmesh operator",
                        completed_steps: 0,
                        source,
                    } if matches!(*source, BlError::PyError(_))
                ), "returning operator failure must report partial mutation");
                assert!(
                    stats
                        .get_item("returning_mutated")?
                        .ok_or_else(|| BlError::ValueError(
                            "missing returning mutation marker".to_owned()
                        ))?
                        .extract::<bool>()?,
                    "returning bmesh operator must cross its mutation point before raising"
                );
                assert_eq!(bmesh.generation, 2);
                let returning_stale = bmesh
                    .translate(access, [0.0; 3], &returning_geom)
                    .expect_err("returning failure must stale its input geometry");
                assert!(matches!(
                    returning_stale,
                    BlError::ValueError(message) if message.contains("BmGeom is stale")
                ), "failed returning operator must stale its geometry snapshot");

                // A successful Python call with an unusable result still crosses the returning
                // operator boundary. Result conversion therefore reports PartialMutation and
                // keeps the conversion error as its structural source.
                let malformed_geom = bmesh.stamp(super::BmGeom {
                    verts: vec![py.None()],
                    ..Default::default()
                });
                let malformed = bmesh
                    .run_op_returning(py, "returning_malformed", &malformed_geom, &kwargs)
                    .expect_err("malformed returning bmesh result must be reported");
                assert!(matches!(
                    malformed,
                    BlError::PartialMutation {
                        operation: "bmesh operator",
                        completed_steps: 0,
                        source,
                    } if matches!(source.as_ref(), BlError::TypeError(message) if message.contains("did not return a dict"))
                ), "malformed returning result must report partial mutation");
                assert_eq!(
                    stats
                        .get_item("returning_malformed")?
                        .ok_or_else(|| BlError::ValueError(
                            "missing malformed result marker".to_owned()
                        ))?
                        .extract::<usize>()?,
                    1
                );
                assert_eq!(bmesh.generation, 3);
                let malformed_stale = bmesh
                    .translate(access, [0.0; 3], &malformed_geom)
                    .expect_err("malformed result must stale its input geometry");
                assert!(matches!(
                    malformed_stale,
                    BlError::ValueError(message) if message.contains("BmGeom is stale")
                ), "malformed returning result must stale its geometry snapshot");
                bmesh.close(access)?;
                Ok(())
            })
        })
        .expect("BMesh operator phase test must initialize Python");
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one child-process test covers the lookup, failure and success `to_mesh` phases"
    )]
    fn to_mesh_preflight_and_dispatch_reservation_contract() {
        const CHILD: &str = "BLR_BMESH_TO_MESH_CHILD";
        let Some(scenario) = env::var_os(CHILD) else {
            for scenario in ["lookup", "failure", "success"] {
                test_child::run_exact_child(
                    "bmesh::owned::tests::to_mesh_preflight_and_dispatch_reservation_contract",
                    CHILD,
                    scenario,
                );
            }
            return;
        };
        let scenario = scenario.to_string_lossy();

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_fake_bmesh(py)?;
            let session = BlenderSession::from_attached(py)?;
            session.with_python(|access| -> Result<()> {
                let mesh_obj = py.import("bpy.types")?.getattr("Mesh")?.call0()?;
                let mesh = Mesh::from_py_any(mesh_obj)?;
                let bmesh = BMesh::try_new(access)?;
                let events = PyList::empty(py);
                if scenario != "lookup" {
                    let globals = PyDict::new(py);
                    globals.set_item("events", &events)?;
                    let body = if scenario == "failure" {
                        "    raise RuntimeError('to_mesh failed after call')\n"
                    } else {
                        "    return None\n"
                    };
                    let code = CString::new(format!(
                        "def write(_mesh):\n    events.append('called')\n{body}"
                    ))
                    .expect("fake to_mesh source has no interior NUL");
                    py.run(code.as_c_str(), Some(&globals), None)?;
                    let write = globals
                        .get_item("write")?
                        .ok_or_else(|| BlError::ValueError("fake write callable missing".into()))?;
                    bmesh
                        .obj
                        .as_ref()
                        .expect("live BMesh has Python object")
                        .bind(py)
                        .setattr("to_mesh", write)?;
                }

                let key = (
                    u64::MAX - 2,
                    i64::MAX,
                    match scenario.as_ref() {
                        "lookup" => usize::MAX - 10,
                        "failure" => usize::MAX - 11,
                        "success" => usize::MAX - 12,
                        other => panic!("unknown scenario {other}"),
                    },
                );
                let _reservation = EvaluatedMeshReservation::reserve(key.0, key.1, key.2)?;
                let result = bmesh.to_mesh(access, &mesh);
                let Err(still_reserved) = EvaluatedMeshReservation::reserve(key.0, key.1, key.2)
                else {
                    panic!("reservation unexpectedly became available");
                };
                match scenario.as_ref() {
                    "lookup" => {
                        assert!(
                            matches!(result, Err(BlError::PyError(_))),
                            "missing to_mesh callable must fail during lookup"
                        );
                        assert!(
                            matches!(
                                still_reserved,
                                BlError::ValueError(message)
                                    if message.contains("outstanding mesh temporary")
                            ),
                            "lookup failure must retain the evaluated mesh reservation"
                        );
                        assert_eq!(events.len()?, 0);
                    }
                    "failure" => {
                        assert!(
                            matches!(
                                result,
                                Err(BlError::PartialMutation {
                                    operation: "BMesh::to_mesh",
                                    completed_steps: 0,
                                    source,
                                }) if matches!(source.as_ref(), BlError::PyError(error)
                                    if error.to_string().contains("to_mesh failed after call"))
                            ),
                            "dispatched to_mesh failure must report partial mutation"
                        );
                        assert!(
                            matches!(
                                still_reserved,
                                BlError::ValueError(message)
                                    if message.contains("invalidated by a dependency-graph change")
                            ),
                            "to_mesh failure must invalidate the evaluated mesh reservation"
                        );
                        assert_eq!(events.extract::<Vec<String>>()?, ["called"]);
                    }
                    "success" => {
                        result?;
                        assert!(
                            matches!(
                                still_reserved,
                                BlError::ValueError(message)
                                    if message.contains("invalidated by a dependency-graph change")
                            ),
                            "successful to_mesh must invalidate the evaluated mesh reservation"
                        );
                        assert_eq!(events.extract::<Vec<String>>()?, ["called"]);
                    }
                    _ => unreachable!(),
                }
                Ok(())
            })
        })
        .expect("to_mesh phase child must initialize Python");
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "linear child-process scenario installs fake operators and checks each token phase"
    )]
    fn topology_invalidation_releases_cached_vertices_and_rejects_old_tokens() {
        const CHILD: &str = "BLR_BMESH_CACHE_INVALIDATION_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "bmesh::owned::tests::topology_invalidation_releases_cached_vertices_and_rejects_old_tokens",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let stats = install_fake_bmesh(py)?;
            let globals = PyDict::new(py);
            globals.set_item("stats", stats.clone())?;
            let code = CString::new(concat!(
                "import types\n",
                "def successful(_bmesh, **_kwargs):\n",
                "    stats['dropped_during_op'] = stats['vertex_dropped']\n",
                "    return None\n",
                "def failing(_bmesh, **_kwargs):\n",
                "    stats['dropped_during_op'] = stats['vertex_dropped']\n",
                "    raise RuntimeError('operator failure after dispatch')\n",
                "ops = types.SimpleNamespace(successful=successful, failing=failing)\n",
            ))
            .expect("fake operator source has no interior NUL");
            py.run(code.as_c_str(), Some(&globals), None)?;
            let ops = globals
                .get_item("ops")?
                .ok_or_else(|| BlError::ValueError("fake operators were not created".to_owned()))?;
            py.import("bmesh")?.setattr("ops", ops)?;

            let session = BlenderSession::from_attached(py)?;
            session.with_python(|access| -> Result<()> {
                let mut bmesh = BMesh::try_new(access)?;
                let token = bmesh.add_vert(access, [0.0; 3])?;
                let geom = bmesh.stamp(super::BmGeom {
                    verts: vec![bmesh.verts[0].clone_ref(py)],
                    ..Default::default()
                });
                let kwargs = PyDict::new(py);
                kwargs.set_item("verts", PyList::new(py, geom.verts_bound(py))?)?;

                bmesh.run_op_inplace(py, "successful", &geom, &kwargs)?;
                assert_eq!(stat(&stats, "dropped_during_op")?, 0);
                assert_eq!(bmesh.generation, 1);
                assert!(bmesh.verts.is_empty(), "successful dispatch must clear the cache");
                drop(kwargs);
                drop(geom);
                py.import("gc")?.call_method0("collect")?;
                assert_eq!(stat(&stats, "vertex_dropped")?, 1);

                let stale = bmesh.add_edge(access, token, token);
                assert!(
                    matches!(stale, Err(BlError::ValueError(ref message)) if message.contains("BmVert is stale")),
                    "old tokens must be rejected before Python access, got {stale:?}"
                );

                let failed_token = bmesh.add_vert(access, [1.0, 0.0, 0.0])?;
                let failed_geom = bmesh.stamp(super::BmGeom {
                    verts: vec![bmesh.verts[0].clone_ref(py)],
                    ..Default::default()
                });
                let failed_kwargs = PyDict::new(py);
                failed_kwargs.set_item(
                    "verts",
                    PyList::new(py, failed_geom.verts_bound(py))?,
                )?;
                let failure = bmesh
                    .run_op_inplace(py, "failing", &failed_geom, &failed_kwargs)
                    .expect_err("dispatched operator failure must be reported");
                assert!(matches!(
                    failure,
                    BlError::PartialMutation {
                        operation: "bmesh operator",
                        source,
                        ..
                    } if matches!(*source, BlError::PyError(_))
                ), "failed operator dispatch must report partial mutation");
                assert_eq!(stat(&stats, "dropped_during_op")?, 1);
                assert_eq!(bmesh.generation, 2);
                assert!(bmesh.verts.is_empty(), "failed dispatch must clear the cache");
                drop(failed_kwargs);
                drop(failed_geom);
                py.import("gc")?.call_method0("collect")?;
                assert_eq!(stat(&stats, "vertex_dropped")?, 2);

                let stale = bmesh.add_edge(access, failed_token, failed_token);
                assert!(
                    matches!(stale, Err(BlError::ValueError(ref message)) if message.contains("BmVert is stale")),
                    "tokens must remain stale after failed dispatch, got {stale:?}"
                );
                bmesh.close(access)?;
                drop(bmesh);
                assert_eq!(stat(&stats, "free")?, 1);

                let mut exhausted = BMesh::try_new(access)?;
                exhausted.generation = u64::MAX;
                let exhausted_token = exhausted.add_vert(access, [0.0; 3])?;
                let exhausted_geom = exhausted.stamp(super::BmGeom::default());
                exhausted.run_op_inplace(py, "successful", &exhausted_geom, &PyDict::new(py))?;
                assert!(exhausted.generation_exhausted, "generation overflow must mark the bmesh exhausted");
                let stale = exhausted.add_edge(access, exhausted_token, exhausted_token);
                assert!(
                    matches!(stale, Err(BlError::ValueError(ref message)) if message.contains("generation is exhausted")),
                    "generation exhaustion must reject tokens without wrapping, got {stale:?}"
                );
                let no_vertex = exhausted.add_vert(access, [2.0, 0.0, 0.0]);
                assert!(matches!(no_vertex, Err(BlError::ValueError(_))), "exhausted bmesh must reject new vertices");
                exhausted.close(access)?;
                drop(exhausted);
                assert_eq!(stat(&stats, "free")?, 2);
                Ok(())
            })
        })
        .expect("BMesh cache invalidation test child must complete");
    }
}
