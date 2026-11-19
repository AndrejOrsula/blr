//! Mesh primitive constructors configured by [`MeshPrimitive`].
//! [`MeshPrimitivesExt`] adds primitives to meshes; [`ObjectPrimitivesExt`] creates primitive objects.

pub mod inputs;
pub mod mesh;

pub use inputs::{MeshPrimitive, PrimitiveFill, PrimitivePlacement, TorusRadii};
pub use mesh::{MeshPrimitivesExt, ObjectPrimitivesExt, PrimitiveUvs};
