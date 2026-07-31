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
//! pyo3::Python::initialize();
//! pyo3::Python::attach(|py| -> BlResult<()> {
//!     let _blend = BlendProject::empty(py)?;
//!     let cube = Object::new_mesh_primitive_cube(py, 1.0, true, [0.0; 3], [0.0; 3], [1.0; 3])?;
//!     let group = cube.add_vertex_group(py, "Group")?;
//!     group.assign(py, &[0, 1, 2], 0.5, VertexGroupAssign::Replace)?;
//!     let _w: Option<f64> = group.vertex_weight(py, 0)?;
//!     Ok(())
//! })
//! .unwrap();
//! ```
use blr_sys::bpy::types::VertexGroup;
use blr_sys::PyObjectBase;
use pyo3::exceptions::PyRuntimeError;
use pyo3::{intern, prelude::*};

use crate::result::Result;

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
    fn assign(
        &self,
        py: Python,
        indices: &[u32],
        weight: f64,
        mode: VertexGroupAssign,
    ) -> Result<()>;

    /// Removes `indices` from this group (`group.remove(indices)`).
    fn remove_vertices(&self, py: Python, indices: &[u32]) -> Result<()>;

    /// This group's weight for vertex `index`, or `None` if the vertex is not in the group.
    /// An out-of-range `index` also reads as `None` (Blender signals both the same way), so a
    /// `Some`/`None` result is not a bounds check.
    ///
    /// Named `vertex_weight` (not `weight`) to avoid shadowing the generated
    /// `VertexGroupMethods::weight` accessor when both traits are in scope via the prelude.
    fn vertex_weight(&self, py: Python, index: u32) -> Result<Option<f64>>;
}

impl VertexGroupExt for VertexGroup {
    fn assign(
        &self,
        py: Python,
        indices: &[u32],
        weight: f64,
        mode: VertexGroupAssign,
    ) -> Result<()> {
        let index_list: Vec<i64> = indices.iter().map(|&i| i as i64).collect();
        self.bind(py)
            .call_method1(intern!(py, "add"), (index_list, weight, mode.as_py_name()))?;
        Ok(())
    }

    fn remove_vertices(&self, py: Python, indices: &[u32]) -> Result<()> {
        let index_list: Vec<i64> = indices.iter().map(|&i| i as i64).collect();
        self.bind(py)
            .call_method1(intern!(py, "remove"), (index_list,))?;
        Ok(())
    }

    fn vertex_weight(&self, py: Python, index: u32) -> Result<Option<f64>> {
        match self
            .bind(py)
            .call_method1(intern!(py, "weight"), (index as i64,))
        {
            Ok(value) => Ok(Some(value.extract::<f64>()?)),
            // Blender raises RuntimeError("Vertex not in group") for an unweighted vertex.
            Err(err) if err.is_instance_of::<PyRuntimeError>(py) => Ok(None),
            Err(err) => Err(err.into()),
        }
    }
}
