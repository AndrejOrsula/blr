//! Vertex-group ergonomics for the generated [`VertexGroup`] newtype.
//!
//! Vertex groups weight a mesh's vertices for skinning, weighted modifiers, and per-vertex fields.
//! [`crate::ObjectExt::add_vertex_group`] creates a group on an object; [`VertexGroupExt`] assigns
//! and removes weighted vertices and reads a vertex's weight back.
//!
//! `assign`/`remove_vertices` use raw pyo3 because the generated `VertexGroup.add`/`remove` mistype
//! the index parameter as a one-element array (`&[i64; 1]`) and so cannot take many vertices at
//! once; `vertex_weight` maps Blender's "vertex not in group" error to `None`.
//!
//! # Example
//!
//! ```no_run
//! use blr::prelude::*;
//! use blr::Object;
//!
//! fn main() -> BlResult<()> {
//!     let session = BlenderSession::initialize()?;
//!     let _blend = BlendProject::empty(&session)?;
//!     session.with_python(|access| {
//!         let cube = Object::try_new_mesh_primitive_cube(
//!             access,
//!             1.0,
//!             PrimitiveUvs::Generate,
//!             [0.0; 3],
//!             [0.0; 3],
//!             [1.0; 3],
//!         )?;
//!         let group = cube.add_vertex_group(access, "Group")?;
//!         group.assign(access, &[0, 1, 2], 0.5, VertexGroupAssign::Replace)?;
//!         let _w: Option<f64> = group.vertex_weight(access, 0)?;
//!         Ok(())
//!     })?;
//!     Ok(())
//! }
//! ```
use blr_sys::PyObjectBase;
use blr_sys::bpy::types::VertexGroup;
use pyo3::exceptions::PyRuntimeError;
use pyo3::intern;
use pyo3::prelude::{PyErr, Python};
use pyo3::types::PyAnyMethods;

use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::types::objects::mesh_geometry;

const VERTEX_NOT_IN_GROUP: &str = "Vertex not in group";
const BLENDER_VERTEX_NOT_IN_GROUP: &str = "Error: Vertex not in group\n";

fn is_vertex_not_in_group(py: Python<'_>, error: &PyErr) -> bool {
    use pyo3::types::PyStringMethods;
    error.is_instance_of::<PyRuntimeError>(py)
        && error.value(py).str().is_ok_and(|message| {
            matches!(
                message.to_string_lossy().as_ref(),
                VERTEX_NOT_IN_GROUP | BLENDER_VERTEX_NOT_IN_GROUP
            )
        })
}

/// How [`VertexGroupExt::assign`] combines the given weight with a vertex's existing weight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VertexGroupAssign {
    /// Replace the existing weight with the given weight.
    Replace,
    /// Add the given weight to the existing weight (clamped to `1.0`).
    Add,
    /// Subtract the given weight from the existing weight (clamped to `0.0`).
    Subtract,
}

impl VertexGroupAssign {
    fn as_py_name(self) -> &'static str {
        match self {
            Self::Replace => "REPLACE",
            Self::Add => "ADD",
            Self::Subtract => "SUBTRACT",
        }
    }
}

/// Vertex/weight operations for the generated [`VertexGroup`] newtype.
pub trait VertexGroupExt: Sized {
    /// Assigns `indices` to this group with `weight`, combined per `mode`
    /// (`group.add(indices, weight, mode)`). Blender clamps weights to `[0.0, 1.0]`.
    /// Non-finite weights are rejected before calling Blender because its API can store NaN.
    ///
    /// # Errors
    ///
    /// Returns `BlError::ValueError` before mutation if `weight` is not finite.
    /// Returns `BlError::PyError` when Blender's `VertexGroup.add` raises, for example while the
    /// object is in Edit Mode or the group has been removed.
    fn assign(
        &self,
        access: SessionAccess<'_, '_>,
        indices: &[u32],
        weight: f64,
        mode: VertexGroupAssign,
    ) -> Result<()>;

    /// Removes `indices` from this group (`group.remove(indices)`).
    ///
    /// # Errors
    ///
    /// Returns `BlError::PyError` when Blender's `VertexGroup.remove` raises, for example while the
    /// object is in Edit Mode or the group has been removed.
    fn remove_vertices(&self, access: SessionAccess<'_, '_>, indices: &[u32]) -> Result<()>;

    /// This group's weight for vertex `index`, or `None` if the vertex is not in the group.
    /// An out-of-range `index` also reads as `None` (Blender signals both the same way), so a
    /// `Some`/`None` result is not a bounds check.
    ///
    /// Named `vertex_weight` (not `weight`) to avoid shadowing the generated
    /// `VertexGroupMethods::weight` accessor when both traits are in scope via the prelude.
    ///
    /// # Errors
    ///
    /// Returns `BlError::PyError` when `VertexGroup.weight` raises anything other than Blender's
    /// exact "Vertex not in group" `RuntimeError`, or when its result cannot be extracted as `f64`.
    fn vertex_weight(&self, access: SessionAccess<'_, '_>, index: u32) -> Result<Option<f64>>;
}

impl VertexGroupExt for VertexGroup {
    fn assign(
        &self,
        access: SessionAccess<'_, '_>,
        indices: &[u32],
        weight: f64,
        mode: VertexGroupAssign,
    ) -> Result<()> {
        dispatch_assignment(weight, || {
            let py = access.checked_python()?;
            let index_list: Vec<i64> = indices.iter().copied().map(i64::from).collect();
            let result = mesh_geometry::fenced(|| {
                self.bind(py)
                    .call_method1(intern!(py, "add"), (index_list, weight, mode.as_py_name()))
            });
            result?;
            Ok(())
        })
    }

    fn remove_vertices(&self, access: SessionAccess<'_, '_>, indices: &[u32]) -> Result<()> {
        let py = access.checked_python()?;
        let index_list: Vec<i64> = indices.iter().copied().map(i64::from).collect();
        let result = mesh_geometry::fenced(|| {
            self.bind(py)
                .call_method1(intern!(py, "remove"), (index_list,))
        });
        result?;
        Ok(())
    }

    fn vertex_weight(&self, access: SessionAccess<'_, '_>, index: u32) -> Result<Option<f64>> {
        let py = access.checked_python()?;
        match self
            .bind(py)
            .call_method1(intern!(py, "weight"), (i64::from(index),))
        {
            Ok(value) => Ok(Some(value.extract::<f64>()?)),
            // Blender raises RuntimeError("Vertex not in group") for an unweighted vertex.
            Err(err) if is_vertex_not_in_group(py, &err) => Ok(None),
            Err(err) => Err(err.into()),
        }
    }
}

fn dispatch_assignment(weight: f64, dispatch: impl FnOnce() -> Result<()>) -> Result<()> {
    if !weight.is_finite() {
        return Err(BlError::ValueError(
            "vertex group weight must be finite".to_owned(),
        ));
    }
    dispatch()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pyo3::exceptions::PyValueError;

    #[test]
    fn only_the_expected_vertex_group_error_means_absent() {
        Python::initialize();
        Python::try_attach(|py| {
            assert!(
                is_vertex_not_in_group(py, &PyRuntimeError::new_err(VERTEX_NOT_IN_GROUP)),
                "exact vertex group runtime error should mean absent"
            );
            assert!(
                is_vertex_not_in_group(py, &PyRuntimeError::new_err(BLENDER_VERTEX_NOT_IN_GROUP)),
                "blender vertex group runtime error should mean absent"
            );
            assert!(
                !is_vertex_not_in_group(
                    py,
                    &PyRuntimeError::new_err("Error: Vertex not in group\nextra context")
                ),
                "runtime error with extra context should remain distinct"
            );
            assert!(
                !is_vertex_not_in_group(py, &PyRuntimeError::new_err("another Blender failure")),
                "unrelated runtime error should remain distinct"
            );
            assert!(
                !is_vertex_not_in_group(py, &PyValueError::new_err(VERTEX_NOT_IN_GROUP)),
                "matching value error should remain distinct"
            );
        })
        .expect("initialized test interpreter should be attachable");
    }

    #[test]
    fn assignment_rejects_non_finite_weight_before_dispatch() {
        use std::cell::Cell;

        for weight in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let dispatched = Cell::new(false);
            let result = dispatch_assignment(weight, || {
                dispatched.set(true);
                Ok(())
            });
            assert!(
                matches!(result, Err(BlError::ValueError(_))),
                "non-finite weight should return a value error"
            );
            assert!(!dispatched.get(), "non-finite weight reached bpy dispatch");
        }
    }

    #[test]
    fn assignment_preserves_finite_weight_dispatch_for_blender_clamping() {
        use std::cell::Cell;

        for weight in [-2.0, 2.0] {
            let dispatched = Cell::new(false);
            dispatch_assignment(weight, || {
                dispatched.set(true);
                Ok(())
            })
            .expect("finite out-of-range weights remain Blender-clamped");
            assert!(dispatched.get(), "finite weight should reach dispatch");
        }
    }
}
