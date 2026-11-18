//! Borrowed access to a [`BMesh`] inside [`BMesh::with`].

use super::{
    Affect, BMesh, BmGeom, BmVert, BoundaryTear, DeleteContext, FaceSplit, LeftoverVerts,
    NgonMethod, QuadMethod, SpinCopy,
};
use crate::result::Result;
use crate::runtime::SessionAccess;
use std::ops::Deref;

/// Borrowed editing access passed to [`BMesh::with`].
///
/// The view exposes the owner immutably and forwards its mutating methods. It does not expose a
/// mutable reference to the owning [`BMesh`], so the owner cannot be replaced, extracted, or
/// returned from the callback before `BMesh::with` attempts cleanup.
#[derive(Debug)]
pub struct BMeshScope<'owner> {
    bmesh: &'owner mut BMesh,
}

impl<'owner> BMeshScope<'owner> {
    pub(crate) fn new(bmesh: &'owner mut BMesh) -> Self {
        Self { bmesh }
    }

    /// Adds a vertex at `co` and returns its handle (`bm.verts.new(co)`).
    ///
    /// # Errors
    ///
    /// Returns `BlError::ValueError` when `access` or the current thread is not this bmesh's owner,
    /// the bmesh is closed, the topology generation is exhausted, or `co` is not finite and
    /// representable as a Blender float. A Python error from `bm.verts.new` is returned as
    /// `BlError::PyError`.
    pub fn add_vert(&mut self, access: SessionAccess<'_, '_>, co: [f64; 3]) -> Result<BmVert> {
        self.bmesh.add_vert(access, co)
    }

    /// Adds an edge between two vertices (`bm.edges.new((a, b))`).
    ///
    /// # Errors
    ///
    /// Returns `BlError::ValueError` when `access` or the current thread is not this bmesh's owner,
    /// the bmesh is closed, or `a` or `b` is foreign, stale, or out of range. A Python error from
    /// `bm.edges.new`, such as for an existing edge, is returned as `BlError::PyError`.
    pub fn add_edge(&mut self, access: SessionAccess<'_, '_>, a: BmVert, b: BmVert) -> Result<()> {
        self.bmesh.add_edge(access, a, b)
    }

    /// Adds a face from three or more vertices (`bm.faces.new((v, ...))`).
    ///
    /// # Errors
    ///
    /// Returns `BlError::ValueError` when `access` or the current thread is not this bmesh's owner,
    /// the bmesh is closed, or any vertex token is foreign, stale, or out of range. A Python error
    /// from `bm.faces.new`, such as for too few vertices or an existing face, is returned as
    /// `BlError::PyError`.
    pub fn add_face(&mut self, access: SessionAccess<'_, '_>, verts: &[BmVert]) -> Result<()> {
        self.bmesh.add_face(access, verts)
    }

    /// Frees the live bmesh object. Repeated calls are idempotent.
    ///
    /// # Errors
    ///
    /// While the bmesh is live, returns `BlError::ValueError` when `access` or the current thread
    /// is not its owner. A Python `free()` failure is returned as `BlError::PyError` and a panic
    /// inside it as `BlError::DependencyError`. Calls after the first close return `Ok(())`.
    pub fn close(&mut self, access: SessionAccess<'_, '_>) -> Result<()> {
        self.bmesh.close(access)
    }

    /// Extrudes faces in `geom`, returning the created geometry.
    ///
    /// # Errors
    ///
    /// Returns `BlError::ValueError` when `access` or the current thread is not this bmesh's owner,
    /// the bmesh is closed, or `geom` belongs to a different bmesh or is stale. A failed
    /// `bmesh.ops` lookup is returned as `BlError::PyError`; once the operator is dispatched, a
    /// Python failure or a malformed result is returned as `BlError::PartialMutation`.
    pub fn extrude_faces(
        &mut self,
        access: SessionAccess<'_, '_>,
        geom: &BmGeom,
    ) -> Result<BmGeom> {
        self.bmesh.extrude_faces(access, geom)
    }

    /// Subdivides edges in `geom` with `cuts` cuts per edge.
    ///
    /// # Errors
    ///
    /// Returns `BlError::ValueError` when `access` or the current thread is not this bmesh's owner,
    /// the bmesh is closed, or `geom` belongs to a different bmesh or is stale. A failed
    /// `bmesh.ops` lookup is returned as `BlError::PyError`; once the operator is dispatched, a
    /// Python failure or a malformed result is returned as `BlError::PartialMutation`.
    pub fn subdivide_edges(
        &mut self,
        access: SessionAccess<'_, '_>,
        geom: &BmGeom,
        cuts: i32,
    ) -> Result<BmGeom> {
        self.bmesh.subdivide_edges(access, geom, cuts)
    }

    /// Bevels the elements in `geom` according to `affect`.
    ///
    /// # Errors
    ///
    /// Returns `BlError::ValueError` when `access` or the current thread is not this bmesh's owner,
    /// the bmesh is closed, `geom` belongs to a different bmesh or is stale, or `offset` is not
    /// finite and representable as a Blender float. A failed `bmesh.ops` lookup is returned as
    /// `BlError::PyError`; once the operator is dispatched, a Python failure or a malformed result
    /// is returned as `BlError::PartialMutation`.
    pub fn bevel(
        &mut self,
        access: SessionAccess<'_, '_>,
        geom: &BmGeom,
        offset: f64,
        segments: i32,
        affect: Affect,
    ) -> Result<BmGeom> {
        self.bmesh.bevel(access, geom, offset, segments, affect)
    }

    /// Insets the faces in `geom` as one region.
    ///
    /// # Errors
    ///
    /// Returns `BlError::ValueError` when `access` or the current thread is not this bmesh's owner,
    /// the bmesh is closed, `geom` belongs to a different bmesh or is stale, or `thickness` or
    /// `depth` is not finite and representable as a Blender float. A failed `bmesh.ops` lookup is
    /// returned as `BlError::PyError`; once the operator is dispatched, a Python failure or a
    /// malformed result is returned as `BlError::PartialMutation`.
    pub fn inset_faces(
        &mut self,
        access: SessionAccess<'_, '_>,
        geom: &BmGeom,
        thickness: f64,
        depth: f64,
    ) -> Result<BmGeom> {
        self.bmesh.inset_faces(access, geom, thickness, depth)
    }

    /// Translates the vertices in `geom` by `vec`.
    ///
    /// # Errors
    ///
    /// Returns `BlError::ValueError` when `access` or the current thread is not this bmesh's owner,
    /// the bmesh is closed, `geom` belongs to a different bmesh or is stale, or `vec` is not finite
    /// and representable as a Blender float. A failed `bmesh.ops` lookup is returned as
    /// `BlError::PyError`; once the operator is dispatched, a Python failure is returned as
    /// `BlError::PartialMutation`.
    pub fn translate(
        &mut self,
        access: SessionAccess<'_, '_>,
        vec: [f64; 3],
        geom: &BmGeom,
    ) -> Result<()> {
        self.bmesh.translate(access, vec, geom)
    }

    /// Deletes every element in `geom` under `context`.
    ///
    /// # Errors
    ///
    /// Returns `BlError::ValueError` when `access` or the current thread is not this bmesh's owner,
    /// the bmesh is closed, or `geom` belongs to a different bmesh or is stale. A failed
    /// `bmesh.ops` lookup is returned as `BlError::PyError`; once the operator is dispatched, a
    /// Python failure is returned as `BlError::PartialMutation`.
    pub fn delete(
        &mut self,
        access: SessionAccess<'_, '_>,
        geom: &BmGeom,
        context: DeleteContext,
    ) -> Result<()> {
        self.bmesh.delete(access, geom, context)
    }

    /// Dissolves the faces in `geom` into a smaller region. See
    /// [`BMesh::dissolve_faces`] for the meaning of `use_verts`.
    ///
    /// # Errors
    ///
    /// Returns `BlError::ValueError` when `access` or the current thread is not this bmesh's owner,
    /// the bmesh is closed, or `geom` belongs to a different bmesh or is stale. A failed
    /// `bmesh.ops` lookup is returned as `BlError::PyError`; once the operator is dispatched, a
    /// Python failure or a malformed result is returned as `BlError::PartialMutation`.
    pub fn dissolve_faces(
        &mut self,
        access: SessionAccess<'_, '_>,
        geom: &BmGeom,
        use_verts: LeftoverVerts,
    ) -> Result<BmGeom> {
        self.bmesh.dissolve_faces(access, geom, use_verts)
    }

    /// Dissolves the edges in `geom`. See [`BMesh::dissolve_edges`] for the meanings of
    /// `use_verts` and `use_face_split`.
    ///
    /// # Errors
    ///
    /// Returns `BlError::ValueError` when `access` or the current thread is not this bmesh's owner,
    /// the bmesh is closed, or `geom` belongs to a different bmesh or is stale. A failed
    /// `bmesh.ops` lookup is returned as `BlError::PyError`; once the operator is dispatched, a
    /// Python failure or a malformed result is returned as `BlError::PartialMutation`.
    pub fn dissolve_edges(
        &mut self,
        access: SessionAccess<'_, '_>,
        geom: &BmGeom,
        use_verts: LeftoverVerts,
        use_face_split: FaceSplit,
    ) -> Result<BmGeom> {
        self.bmesh
            .dissolve_edges(access, geom, use_verts, use_face_split)
    }

    /// Dissolves the vertices in `geom`. See [`BMesh::dissolve_verts`] for the meanings of
    /// `use_face_split` and `use_boundary_tear`.
    ///
    /// # Errors
    ///
    /// Returns `BlError::ValueError` when `access` or the current thread is not this bmesh's owner,
    /// the bmesh is closed, or `geom` belongs to a different bmesh or is stale. A failed
    /// `bmesh.ops` lookup is returned as `BlError::PyError`; once the operator is dispatched, a
    /// Python failure is returned as `BlError::PartialMutation`.
    pub fn dissolve_verts(
        &mut self,
        access: SessionAccess<'_, '_>,
        geom: &BmGeom,
        use_face_split: FaceSplit,
        use_boundary_tear: BoundaryTear,
    ) -> Result<()> {
        self.bmesh
            .dissolve_verts(access, geom, use_face_split, use_boundary_tear)
    }

    /// Triangulates the faces in `geom`.
    ///
    /// # Errors
    ///
    /// Returns `BlError::ValueError` when `access` or the current thread is not this bmesh's owner,
    /// the bmesh is closed, or `geom` belongs to a different bmesh or is stale. A failed
    /// `bmesh.ops` lookup is returned as `BlError::PyError`; once the operator is dispatched, a
    /// Python failure or a malformed result is returned as `BlError::PartialMutation`.
    pub fn triangulate(
        &mut self,
        access: SessionAccess<'_, '_>,
        geom: &BmGeom,
        quad_method: QuadMethod,
        ngon_method: NgonMethod,
    ) -> Result<BmGeom> {
        self.bmesh
            .triangulate(access, geom, quad_method, ngon_method)
    }

    /// Recalculates outward-consistent normals for faces in `geom`.
    ///
    /// # Errors
    ///
    /// Returns `BlError::ValueError` when `access` or the current thread is not this bmesh's owner,
    /// the bmesh is closed, or `geom` belongs to a different bmesh or is stale. A failed
    /// `bmesh.ops` lookup is returned as `BlError::PyError`; once the operator is dispatched, a
    /// Python failure is returned as `BlError::PartialMutation`.
    pub fn recalc_face_normals(
        &mut self,
        access: SessionAccess<'_, '_>,
        geom: &BmGeom,
    ) -> Result<()> {
        self.bmesh.recalc_face_normals(access, geom)
    }

    /// Merges vertices in `geom` that are closer together than `dist`.
    ///
    /// # Errors
    ///
    /// Returns `BlError::ValueError` when `access` or the current thread is not this bmesh's owner,
    /// the bmesh is closed, `geom` belongs to a different bmesh or is stale, or `dist` is not
    /// finite and representable as a Blender float. A failed `bmesh.ops` lookup is returned as
    /// `BlError::PyError`; once the operator is dispatched, a Python failure is returned as
    /// `BlError::PartialMutation`.
    pub fn remove_doubles(
        &mut self,
        access: SessionAccess<'_, '_>,
        geom: &BmGeom,
        dist: f64,
    ) -> Result<()> {
        self.bmesh.remove_doubles(access, geom, dist)
    }

    /// Connects the vertices in `geom`, returning the created edges.
    ///
    /// # Errors
    ///
    /// Returns `BlError::ValueError` when `access` or the current thread is not this bmesh's owner,
    /// the bmesh is closed, or `geom` belongs to a different bmesh or is stale. A failed
    /// `bmesh.ops` lookup is returned as `BlError::PyError`; once the operator is dispatched, a
    /// Python failure or a malformed result is returned as `BlError::PartialMutation`.
    pub fn connect_verts(
        &mut self,
        access: SessionAccess<'_, '_>,
        geom: &BmGeom,
    ) -> Result<BmGeom> {
        self.bmesh.connect_verts(access, geom)
    }

    /// Bridges edge loops in `geom`, returning the created faces and edges.
    ///
    /// # Errors
    ///
    /// Returns `BlError::ValueError` when `access` or the current thread is not this bmesh's owner,
    /// the bmesh is closed, or `geom` belongs to a different bmesh or is stale. A failed
    /// `bmesh.ops` lookup is returned as `BlError::PyError`; once the operator is dispatched, a
    /// Python failure or a malformed result is returned as `BlError::PartialMutation`.
    pub fn bridge_loops(&mut self, access: SessionAccess<'_, '_>, geom: &BmGeom) -> Result<BmGeom> {
        self.bmesh.bridge_loops(access, geom)
    }

    /// Spins geometry around `center`/`axis` by `angle` radians over `steps` steps.
    ///
    /// # Errors
    ///
    /// Returns `BlError::ValueError` when `access` or the current thread is not this bmesh's owner,
    /// the bmesh is closed, `geom` belongs to a different bmesh or is stale, or `center`, `axis`,
    /// or `angle` is not finite and representable as a Blender float. A failed `bmesh.ops` lookup
    /// is returned as `BlError::PyError`; once the operator is dispatched, a Python failure or a
    /// malformed result is returned as `BlError::PartialMutation`.
    #[expect(
        clippy::too_many_arguments,
        reason = "flat parameters mirror `bmesh.ops.spin`'s six real inputs"
    )]
    pub fn spin(
        &mut self,
        access: SessionAccess<'_, '_>,
        geom: &BmGeom,
        center: [f64; 3],
        axis: [f64; 3],
        angle: f64,
        steps: i32,
        use_duplicate: SpinCopy,
    ) -> Result<BmGeom> {
        self.bmesh
            .spin(access, geom, center, axis, angle, steps, use_duplicate)
    }
}

impl Deref for BMeshScope<'_> {
    type Target = BMesh;

    fn deref(&self) -> &Self::Target {
        self.bmesh
    }
}
