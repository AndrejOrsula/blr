//! Idiomatic wrappers around Blender [types](https://docs.blender.org/api/latest/bpy.types.html).
//!
//! The raw per-type newtypes, trait hierarchy, collections, modifiers, nodes and materials are
//! generated into the sibling `blr_sys` crate. This module re-exports the relevant generated
//! newtypes and adds the hand-authored ergonomics that survive the migration as extension traits.
pub mod objects;
pub mod scene;
pub mod temp_override;

pub use objects::{
    Mesh, MeshExt, MeshPrimitivesExt, Object, ObjectExt, ObjectPrimitivesExt,
};
pub use scene::{Scene, Screen, SpaceView3D, ViewLayer, ViewLayerExt, Window, World};
pub use temp_override::TempOverride;
