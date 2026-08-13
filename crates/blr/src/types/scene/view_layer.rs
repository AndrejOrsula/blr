//! Ergonomics for the generated [`ViewLayer`] newtype.
use crate::{bpy, error::BlError, result::Result, runtime::SessionAccess};
use blr_sys::bpy::types::ViewLayer;
use pyo3::{intern, prelude::*, types::PyDict};

// Re-exported so callers get the generated RNA accessors (objects, name, ...) in scope.
pub use blr_sys::bpy::types::ViewLayerMethods;

/// Ergonomic extension methods for [`ViewLayer`].
pub trait ViewLayerExt: Sized {
    /// Adds a new (empty-of-overrides) view layer to the active scene and returns it.
    fn new(access: SessionAccess<'_, '_>) -> Result<Self>;
    /// Adds a new view layer copied from the active one.
    fn new_copy(access: SessionAccess<'_, '_>) -> Result<ViewLayer>;
    /// Adds a new, empty view layer.
    fn new_empty(access: SessionAccess<'_, '_>) -> Result<ViewLayer>;
    /// Enables (or disables) the render passes most useful as observation channels in one call:
    /// depth (`use_pass_z`), surface `use_pass_normal`, and `use_pass_object_index` (segmentation
    /// keyed by each object's `pass_index`).
    fn set_observation_passes(
        &self,
        access: SessionAccess<'_, '_>,
        depth: bool,
        normal: bool,
        object_index: bool,
    ) -> Result<()>;
}

fn add_view_layer(access: SessionAccess<'_, '_>, kind: &str) -> Result<ViewLayer> {
    let py = access.raw_python();
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "type"), kind)?;
    bpy::ops_call(py, "scene", "view_layer_add", &kwargs)?;
    // `view_layer_add` makes the new layer active, so an absent context view layer here means
    // the operator did not deliver.
    bpy::context::view_layer(py)?.ok_or_else(|| {
        BlError::ValueError("view_layer_add did not leave a view layer in the context".to_string())
    })
}

impl ViewLayerExt for ViewLayer {
    fn new(access: SessionAccess<'_, '_>) -> Result<ViewLayer> {
        add_view_layer(access, "NEW")
    }

    fn new_copy(access: SessionAccess<'_, '_>) -> Result<ViewLayer> {
        add_view_layer(access, "COPY")
    }

    fn new_empty(access: SessionAccess<'_, '_>) -> Result<ViewLayer> {
        add_view_layer(access, "EMPTY")
    }

    fn set_observation_passes(
        &self,
        access: SessionAccess<'_, '_>,
        depth: bool,
        normal: bool,
        object_index: bool,
    ) -> Result<()> {
        let py = access.raw_python();
        self.set_use_pass_z(py, depth)?;
        self.set_use_pass_normal(py, normal)?;
        self.set_use_pass_object_index(py, object_index)?;
        Ok(())
    }
}
