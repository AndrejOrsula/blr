//! Editing operators over Blender's `bmesh.ops`.
//!
//! These are `impl BMesh` methods kept separate from the core handle/`BmGeom` machinery. The
//! implementation module exposes only the parent-visible helpers needed by these operators.
//! Floating-point operator arguments are checked for finiteness and Blender `f32` representability
//! before kwargs are built or geometry generations are invalidated; Blender remains responsible
//! for each operator's own range and geometric semantics.
use super::{BMesh, BmGeom};
use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use pyo3::types::{PyDict, PyDictMethods};
use pyo3::{Bound, Python, intern};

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
            Self::Edges => "EDGES",
            Self::Vertices => "VERTICES",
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
            Self::Verts => "VERTS",
            Self::Edges => "EDGES",
            Self::Faces => "FACES",
            Self::EdgesFaces => "EDGES_FACES",
            Self::FacesOnly => "FACES_ONLY",
            Self::FacesKeepBoundary => "FACES_KEEP_BOUNDARY",
            Self::TaggedOnly => "TAGGED_ONLY",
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
            Self::Beauty => "BEAUTY",
            Self::Fixed => "FIXED",
            Self::Alternate => "ALTERNATE",
            Self::ShortEdge => "SHORT_EDGE",
            Self::LongEdge => "LONG_EDGE",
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
            Self::Beauty => "BEAUTY",
            Self::EarClip => "EAR_CLIP",
        }
    }
}

/// Whether a dissolve also removes the vertices it leaves between only two edges
/// (`use_verts=…` of [`BMesh::dissolve_faces`] and [`BMesh::dissolve_edges`]).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum LeftoverVerts {
    /// Keep the leftover vertices (`use_verts=False`, Blender's default).
    #[default]
    Keep,
    /// Dissolve the leftover vertices too (`use_verts=True`).
    Dissolve,
}

impl LeftoverVerts {
    fn is_enabled(self) -> bool {
        matches!(self, Self::Dissolve)
    }
}

/// Whether a dissolve splits off face corners to keep the surrounding geometry
/// (`use_face_split=…` of [`BMesh::dissolve_edges`] and [`BMesh::dissolve_verts`]).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum FaceSplit {
    /// Merge the surrounding faces (`use_face_split=False`, Blender's default).
    #[default]
    Merge,
    /// Split off face corners (`use_face_split=True`).
    Split,
}

impl FaceSplit {
    fn is_enabled(self) -> bool {
        matches!(self, Self::Split)
    }
}

/// Whether [`BMesh::dissolve_verts`] tears face corners off at the boundary instead of merging
/// faces (`use_boundary_tear=…`).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum BoundaryTear {
    /// Merge the faces around a boundary vertex (`use_boundary_tear=False`, Blender's default).
    #[default]
    Merge,
    /// Split off face corners instead (`use_boundary_tear=True`).
    Tear,
}

impl BoundaryTear {
    fn is_enabled(self) -> bool {
        matches!(self, Self::Tear)
    }
}

/// What [`BMesh::spin`] does with the profile at each step (`use_duplicate=…`).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum SpinCopy {
    /// Extrude the profile, joining each step to the last (`use_duplicate=False`, Blender's
    /// default).
    #[default]
    Extrude,
    /// Duplicate the profile without joining the steps (`use_duplicate=True`).
    Duplicate,
}

impl SpinCopy {
    fn is_enabled(self) -> bool {
        matches!(self, Self::Duplicate)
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
    /// faces. [`LeftoverVerts::Dissolve`] also removes vertices left interior to the merged region. Non-face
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
        use_verts: LeftoverVerts,
    ) -> Result<BmGeom> {
        let py = self.checked_python(access)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "faces"), geom.faces_bound(py))?;
        kwargs.set_item(intern!(py, "use_verts"), use_verts.is_enabled())?;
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
        use_verts: LeftoverVerts,
        use_face_split: FaceSplit,
    ) -> Result<BmGeom> {
        let py = self.checked_python(access)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "edges"), geom.edges_bound(py))?;
        kwargs.set_item(intern!(py, "use_verts"), use_verts.is_enabled())?;
        kwargs.set_item(intern!(py, "use_face_split"), use_face_split.is_enabled())?;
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
        use_face_split: FaceSplit,
        use_boundary_tear: BoundaryTear,
    ) -> Result<()> {
        let py = self.checked_python(access)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "verts"), geom.verts_bound(py))?;
        kwargs.set_item(intern!(py, "use_face_split"), use_face_split.is_enabled())?;
        kwargs.set_item(
            intern!(py, "use_boundary_tear"),
            use_boundary_tear.is_enabled(),
        )?;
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
    /// use_duplicate=use_duplicate)`), returning the geometry of the final step. With
    /// [`SpinCopy::Duplicate`] the profile is duplicated at each step (array-around-axis) instead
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
        use_duplicate: SpinCopy,
    ) -> Result<BmGeom> {
        validate_spin_inputs(center, axis, angle)?;
        let py = self.checked_python(access)?;
        let kwargs = build_spin_kwargs(
            py,
            &SpinKwargs {
                geom,
                center,
                axis,
                angle,
                steps,
                use_duplicate,
            },
        )?;
        self.run_op_returning(py, "spin", geom, &kwargs)
    }
}

/// Inputs required to construct keyword arguments for `bmesh.ops.spin`.
struct SpinKwargs<'a> {
    /// Geometry selection passed to `geom`.
    geom: &'a BmGeom,
    /// Spin pivot center passed to `cent`.
    center: [f64; 3],
    /// Spin axis passed to `axis`.
    axis: [f64; 3],
    /// Spin angle in radians passed to `angle`.
    angle: f64,
    /// Number of spin steps passed to `steps`.
    steps: i32,
    /// Whether to duplicate profile geometry at each step.
    use_duplicate: SpinCopy,
}

/// Validates numeric arguments for [`BMesh::spin`] before acquiring Python.
fn validate_spin_inputs(center: [f64; 3], axis: [f64; 3], angle: f64) -> Result<()> {
    validate_blender_vector(center, "spin center")?;
    validate_blender_vector(axis, "spin axis")?;
    validate_blender_float(angle, "spin angle")?;
    Ok(())
}

/// Builds the keyword dictionary passed to `bmesh.ops.spin`.
fn build_spin_kwargs<'py>(py: Python<'py>, params: &SpinKwargs<'_>) -> Result<Bound<'py, PyDict>> {
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "geom"), params.geom.all(py))?;
    kwargs.set_item(intern!(py, "cent"), params.center)?;
    kwargs.set_item(intern!(py, "axis"), params.axis)?;
    kwargs.set_item(intern!(py, "angle"), params.angle)?;
    kwargs.set_item(intern!(py, "steps"), params.steps)?;
    kwargs.set_item(
        intern!(py, "use_duplicate"),
        params.use_duplicate.is_enabled(),
    )?;
    Ok(kwargs)
}

#[cfg(test)]
mod tests {
    use super::{BoundaryTear, FaceSplit, LeftoverVerts, SpinCopy};

    #[test]
    fn flags_default_to_blender_defaults_and_map_to_their_kwarg() {
        assert!(
            !LeftoverVerts::default().is_enabled(),
            "use_verts defaults to False"
        );
        assert!(
            LeftoverVerts::Dissolve.is_enabled(),
            "Dissolve passes use_verts=True"
        );
        assert!(
            !FaceSplit::default().is_enabled(),
            "use_face_split defaults to False"
        );
        assert!(
            FaceSplit::Split.is_enabled(),
            "Split passes use_face_split=True"
        );
        assert!(
            !BoundaryTear::default().is_enabled(),
            "use_boundary_tear defaults to False"
        );
        assert!(
            BoundaryTear::Tear.is_enabled(),
            "Tear passes use_boundary_tear=True"
        );
        assert!(
            !SpinCopy::default().is_enabled(),
            "use_duplicate defaults to False"
        );
        assert!(
            SpinCopy::Duplicate.is_enabled(),
            "Duplicate passes use_duplicate=True"
        );
    }
}
