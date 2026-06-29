//! Object newtypes (re-exported from `blr_sys`) and their hand ergonomics.
//!
//! The per-subtype object newtypes and the `Object` -> subtype downcasts are provided generically
//! by `blr_sys` (`PyObjectBase::downcast::<T>()`). Surviving hand ergonomics live in
//! [`object`], [`mesh`] and [`primitives`], implemented as extension traits over the generated
//! [`Object`] / [`Mesh`] newtypes.
pub mod mesh;
pub mod object;
pub mod primitives;

pub use blr_sys::bpy::types::{Mesh, Object};
pub use mesh::MeshExt;
pub use object::ObjectExt;
pub use primitives::{MeshPrimitivesExt, ObjectPrimitivesExt};
