//! Ergonomics for the generated [`ViewLayer`] newtype.
use crate::{bpy, result::Result};
use blr_sys::bpy::types::ViewLayer;
use pyo3::{intern, prelude::*, types::PyDict};

// Re-exported so callers get the generated RNA accessors (objects, name, ...) in scope.
pub use blr_sys::bpy::types::ViewLayerMethods;

/// Ergonomic extension methods for [`ViewLayer`].
pub trait ViewLayerExt: Sized {
    /// Adds a new (empty-of-overrides) view layer to the active scene and returns it.
    fn new(py: Python) -> Result<Self>;
    /// Adds a new view layer copied from the active one.
    fn new_copy(py: Python) -> Result<ViewLayer>;
    /// Adds a new, empty view layer.
    fn new_empty(py: Python) -> Result<ViewLayer>;
    /// Reads the `use` property (a Rust keyword, so not a generated trait getter).
    fn r#use(&self, py: Python) -> Result<bool>;
    /// Writes the `use` property.
    fn set_use(&self, py: Python, value: bool) -> Result<()>;
    /// Enables (or disables) the render passes most useful as observation channels in one call:
    /// depth (`use_pass_z`), surface `use_pass_normal`, and `use_pass_object_index` (segmentation
    /// keyed by each object's `pass_index`).
    fn set_observation_passes(
        &self,
        py: Python,
        depth: bool,
        normal: bool,
        object_index: bool,
    ) -> Result<()>;
}

fn add_view_layer(py: Python, kind: &str) -> Result<ViewLayer> {
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "type"), kind)?;
    bpy::ops_call(py, "scene", "view_layer_add", &kwargs)?;
    bpy::context::view_layer(py)
}

impl ViewLayerExt for ViewLayer {
    fn new(py: Python) -> Result<ViewLayer> {
        add_view_layer(py, "NEW")
    }

    fn new_copy(py: Python) -> Result<ViewLayer> {
        add_view_layer(py, "COPY")
    }

    fn new_empty(py: Python) -> Result<ViewLayer> {
        add_view_layer(py, "EMPTY")
    }

    fn r#use(&self, py: Python) -> Result<bool> {
        Ok(self.bind(py).getattr(intern!(py, "use"))?.extract()?)
    }

    fn set_use(&self, py: Python, value: bool) -> Result<()> {
        self.bind(py).setattr(intern!(py, "use"), value)?;
        Ok(())
    }

    fn set_observation_passes(
        &self,
        py: Python,
        depth: bool,
        normal: bool,
        object_index: bool,
    ) -> Result<()> {
        self.set_use_pass_z(py, depth)?;
        self.set_use_pass_normal(py, normal)?;
        self.set_use_pass_object_index(py, object_index)?;
        Ok(())
    }
}
