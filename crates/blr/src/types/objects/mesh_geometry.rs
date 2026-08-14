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
    marker::PhantomData,
    panic::{catch_unwind, AssertUnwindSafe},
    rc::Rc,
    thread::{self, ThreadId},
};

use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::utils::pyx::foreach_get_f32;

/// An owned evaluated mesh temporary.
///
/// The evaluated object and the mesh returned by its `to_mesh` call are retained privately until
/// [`Self::close`] clears the temporary. The wrapper has no raw mesh accessor, generated-object
/// base trait, `Deref`, `AsRef`, or `Clone` implementation. Geometry is available only through
/// [`MeshGeometryExt`] with a verified [`SessionAccess`].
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
    owner_thread: ThreadId,
    _not_send_sync: PhantomData<Rc<()>>,
}

impl EvaluatedMesh {
    /// Builds an owned evaluated temporary from the evaluated object and its `to_mesh` result.
    pub(crate) fn from_parts(
        access: SessionAccess<'_, '_>,
        evaluated_object: Object,
        mesh: Mesh,
    ) -> Self {
        Self {
            evaluated_object: Some(evaluated_object),
            mesh: Some(mesh),
            owner_thread: access.owner_thread(),
            _not_send_sync: PhantomData,
        }
    }

    /// Clears the Blender-owned temporary on its owning thread.
    ///
    /// Closing marks the wrapper closed before calling `to_mesh_clear`; a second close therefore
    /// returns `Ok(())` without touching Python. A wrong-owner access is rejected before any
    /// Python operation.
    pub fn close(&mut self, access: SessionAccess<'_, '_>) -> Result<()> {
        self.ensure_owner(access)?;
        let mesh = self.mesh.take();
        let Some(evaluated_object) = self.evaluated_object.take() else {
            drop(mesh);
            return Ok(());
        };

        // Keep the returned mesh alive while Blender performs its owner-side clear.
        let result = evaluated_object
            .to_mesh_clear(access.raw_python())
            .map(|_| ())
            .map_err(Into::into);
        drop(mesh);
        result
    }

    fn open_mesh<'mesh>(&'mesh self, access: SessionAccess<'_, '_>) -> Result<&'mesh Mesh> {
        self.ensure_owner(access)?;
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

impl Drop for EvaluatedMesh {
    fn drop(&mut self) {
        // Include owner checks, cleanup, and diagnostics in one unwind boundary: even a panicking
        // tracing subscriber must not turn resource teardown into a destructor panic.
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let current = thread::current().id();
            if current != self.owner_thread {
                tracing::warn!(
                    resource = "evaluated_mesh",
                    operation = "drop",
                    owner_thread = ?self.owner_thread,
                    current_thread = ?current,
                    "evaluated mesh dropped from the wrong thread; Python cleanup skipped",
                );
                return;
            }

            let mesh = self.mesh.take();
            let Some(evaluated_object) = self.evaluated_object.take() else {
                drop(mesh);
                return;
            };

            match Python::try_attach(|py| evaluated_object.to_mesh_clear(py).map(|_| ())) {
                Some(Ok(())) => tracing::debug!(
                    resource = "evaluated_mesh",
                    operation = "drop",
                    "evaluated mesh cleared during Drop"
                ),
                Some(Err(error)) => tracing::warn!(
                    resource = "evaluated_mesh",
                    operation = "drop",
                    error = %error,
                    "evaluated mesh cleanup failed during Drop"
                ),
                None => tracing::warn!(
                    resource = "evaluated_mesh",
                    operation = "drop",
                    "Python was unavailable; evaluated mesh cleanup was skipped"
                ),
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
    let buf = py
        .import("array")?
        .call_method1(intern!(py, "array"), ("i", vec![0i32; len]))?;
    collection.call_method1(intern!(py, "foreach_get"), (attr, &buf))?;
    Ok(buf.extract::<Vec<i32>>()?)
}

fn checked_flat_len(rows: usize, components: usize, what: &str) -> Result<usize> {
    rows.checked_mul(components)
        .ok_or_else(|| BlError::ValueError(format!("{what} value count overflows usize")))
}

fn checked_triangle_index(index: i32, triangle: usize, corner: usize) -> Result<u32> {
    u32::try_from(index).map_err(|_| {
        BlError::ValueError(format!(
            "triangle {triangle} has invalid vertex index {index} at corner {corner}"
        ))
    })
}

fn mesh_positions(mesh: &Mesh, access: SessionAccess<'_, '_>) -> Result<Vec<[f32; 3]>> {
    let py = access.raw_python();
    let vertices = mesh.bind(py).getattr(intern!(py, "vertices"))?;
    let n = vertices.len()?;
    let flat = foreach_get_f32(
        &vertices,
        py,
        Some("co"),
        checked_flat_len(n, 3, "mesh position")?,
    )?;
    Ok(flat.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect())
}

fn mesh_normals(mesh: &Mesh, access: SessionAccess<'_, '_>) -> Result<Vec<[f32; 3]>> {
    let py = access.raw_python();
    let vertices = mesh.bind(py).getattr(intern!(py, "vertices"))?;
    let n = vertices.len()?;
    let flat = foreach_get_f32(
        &vertices,
        py,
        Some("normal"),
        checked_flat_len(n, 3, "mesh normal")?,
    )?;
    Ok(flat.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect())
}

fn mesh_triangles(mesh: &Mesh, access: SessionAccess<'_, '_>) -> Result<Vec<[u32; 3]>> {
    let py = access.raw_python();
    let bound = mesh.bind(py);
    // Populate `loop_triangles` (a no-op if already current).
    bound.call_method0(intern!(py, "calc_loop_triangles"))?;
    let tris = bound.getattr(intern!(py, "loop_triangles"))?;
    let n = tris.len()?;
    let flat = foreach_get_i32(&tris, py, "vertices", checked_flat_len(n, 3, "triangle")?)?;
    flat.chunks_exact(3)
        .enumerate()
        .map(|(triangle, c)| {
            let mut indices = [0_u32; 3];
            for (corner, &index) in c.iter().enumerate() {
                indices[corner] = checked_triangle_index(index, triangle, corner)?;
            }
            Ok(indices)
        })
        .collect()
}

fn mesh_polygon_indices(mesh: &Mesh, access: SessionAccess<'_, '_>) -> Result<Vec<Vec<u32>>> {
    let py = access.raw_python();
    let polygons = mesh.bind(py).getattr(intern!(py, "polygons"))?;
    let mut faces = Vec::new();
    for polygon in polygons.try_iter()? {
        let indices: Vec<u32> = polygon?.getattr(intern!(py, "vertices"))?.extract()?;
        faces.push(indices);
    }
    Ok(faces)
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

    #[test]
    fn geometry_lengths_are_checked_before_bulk_reads() {
        assert_eq!(checked_flat_len(4, 3, "position").unwrap(), 12);
        assert!(checked_flat_len(usize::MAX, 3, "position").is_err());
    }

    #[test]
    fn triangle_indices_reject_negative_values() {
        assert!(checked_triangle_index(-1, 0, 0).is_err());
        assert_eq!(
            checked_triangle_index(i32::MAX, 0, 0).unwrap(),
            i32::MAX as u32
        );
    }
}
