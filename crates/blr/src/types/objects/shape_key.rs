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
//! fn main() -> blr::BlResult<()> {
//!     let session = BlenderSession::initialize()?;
//!     let _blend = BlendProject::empty(&session)?;
//!     session
//!         .with_python(|access| {
//!             let cube = Object::new_mesh_primitive_cube(
//!                 access,
//!                 1.0,
//!                 true,
//!                 [0.0; 3],
//!                 [0.0; 3],
//!                 [1.0; 3],
//!             )?;
//!             let _basis = cube.add_shape_key(access, "Basis", false)?;
//!             let morph = cube.add_shape_key(access, "Morph", false)?;
//!             let positions = morph.positions(access)?;
//!             // Lift every vertex by one unit along Z.
//!             let lifted: Vec<[f32; 3]> = positions
//!                 .iter()
//!                 .map(|p| [p[0], p[1], p[2] + 1.0])
//!                 .collect();
//!             morph.set_positions(access, &lifted)?;
//!             // `set_value` is an explicit generated-layer operation.
//!             let py = access.raw_python();
//!             morph.set_value(py, 1.0)?;
//!             Ok(())
//!         })?;
//!     Ok(())
//! }
//! ```
use blr_sys::PyObjectBase;
use blr_sys::bpy::types::ShapeKey;
use pyo3::intern;
use pyo3::types::PyAnyMethods;

use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::utils::python_helpers;

fn validate_positions(positions: &[[f32; 3]]) -> Result<()> {
    for (vertex, position) in positions.iter().enumerate() {
        for (component, value) in position.iter().enumerate() {
            if !value.is_finite() {
                return Err(BlError::ValueError(format!(
                    "shape-key position at vertex {vertex}, component {component} must be finite"
                )));
            }
        }
    }
    Ok(())
}

/// Per-vertex position operations for the generated [`ShapeKey`] newtype.
pub trait ShapeKeyExt: Sized {
    /// Sets this key's per-vertex positions (`shape_key.data.foreach_set("co", …)`). `positions`
    /// must have one entry per mesh vertex and finite coordinates; invalid input returns
    /// [`BlError::ValueError`] before Blender is mutated.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] when `positions.len()` differs from the key's vertex count,
    /// a coordinate is not finite, or the value count overflows `usize`. Python exceptions from
    /// reading `data`, building the buffer or the dispatched `foreach_set` are propagated; a
    /// dispatched call invalidates evaluated-mesh reservations even when it fails.
    fn set_positions(&self, access: SessionAccess<'_, '_>, positions: &[[f32; 3]]) -> Result<()>;

    /// This key's per-vertex positions (`shape_key.data.foreach_get("co", …)`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if the value count overflows `usize`, `foreach_get`
    /// returns a buffer of the wrong length, or the result cannot be allocated. Python exceptions
    /// from reading `data` or calling `foreach_get` are propagated.
    fn positions(&self, access: SessionAccess<'_, '_>) -> Result<Vec<[f32; 3]>>;
}

impl ShapeKeyExt for ShapeKey {
    fn set_positions(&self, access: SessionAccess<'_, '_>, positions: &[[f32; 3]]) -> Result<()> {
        let py = access.checked_python()?;
        let data = self.bind(py).getattr(intern!(py, "data"))?;
        let n = data.len()?;
        if positions.len() != n {
            return Err(BlError::ValueError(format!(
                "expected {n} position(s) (one per vertex), got {}",
                positions.len()
            )));
        }
        validate_positions(positions)?;
        let flat_len = n.checked_mul(3).ok_or_else(|| {
            BlError::ValueError("shape-key position value count overflows usize".to_owned())
        })?;
        let flat = python_helpers::flatten(positions);
        debug_assert_eq!(flat.len(), flat_len);
        let flat = python_helpers::native_f32_array(py, &flat)?;
        let result = crate::types::objects::mesh_geometry::fenced(|| {
            data.call_method1(intern!(py, "foreach_set"), ("co", flat))
        });
        result?;
        Ok(())
    }

    fn positions(&self, access: SessionAccess<'_, '_>) -> Result<Vec<[f32; 3]>> {
        let py = access.checked_python()?;
        let data = self.bind(py).getattr(intern!(py, "data"))?;
        let n = data.len()?;
        let flat_len = n.checked_mul(3).ok_or_else(|| {
            BlError::ValueError("shape-key position value count overflows usize".to_owned())
        })?;
        let flat = python_helpers::foreach_get_f32(&data, py, Some("co"), flat_len)?;
        Ok(flat.as_chunks::<3>().0.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::validate_positions;
    use crate::error::BlError;

    #[test]
    fn shape_key_positions_require_finite_coordinates() {
        assert!(validate_positions(&[[0.0, -1.0, f32::MAX]]).is_ok());
        for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(matches!(
                validate_positions(&[[0.0, value, 1.0]]),
                Err(BlError::ValueError(message)) if message.contains("vertex 0, component 1")
            ));
        }
    }
}
