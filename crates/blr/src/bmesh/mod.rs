//! Procedural mesh construction via Blender's `bmesh` module.
//!
//! Unlike every other `blr` ergonomics slice, `bmesh` is not a generated `blr_sys` newtype:
//! `bmesh` is a separate C Python module (`import bmesh`) with no RNA schema, so `pyo3_bindgen`
//! emits no bindings for it. This module is therefore hand-written over the dynamic Python API.
//!
//! [`BMesh`] is an RAII handle: `bmesh.new()` allocates C memory that must be released with
//! `free()`, which happens in [`Drop`]. Build geometry incrementally with [`BMesh::add_vert`],
//! [`BMesh::add_edge`] and [`BMesh::add_face`] (each vertex handed back as an opaque [`BmVert`]
//! token), then write it into an existing [`Mesh`] data-block with [`BMesh::to_mesh`].
use crate::{error::BlError, result::Result, runtime::SessionAccess, utils::thread_safety};
use blr_sys::bpy::types::Mesh;
use blr_sys::PyObjectBase;
use pyo3::{
    intern,
    prelude::*,
    types::{PyDict, PyList, PyModule},
};
use std::{
    any::Any,
    collections::HashSet,
    marker::PhantomData,
    panic::{catch_unwind, AssertUnwindSafe},
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
    thread::ThreadId,
};

/// Process-wide source of unique [`BMesh`] identities, so a [`BmGeom`] or [`BmVert`] captured from
/// one bmesh is rejected by operators run on another. Starts at 1 so the `owner_id: 0` default of an
/// unstamped [`BmGeom`] can never collide with a real bmesh identity.
static NEXT_BMESH_ID: AtomicU64 = AtomicU64::new(1);

/// Imports `bmesh`, bootstrapping `bpy` first.
///
/// In an embedded `bpy` build the auxiliary C modules (`bmesh`, `mathutils`, ...) are registered in
/// `sys.modules` only as a side effect of importing `bpy`; an `import bmesh` issued before the first
/// `import bpy` raises `ModuleNotFoundError`. Every `bmesh` entry point routes through here so the
/// API is call-order independent — e.g. `BMesh::new` works even as the very first Blender
/// interaction in a process, not only after some unrelated `bpy.data` access has imported `bpy`.
fn import_bmesh(py: Python<'_>) -> Result<Bound<'_, PyModule>> {
    py.import(intern!(py, "bpy"))?;
    Ok(py.import(intern!(py, "bmesh"))?)
}

mod ops;
pub use ops::{Affect, DeleteContext, NgonMethod, QuadMethod};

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
/// Freed automatically on drop. See the [module docs](self) for the lifecycle.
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
pub struct BMesh {
    /// The owner thread recorded by the [`SessionAccess`] which created this bmesh.
    owner_thread: ThreadId,
    /// The live object returned by `bmesh.new()`, or `None` after [`BMesh::close`].
    obj: Option<Py<PyAny>>,
    /// The `BMVert` Python handles created so far; a [`BmVert`] is an index into this vector.
    verts: Vec<Py<PyAny>>,
    /// Unique identity of this bmesh (see [`NEXT_BMESH_ID`]); stamped onto every [`BmGeom`] it
    /// produces so a snapshot cannot be used against a different bmesh.
    id: u64,
    /// Topology generation, bumped by every mutating operator. A [`BmGeom`] captured at an older
    /// generation is rejected, closing the use-after-free from reusing a snapshot across a
    /// destructive op.
    generation: u64,
    /// Makes the Blender-owned handle thread-affine despite `Py<T>` being `Send`/`Sync`.
    _not_send_sync: PhantomData<Rc<()>>,
}

impl BMesh {
    /// Creates a new, empty bmesh (`bmesh.new()`).
    pub fn new(access: SessionAccess<'_, '_>) -> Result<BMesh> {
        ensure_access_thread(access)?;
        let py = access.raw_python();
        let obj = import_bmesh(py)?.call_method0(intern!(py, "new"))?.unbind();
        Ok(BMesh {
            owner_thread: access.owner_thread(),
            obj: Some(obj),
            verts: Vec::new(),
            id: NEXT_BMESH_ID.fetch_add(1, Ordering::Relaxed),
            generation: 0,
            _not_send_sync: PhantomData,
        })
    }

    /// Adds a vertex at `co` and returns its handle (`bm.verts.new(co)`).
    pub fn add_vert(&mut self, access: SessionAccess<'_, '_>, co: [f64; 3]) -> Result<BmVert> {
        let py = self.checked_python(access)?;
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
    /// is needed for basic construction.
    pub fn to_mesh(&self, access: SessionAccess<'_, '_>, mesh: &Mesh) -> Result<()> {
        let py = self.checked_python(access)?;
        self.live_object(py)?
            .call_method1(intern!(py, "to_mesh"), (mesh.bind(py),))?;
        Ok(())
    }

    /// Creates a bmesh populated from an existing mesh data-block, ready for editing
    /// (`bmesh.new(); bm.from_mesh(mesh)`).
    ///
    /// Geometry loaded this way is reached through the [`BmGeom`] selectors
    /// ([`BMesh::all_faces`] etc.), not through [`BmVert`] (which is only for `add_vert`).
    pub fn from_mesh(access: SessionAccess<'_, '_>, mesh: &Mesh) -> Result<BMesh> {
        ensure_access_thread(access)?;
        let py = access.raw_python();
        let obj = import_bmesh(py)?.call_method0(intern!(py, "new"))?;
        obj.call_method1(intern!(py, "from_mesh"), (mesh.bind(py),))?;
        Ok(BMesh {
            owner_thread: access.owner_thread(),
            obj: Some(obj.unbind()),
            verts: Vec::new(),
            id: NEXT_BMESH_ID.fetch_add(1, Ordering::Relaxed),
            generation: 0,
            _not_send_sync: PhantomData,
        })
    }

    /// Frees the live bmesh object using an owner-checked session access.
    ///
    /// The operation is idempotent: calling `close` after the first successful or failed free
    /// returns `Ok(())`. The handle is marked closed before Python's `free()` call, so a cleanup
    /// error cannot leave a resource which safe Rust might try to use again. A wrong owner thread,
    /// a session access for a different owner, or a Python free failure is returned as a
    /// [`BlError`].
    pub fn close(&mut self, access: SessionAccess<'_, '_>) -> Result<()> {
        if self.obj.is_none() {
            return Ok(());
        }

        let py = self.checked_python(access)?;
        let Some(obj) = self.obj.take() else {
            return Ok(());
        };

        let result = catch_unwind(AssertUnwindSafe(|| -> PyResult<()> {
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

impl BmGeom {
    /// A subset containing only this set's vertices (chainable into an operator).
    pub fn verts(&self, access: SessionAccess<'_, '_>) -> BmGeom {
        let py = access.raw_python();
        BmGeom {
            verts: self.verts.iter().map(|h| h.clone_ref(py)).collect(),
            edges: Vec::new(),
            faces: Vec::new(),
            owner_id: self.owner_id,
            generation: self.generation,
            _not_send_sync: PhantomData,
        }
    }

    /// A subset containing only this set's edges.
    pub fn edges(&self, access: SessionAccess<'_, '_>) -> BmGeom {
        let py = access.raw_python();
        BmGeom {
            verts: Vec::new(),
            edges: self.edges.iter().map(|h| h.clone_ref(py)).collect(),
            faces: Vec::new(),
            owner_id: self.owner_id,
            generation: self.generation,
            _not_send_sync: PhantomData,
        }
    }

    /// A subset containing only this set's faces.
    pub fn faces(&self, access: SessionAccess<'_, '_>) -> BmGeom {
        let py = access.raw_python();
        BmGeom {
            verts: Vec::new(),
            edges: Vec::new(),
            faces: self.faces.iter().map(|h| h.clone_ref(py)).collect(),
            owner_id: self.owner_id,
            generation: self.generation,
            _not_send_sync: PhantomData,
        }
    }

    /// Element counts as `(n_verts, n_edges, n_faces)`.
    pub fn counts(&self) -> (usize, usize, usize) {
        (self.verts.len(), self.edges.len(), self.faces.len())
    }

    /// True when the set holds no elements of any kind.
    pub fn is_empty(&self) -> bool {
        self.verts.is_empty() && self.edges.is_empty() && self.faces.is_empty()
    }

    /// This set's vertices as bound handles, for building a `bmesh.ops` argument list.
    fn verts_bound<'py>(&self, py: Python<'py>) -> Vec<Bound<'py, PyAny>> {
        self.verts.iter().map(|h| h.bind(py).clone()).collect()
    }

    /// This set's edges as bound handles.
    fn edges_bound<'py>(&self, py: Python<'py>) -> Vec<Bound<'py, PyAny>> {
        self.edges.iter().map(|h| h.bind(py).clone()).collect()
    }

    /// This set's faces as bound handles.
    fn faces_bound<'py>(&self, py: Python<'py>) -> Vec<Bound<'py, PyAny>> {
        self.faces.iter().map(|h| h.bind(py).clone()).collect()
    }

    /// Every element across all kinds as bound handles (verts, then edges, then faces).
    fn all<'py>(&self, py: Python<'py>) -> Vec<Bound<'py, PyAny>> {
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
    fn snapshot(&self, py: Python, coll: &str) -> Result<Vec<Py<PyAny>>> {
        let collection = self.live_object(py)?.getattr(coll)?;
        let mut out = Vec::new();
        for elem in collection.try_iter()? {
            out.push(elem?.unbind());
        }
        Ok(out)
    }

    /// All vertices currently in the bmesh, as a [`BmGeom`] (`list(bm.verts)`).
    pub fn all_verts(&self, access: SessionAccess<'_, '_>) -> Result<BmGeom> {
        let py = self.checked_python(access)?;
        Ok(self.stamp(BmGeom {
            verts: self.snapshot(py, "verts")?,
            ..Default::default()
        }))
    }

    /// All edges currently in the bmesh, as a [`BmGeom`] (`list(bm.edges)`).
    pub fn all_edges(&self, access: SessionAccess<'_, '_>) -> Result<BmGeom> {
        let py = self.checked_python(access)?;
        Ok(self.stamp(BmGeom {
            edges: self.snapshot(py, "edges")?,
            ..Default::default()
        }))
    }

    /// All faces currently in the bmesh, as a [`BmGeom`] (`list(bm.faces)`).
    pub fn all_faces(&self, access: SessionAccess<'_, '_>) -> Result<BmGeom> {
        let py = self.checked_python(access)?;
        Ok(self.stamp(BmGeom {
            faces: self.snapshot(py, "faces")?,
            ..Default::default()
        }))
    }

    /// Calls a geometry-returning `bmesh.ops` operator and normalizes its result dict into one
    /// [`BmGeom`]. The bmesh is passed as the first positional arg; `kwargs` carries the rest.
    fn run_op_returning(
        &mut self,
        py: Python,
        name: &str,
        geom: &BmGeom,
        kwargs: &Bound<PyDict>,
    ) -> Result<BmGeom> {
        let (input_verts, input_edges, input_faces) = geom.counts();
        let span = tracing::debug_span!(
            "blr.bmesh.operator",
            bmesh_operator = name,
            returns_geometry = true,
            keyword_count = kwargs.len(),
            input_verts,
            input_edges,
            input_faces,
            generation = self.generation,
        );
        let _entered = span.enter();
        let result: Result<BmGeom> = (|| {
            self.check_geom(geom)?;
            // Invalidate BEFORE running the operator, not after: a bmesh op can free C elements and then
            // raise, which would otherwise leave snapshots captured before this call wrongly "current"
            // (a use-after-free on next use). Bumping the generation first rejects them regardless of how
            // the operator exits. `stamp` below re-stamps the RESULT at the new generation, so the
            // returned geometry stays immediately usable.
            self.invalidate_geom();
            let ops = import_bmesh(py)?.getattr(intern!(py, "ops"))?;
            let result = ops.call_method(name, (self.live_object(py)?,), Some(kwargs))?;
            let dict = result.cast_into::<PyDict>().map_err(|e| {
                BlError::TypeError(format!("bmesh.ops.{name} did not return a dict: {e}"))
            })?;
            let mut all: Vec<Bound<PyAny>> = Vec::new();
            for (_key, value) in dict.iter() {
                // Harvest only list-valued entries. Some ops (e.g. triangulate) also return dict-valued
                // metadata (face_map / face_map_double) whose iteration would yield spurious "result"
                // elements; those are not geometry, so skip any non-list value.
                if value.is_instance_of::<PyList>() {
                    for elem in value.try_iter()? {
                        all.push(elem?);
                    }
                }
            }
            let result = partition(py, all)?;
            Ok(self.stamp(result))
        })();

        match &result {
            Ok(output) => {
                let (output_verts, output_edges, output_faces) = output.counts();
                // Distinct from the in-place "bmesh operator completed": the tracing contract
                // requires one field shape per event message, and only this variant reports
                // output geometry counts.
                tracing::debug!(
                    output_verts,
                    output_edges,
                    output_faces,
                    "bmesh operator returned geometry"
                );
            }
            Err(error) => tracing::warn!(error = %error, "bmesh operator failed"),
        }
        result
    }

    /// Calls an in-place `bmesh.ops` operator (one that returns no geometry, e.g. translate/delete).
    fn run_op_inplace(
        &mut self,
        py: Python,
        name: &str,
        geom: &BmGeom,
        kwargs: &Bound<PyDict>,
    ) -> Result<()> {
        let (input_verts, input_edges, input_faces) = geom.counts();
        let span = tracing::debug_span!(
            "blr.bmesh.operator",
            bmesh_operator = name,
            returns_geometry = false,
            keyword_count = kwargs.len(),
            input_verts,
            input_edges,
            input_faces,
            generation = self.generation,
        );
        let _entered = span.enter();
        let result: Result<()> = (|| {
            self.check_geom(geom)?;
            // See `run_op_returning`: invalidate before the call so a free-then-raise op cannot leave a
            // snapshot captured before it looking current.
            self.invalidate_geom();
            let ops = import_bmesh(py)?.getattr(intern!(py, "ops"))?;
            ops.call_method(name, (self.live_object(py)?,), Some(kwargs))?;
            Ok(())
        })();

        match &result {
            Ok(()) => tracing::debug!("bmesh operator completed"),
            Err(error) => tracing::warn!(error = %error, "bmesh operator failed"),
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
        if geom.generation != self.generation {
            return Err(BlError::ValueError(
                "BmGeom is stale: a bmesh operator ran after it was captured; \
                 re-snapshot (e.g. `all_faces`) or use the geometry the operator returned"
                    .to_string(),
            ));
        }
        Ok(())
    }

    /// Records that a mutating operator ran, invalidating every previously captured [`BmGeom`] and
    /// [`BmVert`].
    fn invalidate_geom(&mut self) {
        self.generation += 1;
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
    fn checked_python<'py>(&self, access: SessionAccess<'_, 'py>) -> Result<Python<'py>> {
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
        Ok(access.raw_python())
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
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let current_thread = std::thread::current().id();
            if current_thread != self.owner_thread {
                if self.obj.is_some() {
                    tracing::warn!(
                        resource = "bmesh",
                        operation = "free",
                        bmesh_id = self.id,
                        generation = self.generation,
                        current_thread = ?current_thread,
                        owner_thread = ?self.owner_thread,
                        "bmesh cleanup skipped on the wrong thread",
                    );
                }
                return;
            }

            if self.obj.is_none() {
                return;
            }

            let Some(obj) = self.obj.take() else {
                return;
            };

            let result = catch_unwind(AssertUnwindSafe(|| {
                Python::try_attach(|py| -> PyResult<()> {
                    obj.bind(py).call_method0(intern!(py, "free"))?;
                    Ok(())
                })
            }));

            match result {
                Ok(Some(Ok(()))) => {}
                Ok(Some(Err(error))) => tracing::warn!(
                    resource = "bmesh",
                    operation = "free",
                    bmesh_id = self.id,
                    generation = self.generation,
                    error = %error,
                    "bmesh cleanup failed; error ignored",
                ),
                Ok(None) => tracing::warn!(
                    resource = "bmesh",
                    operation = "free",
                    bmesh_id = self.id,
                    generation = self.generation,
                    "bmesh cleanup skipped because Python was unavailable",
                ),
                Err(payload) => tracing::warn!(
                    resource = "bmesh",
                    operation = "free",
                    bmesh_id = self.id,
                    generation = self.generation,
                    panic = %panic_payload_message(payload.as_ref()),
                    "bmesh cleanup panicked; error ignored",
                ),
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
