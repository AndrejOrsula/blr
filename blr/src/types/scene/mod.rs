//! Scene-related type aliases (repointed at the generated `blr_sys` newtypes) and ergonomics.
pub mod view_layer;

pub use view_layer::ViewLayerExt;

// Repointed at the generated `blr_sys` newtypes (previously `&'py PyAny` aliases).
pub use blr_sys::bpy::types::{Scene, Screen, SpaceView3D, ViewLayer, Window, World};
