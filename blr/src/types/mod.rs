//! Idiomatic wrappers around Blender [types](https://docs.blender.org/api/latest/bpy.types.html).
//!
//! The raw per-type newtypes, trait hierarchy, collections, modifiers, nodes and materials are
//! generated into the sibling `blr_sys` crate. This module re-exports the relevant generated
//! newtypes and adds the hand-authored ergonomics that survive the migration as extension traits.
pub mod material;
pub mod objects;
pub mod scene;
pub mod temp_override;

pub use material::{Material, MaterialExt};
pub use objects::{
    Camera, CameraExt, Camera_type, Light, LightExt, Mesh, MeshExt, MeshPrimitivesExt, Object,
    ObjectExt, ObjectPrimitivesExt,
};
pub use scene::{
    ImageFormatSettings_file_format, Scene, SceneExt, Screen, SpaceView3D, ViewLayer, ViewLayerExt,
    Window, World, WorldExt,
};
pub use temp_override::TempOverride;
