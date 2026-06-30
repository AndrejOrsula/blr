//! Object newtypes (re-exported from `blr_sys`) and their hand ergonomics.
//!
//! The per-subtype object newtypes and the `Object` -> subtype downcasts are provided generically
//! by `blr_sys` (`PyObjectBase::downcast::<T>()`). Surviving hand ergonomics live in
//! [`object`], [`mesh`] and [`primitives`], implemented as extension traits over the generated
//! [`Object`] / [`Mesh`] newtypes.
pub mod camera;
pub mod light;
pub mod mesh;
pub mod object;
pub mod primitives;

pub use blr_sys::bpy::types::{
    Constraint, Constraint_type, Light_type, Mesh, Modifier, Modifier_type, Object, Object_mode,
    Object_type,
};
pub use camera::{Camera, CameraExt, Camera_type};
pub use light::{AreaLight, Light, LightExt, PointLight, SpotLight, SunLight};
pub use mesh::MeshExt;
pub use object::ObjectExt;
pub use primitives::{MeshPrimitivesExt, ObjectPrimitivesExt};
