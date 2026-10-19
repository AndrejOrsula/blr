//! bmesh editing operators over `bmesh.ops`.
//!
//! These are `impl BMesh` methods kept separate from the core handle/`BmGeom` machinery in the
//! parent module. As a child module, `ops` can call the parent's module-private helpers
//! (`run_op_returning`, `run_op_inplace`) and touch `BmGeom`'s private accessors.
//! Floating-point operator arguments are checked for finiteness and Blender `f32` representability
//! before kwargs are built or geometry generations are invalidated; Blender remains responsible
//! for each operator's own range and geometric semantics.
use super::{BMesh, BmGeom};
use crate::{error::BlError, result::Result, runtime::SessionAccess};
use pyo3::{
    intern,
    types::{PyDict, PyDictMethods},
};

#[expect(
    clippy::cast_possible_truncation,
    reason = "the f32 narrowing is the representability probe: out-of-range values become \
              infinite and are rejected"
)]
fn validate_blender_float(value: f64, name: &str) -> Result<()> {
    if !value.is_finite() || !(value as f32).is_finite() {
        return Err(BlError::ValueError(format!(
            "{name} must be finite and representable as a Blender float"
        )));
    }
    Ok(())
}

pub(super) fn validate_blender_vector(value: [f64; 3], name: &str) -> Result<()> {
    for component in value {
        validate_blender_float(component, name)?;
    }
    Ok(())
}

/// Which elements [`BMesh::bevel`] operates on (`bmesh.ops.bevel(affect=…)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Affect {
    /// Bevel edges.
    Edges,
    /// Bevel vertices.
    Vertices,
}

impl Affect {
    fn as_str(self) -> &'static str {
        match self {
            Affect::Edges => "EDGES",
            Affect::Vertices => "VERTICES",
        }
    }
}

/// The removal mode for [`BMesh::delete`] (`bmesh.ops.delete(context=…)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteContext {
    /// Delete vertices and any connected edges and faces.
    Verts,
    /// Delete edges; connected faces are also removed.
    Edges,
    /// Delete faces, plus any edges and vertices left unused by their removal
    /// (contrast [`DeleteContext::FacesOnly`], which keeps all edges and vertices).
    Faces,
    /// Delete edges and all connected faces.
    EdgesFaces,
    /// Delete faces only; edges and vertices remain.
    FacesOnly,
    /// Delete faces but keep boundary edges.
    FacesKeepBoundary,
    /// Delete only tagged elements.
    TaggedOnly,
}

impl DeleteContext {
    fn as_str(self) -> &'static str {
        match self {
            DeleteContext::Verts => "VERTS",
            DeleteContext::Edges => "EDGES",
            DeleteContext::Faces => "FACES",
            DeleteContext::EdgesFaces => "EDGES_FACES",
            DeleteContext::FacesOnly => "FACES_ONLY",
            DeleteContext::FacesKeepBoundary => "FACES_KEEP_BOUNDARY",
            DeleteContext::TaggedOnly => "TAGGED_ONLY",
        }
    }
}

/// The quad-splitting method for [`BMesh::triangulate`] (`triangulate(quad_method=…)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuadMethod {
    /// Shortest-diagonal split for best visual quality.
    Beauty,
    /// Split each quad along its first diagonal (fixed direction).
    Fixed,
    /// Split each quad along its second diagonal (alternating).
    Alternate,
    /// Split along the shortest edge of each quad.
    ShortEdge,
    /// Split along the longest edge of each quad.
    LongEdge,
}

impl QuadMethod {
    fn as_str(self) -> &'static str {
        match self {
            QuadMethod::Beauty => "BEAUTY",
            QuadMethod::Fixed => "FIXED",
            QuadMethod::Alternate => "ALTERNATE",
            QuadMethod::ShortEdge => "SHORT_EDGE",
            QuadMethod::LongEdge => "LONG_EDGE",
        }
    }
}

/// The ngon-splitting method for [`BMesh::triangulate`] (`triangulate(ngon_method=…)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NgonMethod {
    /// Fan-split triangulation tuned for visual quality.
    Beauty,
    /// Ear-clipping triangulation.
    EarClip,
}

impl NgonMethod {
    fn as_str(self) -> &'static str {
        match self {
            NgonMethod::Beauty => "BEAUTY",
            NgonMethod::EarClip => "EAR_CLIP",
        }
    }
}

impl BMesh {
    /// Extrudes the faces in `geom` (`extrude_face_region(geom=geom.faces)`), returning the created
    /// geometry (new faces, edges, verts). Non-face elements in `geom` are ignored.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `access` does not match this bmesh's session and owner
    /// thread, the bmesh is closed, or `geom` belongs to another bmesh or is stale. Python errors
    /// from resolving `bmesh.ops.extrude_face_region` are propagated; once the operator has been
    /// invoked, any failure (including a result that is not a dict) is wrapped in
    /// [`BlError::PartialMutation`] because the mesh may already have changed.
    pub fn extrude_faces(
        &mut self,
        access: SessionAccess<'_, '_>,
        geom: &BmGeom,
    ) -> Result<BmGeom> {
        let py = self.checked_python(access)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "geom"), geom.faces_bound(py))?;
        self.run_op_returning(py, "extrude_face_region", geom, &kwargs)
    }

    /// Subdivides the edges in `geom` with `cuts` cuts per edge
    /// (`subdivide_edges(edges=geom.edges, cuts=cuts, use_grid_fill=True)`), returning the affected
    /// geometry. Non-edge elements in `geom` are ignored.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `access` does not match this bmesh's session and owner
    /// thread, the bmesh is closed, or `geom` belongs to another bmesh or is stale. Python errors
    /// from resolving `bmesh.ops.subdivide_edges` are propagated; once the operator has been
    /// invoked, any failure (including a result that is not a dict) is wrapped in
    /// [`BlError::PartialMutation`] because the mesh may already have changed.
    pub fn subdivide_edges(
        &mut self,
        access: SessionAccess<'_, '_>,
        geom: &BmGeom,
        cuts: i32,
    ) -> Result<BmGeom> {
        let py = self.checked_python(access)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "edges"), geom.edges_bound(py))?;
        kwargs.set_item(intern!(py, "cuts"), cuts)?;
        kwargs.set_item(intern!(py, "use_grid_fill"), true)?;
        self.run_op_returning(py, "subdivide_edges", geom, &kwargs)
    }

    /// Bevels the elements in `geom` — its edges or its verts per `affect`
    /// (`bevel(geom=…, offset=offset, segments=segments, affect=…)`), returning the created
    /// geometry.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `offset` is not finite or not representable as a Blender
    /// float, `access` does not match this bmesh's session and owner thread, the bmesh is closed,
    /// or `geom` belongs to another bmesh or is stale. Python errors from resolving
    /// `bmesh.ops.bevel` are propagated; once the operator has been invoked, any failure (including
    /// a result that is not a dict) is wrapped in [`BlError::PartialMutation`] because the mesh may
    /// already have changed.
    pub fn bevel(
        &mut self,
        access: SessionAccess<'_, '_>,
        geom: &BmGeom,
        offset: f64,
        segments: i32,
        affect: Affect,
    ) -> Result<BmGeom> {
        validate_blender_float(offset, "bevel offset")?;
        let py = self.checked_python(access)?;
        let elems = match affect {
            Affect::Edges => geom.edges_bound(py),
            Affect::Vertices => geom.verts_bound(py),
        };
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "geom"), elems)?;
        kwargs.set_item(intern!(py, "offset"), offset)?;
        kwargs.set_item(intern!(py, "segments"), segments)?;
        kwargs.set_item(intern!(py, "affect"), affect.as_str())?;
        self.run_op_returning(py, "bevel", geom, &kwargs)
    }

    /// Insets the faces in `geom` as one region
    /// (`inset_region(faces=geom.faces, thickness=thickness, depth=depth)`), returning the created
    /// faces. Non-face elements in `geom` are ignored. Insetting a region with no boundary (e.g.
    /// every face of a closed mesh) creates no geometry and returns an empty [`BmGeom`] — check
    /// [`BmGeom::is_empty`].
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `thickness` or `depth` is not finite or not representable
    /// as a Blender float, `access` does not match this bmesh's session and owner thread, the bmesh
    /// is closed, or `geom` belongs to another bmesh or is stale. Python errors from resolving
    /// `bmesh.ops.inset_region` are propagated; once the operator has been invoked, any failure
    /// (including a result that is not a dict) is wrapped in [`BlError::PartialMutation`] because
    /// the mesh may already have changed.
    pub fn inset_faces(
        &mut self,
        access: SessionAccess<'_, '_>,
        geom: &BmGeom,
        thickness: f64,
        depth: f64,
    ) -> Result<BmGeom> {
        validate_blender_float(thickness, "inset thickness")?;
        validate_blender_float(depth, "inset depth")?;
        let py = self.checked_python(access)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "faces"), geom.faces_bound(py))?;
        kwargs.set_item(intern!(py, "thickness"), thickness)?;
        kwargs.set_item(intern!(py, "depth"), depth)?;
        self.run_op_returning(py, "inset_region", geom, &kwargs)
    }

    /// Translates the vertices in `geom` by `vec` (`translate(vec=vec, verts=geom.verts)`).
    /// In-place; non-vertex elements in `geom` are ignored.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if a component of `vec` is not finite or not representable
    /// as a Blender float, `access` does not match this bmesh's session and owner thread, the bmesh
    /// is closed, or `geom` belongs to another bmesh or is stale. Python errors from resolving
    /// `bmesh.ops.translate` are propagated; once the operator has been invoked, its failure is
    /// wrapped in [`BlError::PartialMutation`] because the mesh may already have changed.
    pub fn translate(
        &mut self,
        access: SessionAccess<'_, '_>,
        vec: [f64; 3],
        geom: &BmGeom,
    ) -> Result<()> {
        validate_blender_vector(vec, "translate vector")?;
        let py = self.checked_python(access)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "vec"), vec)?;
        kwargs.set_item(intern!(py, "verts"), geom.verts_bound(py))?;
        self.run_op_inplace(py, "translate", geom, &kwargs)
    }

    /// Deletes every element in `geom` under the given `context`
    /// (`delete(geom=all-elements, context=…)`). Destructive; in-place.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `access` does not match this bmesh's session and owner
    /// thread, the bmesh is closed, or `geom` belongs to another bmesh or is stale. Python errors
    /// from resolving `bmesh.ops.delete` are propagated; once the operator has been invoked, its
    /// failure is wrapped in [`BlError::PartialMutation`] because the mesh may already have
    /// changed.
    pub fn delete(
        &mut self,
        access: SessionAccess<'_, '_>,
        geom: &BmGeom,
        context: DeleteContext,
    ) -> Result<()> {
        let py = self.checked_python(access)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "geom"), geom.all(py))?;
        kwargs.set_item(intern!(py, "context"), context.as_str())?;
        self.run_op_inplace(py, "delete", geom, &kwargs)
    }

    /// Dissolves (merges) the faces in `geom` into as few faces as possible
    /// (`dissolve_faces(faces=geom.faces, use_verts=use_verts)`), returning the resulting region
    /// faces. `use_verts` also removes vertices left interior to the merged region. Non-face
    /// elements in `geom` are ignored.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `access` does not match this bmesh's session and owner
    /// thread, the bmesh is closed, or `geom` belongs to another bmesh or is stale. Python errors
    /// from resolving `bmesh.ops.dissolve_faces` are propagated; once the operator has been
    /// invoked, any failure (including a result that is not a dict) is wrapped in
    /// [`BlError::PartialMutation`] because the mesh may already have changed.
    pub fn dissolve_faces(
        &mut self,
        access: SessionAccess<'_, '_>,
        geom: &BmGeom,
        use_verts: bool,
    ) -> Result<BmGeom> {
        let py = self.checked_python(access)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "faces"), geom.faces_bound(py))?;
        kwargs.set_item(intern!(py, "use_verts"), use_verts)?;
        self.run_op_returning(py, "dissolve_faces", geom, &kwargs)
    }

    /// Dissolves the edges in `geom`
    /// (`dissolve_edges(edges=geom.edges, use_verts=use_verts, use_face_split=use_face_split)`),
    /// returning the resulting region geometry. Non-edge elements in `geom` are ignored.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `access` does not match this bmesh's session and owner
    /// thread, the bmesh is closed, or `geom` belongs to another bmesh or is stale. Python errors
    /// from resolving `bmesh.ops.dissolve_edges` are propagated; once the operator has been
    /// invoked, any failure (including a result that is not a dict) is wrapped in
    /// [`BlError::PartialMutation`] because the mesh may already have changed.
    pub fn dissolve_edges(
        &mut self,
        access: SessionAccess<'_, '_>,
        geom: &BmGeom,
        use_verts: bool,
        use_face_split: bool,
    ) -> Result<BmGeom> {
        let py = self.checked_python(access)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "edges"), geom.edges_bound(py))?;
        kwargs.set_item(intern!(py, "use_verts"), use_verts)?;
        kwargs.set_item(intern!(py, "use_face_split"), use_face_split)?;
        self.run_op_returning(py, "dissolve_edges", geom, &kwargs)
    }

    /// Dissolves the vertices in `geom`
    /// (`dissolve_verts(verts=geom.verts, use_face_split=use_face_split,
    /// use_boundary_tear=use_boundary_tear)`). In-place; non-vertex elements in `geom` are ignored.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `access` does not match this bmesh's session and owner
    /// thread, the bmesh is closed, or `geom` belongs to another bmesh or is stale. Python errors
    /// from resolving `bmesh.ops.dissolve_verts` are propagated; once the operator has been
    /// invoked, its failure is wrapped in [`BlError::PartialMutation`] because the mesh may already
    /// have changed.
    pub fn dissolve_verts(
        &mut self,
        access: SessionAccess<'_, '_>,
        geom: &BmGeom,
        use_face_split: bool,
        use_boundary_tear: bool,
    ) -> Result<()> {
        let py = self.checked_python(access)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "verts"), geom.verts_bound(py))?;
        kwargs.set_item(intern!(py, "use_face_split"), use_face_split)?;
        kwargs.set_item(intern!(py, "use_boundary_tear"), use_boundary_tear)?;
        self.run_op_inplace(py, "dissolve_verts", geom, &kwargs)
    }

    /// Triangulates the faces in `geom`
    /// (`triangulate(faces=geom.faces, quad_method=…, ngon_method=…)`), returning the created faces
    /// and edges. Non-face elements in `geom` are ignored. The bmesh `face_map`/`face_map_double`
    /// mappings in the raw result are discarded (they are not geometry).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `access` does not match this bmesh's session and owner
    /// thread, the bmesh is closed, or `geom` belongs to another bmesh or is stale. Python errors
    /// from resolving `bmesh.ops.triangulate` are propagated; once the operator has been invoked,
    /// any failure (including a result that is not a dict) is wrapped in
    /// [`BlError::PartialMutation`] because the mesh may already have changed.
    pub fn triangulate(
        &mut self,
        access: SessionAccess<'_, '_>,
        geom: &BmGeom,
        quad_method: QuadMethod,
        ngon_method: NgonMethod,
    ) -> Result<BmGeom> {
        let py = self.checked_python(access)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "faces"), geom.faces_bound(py))?;
        kwargs.set_item(intern!(py, "quad_method"), quad_method.as_str())?;
        kwargs.set_item(intern!(py, "ngon_method"), ngon_method.as_str())?;
        self.run_op_returning(py, "triangulate", geom, &kwargs)
    }

    /// Recalculates outward-consistent normals for the faces in `geom`
    /// (`recalc_face_normals(faces=geom.faces)`). In-place; non-face elements in `geom` are ignored.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `access` does not match this bmesh's session and owner
    /// thread, the bmesh is closed, or `geom` belongs to another bmesh or is stale. Python errors
    /// from resolving `bmesh.ops.recalc_face_normals` are propagated; once the operator has been
    /// invoked, its failure is wrapped in [`BlError::PartialMutation`] because the mesh may already
    /// have changed.
    pub fn recalc_face_normals(
        &mut self,
        access: SessionAccess<'_, '_>,
        geom: &BmGeom,
    ) -> Result<()> {
        let py = self.checked_python(access)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "faces"), geom.faces_bound(py))?;
        self.run_op_inplace(py, "recalc_face_normals", geom, &kwargs)
    }

    /// Merges vertices in `geom` that are closer together than `dist`
    /// (`remove_doubles(verts=geom.verts, dist=dist)`). In-place; non-vertex elements in `geom`
    /// are ignored.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `dist` is not finite or not representable as a Blender
    /// float, `access` does not match this bmesh's session and owner thread, the bmesh is closed,
    /// or `geom` belongs to another bmesh or is stale. Python errors from resolving
    /// `bmesh.ops.remove_doubles` are propagated; once the operator has been invoked, its failure
    /// is wrapped in [`BlError::PartialMutation`] because the mesh may already have changed.
    pub fn remove_doubles(
        &mut self,
        access: SessionAccess<'_, '_>,
        geom: &BmGeom,
        dist: f64,
    ) -> Result<()> {
        validate_blender_float(dist, "remove-doubles distance")?;
        let py = self.checked_python(access)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "verts"), geom.verts_bound(py))?;
        kwargs.set_item(intern!(py, "dist"), dist)?;
        self.run_op_inplace(py, "remove_doubles", geom, &kwargs)
    }

    /// Connects the vertices in `geom` with new edges, splitting the faces they share
    /// (`connect_verts(verts=geom.verts)`), returning the created edges. Non-vertex elements in
    /// `geom` are ignored.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `access` does not match this bmesh's session and owner
    /// thread, the bmesh is closed, or `geom` belongs to another bmesh or is stale. Python errors
    /// from resolving `bmesh.ops.connect_verts` are propagated; once the operator has been invoked,
    /// any failure (including a result that is not a dict) is wrapped in
    /// [`BlError::PartialMutation`] because the mesh may already have changed.
    pub fn connect_verts(
        &mut self,
        access: SessionAccess<'_, '_>,
        geom: &BmGeom,
    ) -> Result<BmGeom> {
        let py = self.checked_python(access)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "verts"), geom.verts_bound(py))?;
        self.run_op_returning(py, "connect_verts", geom, &kwargs)
    }

    /// Bridges the edge loops in `geom`, connecting them with a band of faces
    /// (`bridge_loops(edges=geom.edges)`), returning the created faces and edges. Expects edges
    /// that form closed loops; non-edge elements in `geom` are ignored.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `access` does not match this bmesh's session and owner
    /// thread, the bmesh is closed, or `geom` belongs to another bmesh or is stale. Python errors
    /// from resolving `bmesh.ops.bridge_loops` are propagated; once the operator has been invoked,
    /// any failure (including a result that is not a dict) is wrapped in
    /// [`BlError::PartialMutation`] because the mesh may already have changed.
    pub fn bridge_loops(&mut self, access: SessionAccess<'_, '_>, geom: &BmGeom) -> Result<BmGeom> {
        let py = self.checked_python(access)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "edges"), geom.edges_bound(py))?;
        self.run_op_returning(py, "bridge_loops", geom, &kwargs)
    }

    /// Spins (revolves/lathes) the geometry in `geom` around `center`/`axis` by `angle` radians
    /// over `steps` steps (`spin(geom=…, cent=center, axis=axis, angle=angle, steps=steps,
    /// use_duplicate=use_duplicate)`), returning the geometry of the final step. When
    /// `use_duplicate` is true the profile is duplicated at each step (array-around-axis) instead
    /// of swept into a connected surface.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if a component of `center` or `axis`, or `angle`, is not
    /// finite or not representable as a Blender float, `access` does not match this bmesh's session
    /// and owner thread, the bmesh is closed, or `geom` belongs to another bmesh or is stale.
    /// Python errors from resolving `bmesh.ops.spin` are propagated; once the operator has been
    /// invoked, any failure (including a result that is not a dict) is wrapped in
    /// [`BlError::PartialMutation`] because the mesh may already have changed.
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
        use_duplicate: bool,
    ) -> Result<BmGeom> {
        validate_blender_vector(center, "spin center")?;
        validate_blender_vector(axis, "spin axis")?;
        validate_blender_float(angle, "spin angle")?;
        let py = self.checked_python(access)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "geom"), geom.all(py))?;
        kwargs.set_item(intern!(py, "cent"), center)?;
        kwargs.set_item(intern!(py, "axis"), axis)?;
        kwargs.set_item(intern!(py, "angle"), angle)?;
        kwargs.set_item(intern!(py, "steps"), steps)?;
        kwargs.set_item(intern!(py, "use_duplicate"), use_duplicate)?;
        self.run_op_returning(py, "spin", geom, &kwargs)
    }
}
