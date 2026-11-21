//! Ergonomics for the generated [`Mesh`] newtype.
//!
//! Property/method accessors come from the generated `MeshMethods`/`IDMethods` traits; only the
//! workflow ergonomics survive here. `from_pydata` is a non-RNA Python convenience method (absent
//! from `MeshMethods`), so it is reached via `getattr` + call. `from_data` explicitly clears the
//! receiver's old geometry first because Blender's `from_pydata` appends to existing collections.
use crate::bpy;
use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::types::objects::object::ObjectExt;
use crate::utils::{python_helpers, transaction};
use blr_sys::bpy::types::{
    BlendDataMethods, IDMethods, Mesh, Object, Object_mode, Object_type, ObjectMethods,
    ViewLayerMethods,
};
use blr_sys::{PyObjectBase, PyTypeMarker};
use pyo3::intern;
use pyo3::prelude::{Bound, PyAny, Python};
use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods};
use std::collections::HashSet;

/// Rejects mesh input facts that are completely knowable before entering Blender.
///
/// Only cheap structural checks with deterministic Rust semantics belong here: coordinate
/// finiteness, conversion to Blender's finite `f32` coordinate storage, edge/face arity, index
/// bounds, and face-simple-cycle uniqueness. Blender's `from_pydata` deliberately accepts topology
/// that needs Blender-specific canonicalization and leaves duplicate edges/faces for
/// `Mesh.validate` to repair. Those topology outcomes intentionally cross the mutation boundary
/// and become [`BlError::PartialMutation`] when validation reports a repair.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the f32 narrowing is the storage-fit probe: out-of-range coordinates become \
              infinite and are rejected"
)]
fn validate_mesh_input(
    vertices: &[[f64; 3]],
    edges: &[[usize; 2]],
    faces: &[Vec<usize>],
) -> Result<()> {
    for (vertex_index, vertex) in vertices.iter().enumerate() {
        for (coordinate_index, value) in vertex.iter().copied().enumerate() {
            if !value.is_finite() {
                return Err(BlError::ValueError(format!(
                    "vertex {vertex_index} has non-finite coordinate {coordinate_index}"
                )));
            }
            if !(value as f32).is_finite() {
                return Err(BlError::ValueError(format!(
                    "vertex {vertex_index} coordinate {coordinate_index} does not fit in finite Blender f32 storage"
                )));
            }
        }
    }

    let vertex_count = vertices.len();
    for (edge_index, [first, second]) in edges.iter().copied().enumerate() {
        if first >= vertex_count {
            return Err(BlError::ValueError(format!(
                "edge {edge_index} references vertex index {first}, but mesh has {vertex_count} vertices"
            )));
        }
        if second >= vertex_count {
            return Err(BlError::ValueError(format!(
                "edge {edge_index} references vertex index {second}, but mesh has {vertex_count} vertices"
            )));
        }
        if first == second {
            return Err(BlError::ValueError(format!(
                "edge {edge_index} has identical endpoint index {first}"
            )));
        }
    }

    for (face_index, face) in faces.iter().enumerate() {
        if face.len() < 3 {
            return Err(BlError::ValueError(format!(
                "face {face_index} has {} corner(s); faces require at least 3 corners",
                face.len()
            )));
        }
        let mut seen_vertex_indices = HashSet::with_capacity(face.len());
        for (corner_index, &vertex_index) in face.iter().enumerate() {
            if vertex_index >= vertex_count {
                return Err(BlError::ValueError(format!(
                    "face {face_index} corner {corner_index} references vertex index {vertex_index}, but mesh has {vertex_count} vertices"
                )));
            }
            if !seen_vertex_indices.insert(vertex_index) {
                return Err(BlError::ValueError(format!(
                    "face {face_index} repeats vertex index {vertex_index} at corner {corner_index}; face corners must form a simple cycle"
                )));
            }
        }
    }

    Ok(())
}

#[derive(Clone, Copy, Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent RNA receiver facts read once before the preflight decision"
)]
struct MeshReceiverFacts {
    is_editable: bool,
    is_library_indirect: bool,
    has_shape_keys: bool,
    has_animation_data: bool,
}

/// Rejects receiver state that `clear_geometry` cannot safely preserve.
///
/// `ID.is_editable` alone is not sufficient: Blender reports local library overrides as editable,
/// even though `clear_geometry` may leave their override geometry incomplete. `library` and
/// `override_library` are the authoritative RNA ownership markers for those cases. Shape-key and
/// mesh animation data are also rejected because the geometry replacement invalidates their
/// vertex-indexed state. All checks happen before the first irreversible call.
fn preflight_mesh_receiver(
    py: Python<'_>,
    bound: &Bound<'_, PyAny>,
    name: &str,
    facts: MeshReceiverFacts,
) -> Result<()> {
    let library = bound.getattr(intern!(py, "library"))?;
    let override_library = bound.getattr(intern!(py, "override_library"))?;

    if !facts.is_editable {
        let reason = if !library.is_none() || facts.is_library_indirect {
            "linked and not editable"
        } else {
            "not editable"
        };
        return Err(BlError::ValueError(format!(
            "Mesh '{name}' is {reason} (ID.is_editable is false)"
        )));
    }
    if !override_library.is_none() {
        return Err(BlError::ValueError(format!(
            "Mesh '{name}' is a library override (ID.override_library is not None); from_data cannot safely replace its geometry"
        )));
    }
    if !library.is_none() {
        return Err(BlError::ValueError(format!(
            "Mesh '{name}' is library-linked (ID.library is not None); from_data cannot safely replace its geometry"
        )));
    }
    if facts.is_library_indirect {
        return Err(BlError::ValueError(format!(
            "Mesh '{name}' is indirectly linked (ID.is_library_indirect is true); from_data cannot safely replace its geometry"
        )));
    }
    if facts.has_shape_keys {
        return Err(BlError::ValueError(format!(
            "Mesh '{name}' has shape-key data; from_data cannot safely replace geometry without invalidating shape keys"
        )));
    }
    if facts.has_animation_data {
        return Err(BlError::ValueError(format!(
            "Mesh '{name}' has mesh animation data; from_data cannot safely replace geometry without invalidating animation"
        )));
    }
    Ok(())
}

/// Runs the non-transactional Blender replacement/validation boundary for an already-bound mesh.
///
/// Kept separate from the generated `Mesh` wrapper so unit tests can exercise injected Python
/// failures without mutating a real Blender datablock. Clearing the receiver and the two following
/// calls are all irreversible: an exception may follow a partial write, so the runner reports
/// structural `PartialMutation`.
fn populate_mesh_from_data(
    py: Python<'_>,
    bound: &Bound<'_, PyAny>,
    name: &str,
    vertices: &[[f64; 3]],
    edges: &[[usize; 2]],
    faces: &[Vec<usize>],
) -> Result<()> {
    // Blender's Mesh.from_pydata appends to vertices/edges/loops/polygons. Clear the borrowed
    // receiver's geometry first; this preserves the data-block identity but can discard
    // geometry-derived state. `from_pydata` is a non-RNA Python convenience method, hence the
    // dynamic call.
    transaction::run("populate mesh from data", |runner| {
        runner.irreversible_step(|| {
            bound
                .call_method0(intern!(py, "clear_geometry"))
                .map(|_| ())
                .map_err(Into::into)
        })?;

        runner.irreversible_step(|| {
            bound
                .call_method1(intern!(py, "from_pydata"), (vertices, edges, faces))
                .map(|_| ())
                .map_err(Into::into)
        })?;

        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "verbose"), false)?;
        kwargs.set_item(intern!(py, "clean_customdata"), true)?;
        // Duplicate edges/faces remain Blender topology concerns, not cheap portable preflight
        // facts. If Blender repairs one, `validate` returns `true` after mutation and the runner
        // preserves that uncertainty as `PartialMutation`. Repeated face corners are rejected by
        // `validate_mesh_input` before this boundary.
        let had_invalid_geometry: bool = runner.irreversible_step(|| {
            bound
                .call_method(intern!(py, "validate"), (), Some(&kwargs))?
                .extract()
                .map_err(Into::into)
        })?;
        if had_invalid_geometry {
            // The borrowed receiver is deliberately retained. It now contains Blender's
            // repaired geometry, and deleting it would violate the caller's ownership.
            return Err(BlError::ValueError(format!(
                "Mesh '{name}' contained invalid geometry that Blender had to repair; the input was malformed and the borrowed receiver was left with Blender's repaired geometry"
            )));
        }
        Ok(())
    })
}

/// Runs receiver preflight before entering the irreversible replacement boundary.
fn populate_mesh_from_data_with_preflight(
    py: Python<'_>,
    bound: &Bound<'_, PyAny>,
    name: &str,
    receiver_facts: MeshReceiverFacts,
    vertices: &[[f64; 3]],
    edges: &[[usize; 2]],
    faces: &[Vec<usize>],
) -> Result<()> {
    preflight_mesh_receiver(py, bound, name, receiver_facts)?;
    // The first clear is the replacement boundary. Fence the replacement immediately after all
    // preflight checks, so a clear/from_pydata/validate exception or callback cannot leave an
    // evaluated temporary available for a stale read. Rejected receivers return above without
    // touching unrelated reservations.
    mesh_geometry::fenced(|| populate_mesh_from_data(py, bound, name, vertices, edges, faces))
}

// Re-exported so callers get the generated RNA accessors (vertices, polygons, ...) in scope.
use crate::types::objects::mesh_geometry;
pub use blr_sys::bpy::types::MeshMethods;

/// Ergonomic extension methods for the generated [`Mesh`] newtype.
pub trait MeshExt: Sized {
    /// Looks up an existing mesh data-block by name.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if no mesh named `name` exists, and propagates Python errors
    /// from reading `bpy.data.meshes`.
    fn from_name(access: SessionAccess<'_, '_>, name: &str) -> Result<Mesh>;
    /// Returns the mesh data-block of the active object.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if there is no active object, and propagates the Python
    /// error if the active object or its `data` cannot be read or that data is not a mesh.
    fn from_active(access: SessionAccess<'_, '_>) -> Result<Mesh>;
    /// Replaces this existing mesh's geometry from raw vertex/edge/face data and validates it.
    ///
    /// The receiver is borrowed because this is a mutator, not an ownership-taking constructor.
    /// Existing vertices, edges, loops, polygons, and geometry-derived state such as UV layers,
    /// attributes, and vertex-group weights are cleared before `from_pydata` runs; the borrowed
    /// mesh data-block itself is never deleted or replaced. Library-linked, library-override,
    /// shape-key, mesh-animation, and non-editable-ID receivers are rejected before Blender
    /// mutation because this method cannot preserve those states across a replacement. Repeated
    /// vertex indices in any face are also rejected before mutation because each face must be a
    /// simple cycle. Other ID metadata is not replaced by this method. Blender mutation is
    /// inherently non-transactional;
    /// if `from_pydata` or `validate` fails, or if validation repairs malformed topology, the
    /// error is [`BlError::PartialMutation`] and the receiver remains in whatever state Blender
    /// reports after the uncertain call. A clear failure is also partial because Blender may have
    /// cleared part of the old geometry; a clear that succeeds is an irreversible step, so every
    /// later failure is structurally partial even if Blender reports no newly populated geometry.
    /// Rejected input or receiver preflight leaves existing evaluated-mesh reservations usable.
    /// Once the replacement boundary starts, every evaluated-mesh reservation is invalidated,
    /// including when Blender reports an error after replacement may have started.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before any Blender access if a coordinate is non-finite or
    /// overflows Blender's `f32` storage, an edge references an out-of-range or repeated vertex, or
    /// a face has fewer than three corners, an out-of-range index, or a repeated vertex. It also
    /// returns [`BlError::ValueError`] before mutation if the receiver is not editable, is linked,
    /// indirectly linked, or a library override, or has shape keys or mesh animation data. Python
    /// errors from reading receiver metadata are propagated. Once clearing starts, any failure,
    /// including Blender repairing malformed topology, is [`BlError::PartialMutation`].
    #[expect(
        clippy::wrong_self_convention,
        reason = "`from_data` is the historical public name of this borrowing mutator"
    )]
    fn from_data(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        vertices: Vec<[f64; 3]>,
        edges: Vec<[usize; 2]>,
        faces: Vec<Vec<usize>>,
    ) -> Result<Mesh>;
    /// Replaces this mesh's geometry from borrowed vertex, edge, and face data.
    ///
    /// This is the idiomatic mutating counterpart to [`MeshExt::from_data`]. It uses the
    /// receiver's current name in diagnostics and does not consume the input geometry, so callers
    /// can reuse their buffers afterward.
    /// The same input and receiver preflight, invalidation boundary, and partial-mutation behavior
    /// as [`MeshExt::from_data`] apply.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`MeshExt::from_data`], and additionally propagates the Python
    /// error if the receiver's name cannot be read.
    fn set_geometry(
        &self,
        access: SessionAccess<'_, '_>,
        vertices: &[[f64; 3]],
        edges: &[[usize; 2]],
        faces: &[Vec<usize>],
    ) -> Result<()>;
    /// Returns every mesh-type object that uses this mesh as its data block.
    ///
    /// # Errors
    ///
    /// Propagates Python errors from iterating `bpy.data.objects`, reading an object's type or
    /// data, or resolving RNA pointers.
    fn parent_objects(&self, access: SessionAccess<'_, '_>) -> Result<Vec<Object>>;
    /// Returns the first current-view-layer-visible mesh-type object that uses this mesh as its
    /// data block, if any. An object that exists only in `bpy.data.objects` is not a suitable
    /// receiver for a mode operation.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`MeshExt::parent_objects`], and propagates Python errors from reading
    /// the current view layer's objects or resolving RNA pointers.
    fn find_parent_object(&self, access: SessionAccess<'_, '_>) -> Result<Option<Object>>;
    /// Activates the parent object and switches it to edit mode.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if no parent object of this mesh is visible in the current
    /// view layer, and the errors of [`MeshExt::find_parent_object`] and [`ObjectExt::set_mode`].
    fn set_edit_mode(&self, access: SessionAccess<'_, '_>) -> Result<()>;
}

impl MeshExt for Mesh {
    fn from_name(access: SessionAccess<'_, '_>, name: &str) -> Result<Mesh> {
        let py = access.checked_python()?;
        bpy::data(py)?
            .meshes(py)?
            .get_by_key(py, name)?
            .ok_or_else(|| BlError::ValueError(format!("There is no mesh named '{name}'")))
    }

    fn from_active(access: SessionAccess<'_, '_>) -> Result<Mesh> {
        let py = access.checked_python()?;
        let object = <Object as ObjectExt>::try_from_active(access)?
            .ok_or_else(|| BlError::ValueError("There is no active object".to_string()))?;
        Ok(object
            .bind(py)
            .getattr(intern!(py, "data"))?
            .extract::<Self>()?)
    }

    fn from_data(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        vertices: Vec<[f64; 3]>,
        edges: Vec<[usize; 2]>,
        faces: Vec<Vec<usize>>,
    ) -> Result<Mesh> {
        validate_mesh_input(&vertices, &edges, &faces)?;

        let py = access.checked_python()?;
        let bound = self.bind(py);
        let receiver_facts = MeshReceiverFacts {
            is_editable: self.is_editable(py)?,
            is_library_indirect: self.is_library_indirect(py)?,
            has_shape_keys: self.shape_keys(py)?.is_some(),
            has_animation_data: !self.animation_data(py)?.is_none(),
        };
        populate_mesh_from_data_with_preflight(
            py,
            bound,
            name,
            receiver_facts,
            &vertices,
            &edges,
            &faces,
        )?;

        Ok(self.clone_ref(py))
    }

    fn set_geometry(
        &self,
        access: SessionAccess<'_, '_>,
        vertices: &[[f64; 3]],
        edges: &[[usize; 2]],
        faces: &[Vec<usize>],
    ) -> Result<()> {
        // Pure input validation must finish before querying the Blender receiver. In particular,
        // a malformed input must not cause even diagnostic metadata reads or invalidate held
        // evaluated-mesh reservations.
        validate_mesh_input(vertices, edges, faces)?;

        let py = access.checked_python()?;
        let bound = self.bind(py);
        let name = self.name(py)?;
        let receiver_facts = MeshReceiverFacts {
            is_editable: self.is_editable(py)?,
            is_library_indirect: self.is_library_indirect(py)?,
            has_shape_keys: self.shape_keys(py)?.is_some(),
            has_animation_data: !self.animation_data(py)?.is_none(),
        };
        populate_mesh_from_data_with_preflight(
            py,
            bound,
            &name,
            receiver_facts,
            vertices,
            edges,
            faces,
        )
    }

    fn parent_objects(&self, access: SessionAccess<'_, '_>) -> Result<Vec<Object>> {
        let py = access.checked_python()?;
        let self_bound = self.bind(py);
        let requested_pointer = python_helpers::rna_pointer(self_bound)?;
        let mut parents = Vec::new();
        for object in bpy::data(py)?.objects(py)?.iter(py)? {
            if matches!(object.r#type(py)?, Object_type::Mesh) {
                let data = object.bind(py).getattr(intern!(py, "data"))?;
                if python_helpers::rna_pointer(&data)? == requested_pointer {
                    parents.push(object);
                }
            }
        }
        Ok(parents)
    }

    fn find_parent_object(&self, access: SessionAccess<'_, '_>) -> Result<Option<Object>> {
        let py = access.checked_python()?;
        let parents = self.parent_objects(access)?;
        let Some(view_layer) = bpy::context::view_layer(py)? else {
            return Ok(None);
        };
        // Index visibility once, then preserve bpy.data.objects order among shared-mesh users.
        let visible_pointers: HashSet<usize> = view_layer
            .objects(py)?
            .iter(py)?
            .into_iter()
            .map(|visible| python_helpers::rna_pointer(visible.bind(py).as_any()))
            .collect::<Result<_>>()?;
        let parent_pointers = parents
            .iter()
            .map(|parent| python_helpers::rna_pointer(parent.bind(py).as_any()))
            .collect::<Result<Vec<_>>>()?;
        Ok(
            first_visible_parent_index(&parent_pointers, &visible_pointers)
                .0
                .map(|index| parents[index].clone_ref(py)),
        )
    }

    fn set_edit_mode(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.checked_python()?;
        match self.find_parent_object(access)? {
            None => Err(BlError::ValueError(format!(
                "Mesh '{}' has no current-view-layer-visible parent object",
                self.name(py)?
            ))),
            Some(object) => object.set_mode(access, Object_mode::Edit),
        }
    }
}

fn first_visible_parent_index(
    parents: &[usize],
    visible: &HashSet<usize>,
) -> (Option<usize>, usize) {
    let mut probes = 0;
    let index = parents.iter().position(|pointer| {
        probes += 1;
        visible.contains(pointer)
    });
    (index, probes)
}

#[cfg(test)]
mod tests {
    use super::MeshReceiverFacts;
    use crate::error::BlError;
    use crate::result;
    use pyo3::intern;
    use pyo3::prelude::{PyModule, Python};
    use pyo3::types::PyAnyMethods;
    use std::collections::HashSet;

    #[test]
    fn first_visible_parent_keeps_parent_order_and_stops_at_the_first_hit() {
        let size = 4096_usize;
        let visible: HashSet<_> = (size..size * 2).collect();
        let mut parents: Vec<_> = (0..size).collect();
        parents.push(size + 17);
        parents.push(size + 3);
        let (found, parent_probes) = super::first_visible_parent_index(&parents, &visible);
        assert_eq!(found, Some(size));
        assert_eq!(parent_probes, size + 1);
        assert_eq!(
            super::first_visible_parent_index(&parents[..size], &visible),
            (None, size)
        );
    }

    #[test]
    fn mesh_input_validation_accepts_well_shaped_geometry() {
        super::validate_mesh_input(
            &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            &[[0, 1]],
            &[vec![0, 1, 2]],
        )
        .expect("valid mesh data");
    }

    #[test]
    fn mesh_input_validation_rejects_out_of_range_indices_before_mutation() {
        let edge = super::validate_mesh_input(&[[0.0, 0.0, 0.0]], &[[0, 1]], &[])
            .expect_err("out-of-range edge must be rejected");
        assert!(
            matches!(edge, BlError::ValueError(message) if message.contains("edge 0")),
            "out-of-range edge should report its index"
        );

        let face = super::validate_mesh_input(&[[0.0, 0.0, 0.0]], &[], &[vec![0, 1, 0]])
            .expect_err("out-of-range face must be rejected");
        assert!(
            matches!(face, BlError::ValueError(message) if message.contains("face 0")),
            "out-of-range face should report its index"
        );
    }

    #[test]
    fn mesh_input_validation_rejects_invalid_shapes_before_mutation() {
        let edge = super::validate_mesh_input(&[[0.0, 0.0, 0.0]], &[[0, 0]], &[])
            .expect_err("zero-length edge must be rejected");
        assert!(
            matches!(edge, BlError::ValueError(message) if message.contains("edge 0")),
            "zero-length edge should report its index"
        );

        let face = super::validate_mesh_input(&[[0.0, 0.0, 0.0]], &[], &[vec![0, 0]])
            .expect_err("face with fewer than three corners must be rejected");
        assert!(
            matches!(face, BlError::ValueError(message) if message.contains("face 0")),
            "short face should report its index"
        );
    }

    #[test]
    fn mesh_input_validation_rejects_non_finite_vertices_before_mutation() {
        let error = super::validate_mesh_input(&[[f64::NAN, 0.0, 0.0]], &[], &[])
            .expect_err("non-finite coordinates must be rejected");
        assert!(
            matches!(error, BlError::ValueError(message) if message.contains("vertex 0")),
            "non-finite coordinate error should report its vertex"
        );
    }

    #[test]
    fn mesh_input_validation_rejects_finite_coordinates_that_overflow_f32() {
        let oversized = 1e308_f64;
        assert!(
            oversized.is_finite(),
            "test coordinate should be finite in f64"
        );
        let error = super::validate_mesh_input(&[[oversized, 0.0, 0.0]], &[], &[])
            .expect_err("coordinates that overflow Blender f32 must be rejected");
        assert!(
            matches!(error, BlError::ValueError(message) if message.contains("f32")),
            "f32 storage overflow should be rejected"
        );
    }

    #[test]
    fn mesh_input_validation_leaves_duplicate_edges_and_faces_to_runtime_validation() {
        super::validate_mesh_input(
            &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            &[[0, 1], [0, 1]],
            &[vec![0, 1, 2], vec![0, 1, 2]],
        )
        .expect("duplicate topology is Blender-specific validation work");
    }

    #[test]
    fn mesh_input_validation_rejects_repeated_face_vertex_indices() {
        let adjacent = super::validate_mesh_input(
            &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            &[],
            &[vec![0, 0, 1]],
        )
        .expect_err("adjacent repeated face corner must be rejected");
        assert!(
            matches!(
                adjacent,
                BlError::ValueError(message)
                    if message == "face 0 repeats vertex index 0 at corner 1; face corners must form a simple cycle"
            ),
            "adjacent repeated face corner should be rejected"
        );

        let non_adjacent = super::validate_mesh_input(
            &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0]],
            &[],
            &[vec![0, 1, 2, 1]],
        )
        .expect_err("non-adjacent repeated face corner must be rejected");
        assert!(
            matches!(
                non_adjacent,
                BlError::ValueError(message)
                    if message == "face 0 repeats vertex index 1 at corner 3; face corners must form a simple cycle"
            ),
            "non-adjacent repeated face corner should be rejected"
        );

        let repeated_closing_corner = super::validate_mesh_input(
            &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0]],
            &[],
            &[vec![0, 1, 2, 0]],
        )
        .expect_err("an explicit closing corner must be rejected");
        assert!(
            matches!(
                repeated_closing_corner,
                BlError::ValueError(message)
                    if message == "face 0 repeats vertex index 0 at corner 3; face corners must form a simple cycle"
            ),
            "explicit closing face corner should be rejected"
        );
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one inline fake-mesh fixture is checked through each injected failure phase"
    )]
    fn mesh_population_preserves_partial_errors_and_validation_keywords() -> result::Result<()> {
        Python::initialize();
        Python::attach(|py| -> result::Result<()> {
            let module = PyModule::from_code(
                py,
                c"class FakeMesh:
    def __init__(self, mode):
        self.mode = mode
        self.clear_calls = 0
        self.from_calls = 0
        self.calls = []
        self.validate_kwargs = None
        self.is_editable = True
        self.is_library_indirect = False
        self.library = None
        self.override_library = None
        self.shape_keys = None
        self.animation_data = None

    def clear_geometry(self):
        self.clear_calls += 1
        self.calls.append('clear_geometry')
        if self.mode == 'clear':
            raise RuntimeError('injected clear_geometry failure')

    def from_pydata(self, vertices, edges, faces):
        self.from_calls += 1
        self.calls.append('from_pydata')
        if self.mode == 'from':
            raise RuntimeError('injected from_pydata failure')

    def validate(self, **kwargs):
        self.calls.append('validate')
        self.validate_kwargs = kwargs
        if self.mode == 'validate':
            raise RuntimeError('injected validate failure')
        if self.mode == 'repair':
            return True
        return False
",
                c"mesh_receiver_unit_failures.py",
                c"mesh_receiver_unit_failures",
            )?;
            let mesh_type = module.getattr(intern!(py, "FakeMesh"))?;
            let vertices = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
            let edges = Vec::new();
            let faces = vec![vec![0, 1, 2]];

            let clear_mesh = mesh_type.call1(("clear",))?;
            let error = super::populate_mesh_from_data(
                py,
                &clear_mesh,
                "injected-clear",
                &vertices,
                &edges,
                &faces,
            )
            .expect_err("injected clear_geometry failure");
            assert_partial_python_error(error, 0, "injected clear_geometry failure");
            assert_eq!(
                clear_mesh
                    .getattr(intern!(py, "calls"))?
                    .extract::<Vec<String>>()?,
                vec!["clear_geometry"]
            );

            let from_mesh = mesh_type.call1(("from",))?;
            let error = super::populate_mesh_from_data(
                py,
                &from_mesh,
                "injected-from-pydata",
                &vertices,
                &edges,
                &faces,
            )
            .expect_err("injected from_pydata failure");
            assert_partial_python_error(error, 1, "injected from_pydata failure");
            assert_eq!(
                from_mesh
                    .getattr(intern!(py, "from_calls"))?
                    .extract::<usize>()?,
                1
            );
            assert_eq!(
                from_mesh
                    .getattr(intern!(py, "calls"))?
                    .extract::<Vec<String>>()?,
                vec!["clear_geometry", "from_pydata"]
            );

            let validate_mesh = mesh_type.call1(("validate",))?;
            let error = super::populate_mesh_from_data(
                py,
                &validate_mesh,
                "injected-validate",
                &vertices,
                &edges,
                &faces,
            )
            .expect_err("injected validate failure");
            assert_partial_python_error(error, 2, "injected validate failure");
            assert_eq!(
                validate_mesh
                    .getattr(intern!(py, "calls"))?
                    .extract::<Vec<String>>()?,
                vec!["clear_geometry", "from_pydata", "validate"]
            );
            let kwargs = validate_mesh.getattr(intern!(py, "validate_kwargs"))?;
            assert!(
                !kwargs.get_item(intern!(py, "verbose"))?.extract::<bool>()?,
                "mesh validation should disable verbose output"
            );
            assert!(
                kwargs
                    .get_item(intern!(py, "clean_customdata"))?
                    .extract::<bool>()?,
                "mesh validation should clean custom data"
            );

            let repair_mesh = mesh_type.call1(("repair",))?;
            let error = super::populate_mesh_from_data(
                py,
                &repair_mesh,
                "injected-repair",
                &vertices,
                &edges,
                &faces,
            )
            .expect_err("reported Blender repair");
            assert!(
                matches!(
                    error,
                    BlError::PartialMutation {
                        operation: "populate mesh from data",
                        completed_steps: 3,
                        source,
                    } if matches!(&*source, BlError::ValueError(message) if message.contains("injected-repair"))
                ),
                "reported geometry repair should preserve the partial mutation error"
            );
            assert_eq!(
                repair_mesh
                    .getattr(intern!(py, "calls"))?
                    .extract::<Vec<String>>()?,
                vec!["clear_geometry", "from_pydata", "validate"]
            );
            Ok(())
        })
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one case matrix reads clearest in sequence; each case carries its own context string"
    )]
    fn mesh_receiver_preflight_rejects_unsafe_state_before_clear() -> result::Result<()> {
        Python::initialize();
        Python::attach(|py| -> result::Result<()> {
            let module = PyModule::from_code(
                py,
                c"class FakeMesh:
    def __init__(self):
        self.library = None
        self.override_library = None
        self.clear_calls = 0

    def clear_geometry(self):
        self.clear_calls += 1
",
                c"mesh_receiver_unit_preflight.py",
                c"mesh_receiver_unit_preflight",
            )?;
            let mesh_type = module.getattr(intern!(py, "FakeMesh"))?;
            let vertices = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
            let edges = Vec::new();
            let faces = vec![vec![0, 1, 2]];
            let cases = [
                (
                    "linked",
                    MeshReceiverFacts {
                        is_editable: false,
                        is_library_indirect: false,
                        has_shape_keys: false,
                        has_animation_data: false,
                    },
                    "linked",
                ),
                (
                    "library override",
                    MeshReceiverFacts {
                        is_editable: true,
                        is_library_indirect: false,
                        has_shape_keys: false,
                        has_animation_data: false,
                    },
                    "override_library",
                ),
                (
                    "indirect",
                    MeshReceiverFacts {
                        is_editable: true,
                        is_library_indirect: true,
                        has_shape_keys: false,
                        has_animation_data: false,
                    },
                    "indirectly linked",
                ),
                (
                    "shape-key",
                    MeshReceiverFacts {
                        is_editable: true,
                        is_library_indirect: false,
                        has_shape_keys: true,
                        has_animation_data: false,
                    },
                    "shape-key",
                ),
                (
                    "mesh animation",
                    MeshReceiverFacts {
                        is_editable: true,
                        is_library_indirect: false,
                        has_shape_keys: false,
                        has_animation_data: true,
                    },
                    "animation",
                ),
            ];

            for (label, facts, expected_message) in cases {
                let fake = mesh_type.call0()?;
                match label {
                    "linked" => fake.setattr(intern!(py, "library"), true)?,
                    "library override" => fake.setattr(intern!(py, "override_library"), true)?,
                    _ => {}
                }
                let error = super::populate_mesh_from_data_with_preflight(
                    py,
                    &fake,
                    "preflight",
                    facts,
                    &vertices,
                    &edges,
                    &faces,
                )
                .expect_err("unsafe receiver state must be rejected before clear_geometry");
                assert!(
                    matches!(error, BlError::ValueError(message) if message.contains(expected_message)),
                    "unsafe receiver state should produce a value error"
                );
                assert_eq!(
                    fake.getattr(intern!(py, "clear_calls"))?
                        .extract::<usize>()?,
                    0,
                    "{label} rejection must happen before clear_geometry"
                );
            }

            Ok(())
        })
    }

    fn assert_partial_python_error(error: BlError, steps: usize, message: &str) {
        match error {
            BlError::PartialMutation {
                operation: "populate mesh from data",
                completed_steps,
                source,
            } => {
                assert_eq!(completed_steps, steps);
                match *source {
                    BlError::PyError(error) => {
                        assert!(error.to_string().contains(message), "{error}");
                    }
                    source => panic!("expected Python source error, got {source:?}"),
                }
            }
            error => panic!("expected PartialMutation, got {error:?}"),
        }
    }
}
