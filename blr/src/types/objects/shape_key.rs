//! Shape-key (morph-target) ergonomics for the generated [`ShapeKey`] newtype.
//!
//! A shape key stores an alternate set of per-vertex positions; blending its `value` morphs the
//! mesh from the reference ("Basis") shape toward the key. [`crate::ObjectExt::add_shape_key`]
//! creates a key on an object; [`ShapeKeyExt`] sets and reads its per-vertex positions.
//!
//! Positions are written with `foreach_set` (a Rust slice flows straight in) and read with the
//! `array.array` `foreach_get` fast path (a Rust `Vec` handed to `foreach_get` is not filled in
//! place). The blend `value`/`set_value` and `name` are on the generated
//! [`ShapeKeyMethods`](blr_sys::bpy::types::ShapeKeyMethods) (in the prelude).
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
//!     let _basis = cube.add_shape_key(py, "Basis", false)?;
//!     let morph = cube.add_shape_key(py, "Morph", false)?;
//!     let positions = morph.positions(py)?;
//!     // Lift every vertex by one unit along Z.
//!     let lifted: Vec<[f32; 3]> = positions.iter().map(|p| [p[0], p[1], p[2] + 1.0]).collect();
//!     morph.set_positions(py, &lifted)?;
//!     morph.set_value(py, 1.0)?; // generated ShapeKeyMethods
//!     Ok(())
//! })
//! .unwrap();
//! ```
use blr_sys::bpy::types::ShapeKey;
use pyo3::{intern, prelude::*};

use crate::types::objects::mesh_geometry::foreach_get_f32;
use crate::{error::BlError, result::Result};

/// Per-vertex position operations for the generated [`ShapeKey`] newtype.
pub trait ShapeKeyExt: Sized {
    /// Sets this key's per-vertex positions (`shape_key.data.foreach_set("co", …)`). `positions`
    /// must have one entry per mesh vertex; a length mismatch returns [`BlError::ValueError`].
    fn set_positions(&self, py: Python, positions: &[[f32; 3]]) -> Result<()>;

    /// This key's per-vertex positions (`shape_key.data.foreach_get("co", …)`).
    fn positions(&self, py: Python) -> Result<Vec<[f32; 3]>>;
}

impl ShapeKeyExt for ShapeKey {
    fn set_positions(&self, py: Python, positions: &[[f32; 3]]) -> Result<()> {
        let data = self.bind(py).getattr(intern!(py, "data"))?;
        let n = data.len()?;
        if positions.len() != n {
            return Err(BlError::ValueError(format!(
                "expected {n} position(s) (one per vertex), got {}",
                positions.len()
            )));
        }
        let flat: Vec<f32> = positions.iter().flatten().copied().collect();
        data.call_method1(intern!(py, "foreach_set"), ("co", flat))?;
        Ok(())
    }

    fn positions(&self, py: Python) -> Result<Vec<[f32; 3]>> {
        let data = self.bind(py).getattr(intern!(py, "data"))?;
        let n = data.len()?;
        let flat = foreach_get_f32(&data, py, "co", n * 3)?;
        Ok(flat.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect())
    }
}
