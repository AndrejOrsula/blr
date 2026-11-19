//! Scene-related type re-exports and ergonomic extension traits.
pub mod scene_ext;
pub mod view_layer;
pub mod world;

pub use scene_ext::{ImageFormatSettings_file_format, SceneExt};
pub use view_layer::{ViewLayerExt, ViewLayerPasses};
pub use world::WorldExt;

// Repointed at the generated `blr_sys` newtypes (previously `&'py PyAny` aliases).
pub use blr_sys::bpy::types::{
    RigidBodyWorld, RigidBodyWorldMethods, Scene, Screen, SpaceView3D, ViewLayer, Window, World,
};
