//! Scene-related type aliases (repointed at the generated `blr_sys` newtypes) and ergonomics.
pub mod scene_ext;
pub mod view_layer;
pub mod world;

pub use scene_ext::{ImageFormatSettings_file_format, SceneExt};
pub use view_layer::ViewLayerExt;
pub use world::WorldExt;

// Repointed at the generated `blr_sys` newtypes (previously `&'py PyAny` aliases).
pub use blr_sys::bpy::types::{
    RigidBodyWorld, RigidBodyWorldMethods, Scene, Screen, SpaceView3D, ViewLayer, Window, World,
};
