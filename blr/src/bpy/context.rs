//! Bindings for [`bpy.context`](https://docs.blender.org/api/latest/bpy.context.html).
//!
//! Tier 1: the RNA-backed members present on the generated `blr_sys` `Context` type are exposed
//! as thin wrappers delegating to [`blr_sys::bpy::types::ContextMethods`] (also re-exported here
//! so callers may use it directly). Tier 2: the ~98 members populated dynamically per editor
//! area / mode that are absent from the RNA `Context` live in [`super::context_manifest`].
use crate::result::Result;
use blr_sys::bpy::types::{
    Area, AssetRepresentation, BlendData, Collection, Context, Context_mode, Depsgraph, GizmoGroup,
    LayerCollection, Preferences, Region, RegionView3D, Scene, Screen, Space, ToolSettings,
    ViewLayer, Window, WindowManager, WorkSpace,
};
use pyo3::{intern, prelude::*};

// Re-exported so its inherited accessors are available to callers (and to the wrappers below).
pub use blr_sys::bpy::types::ContextMethods;

/// Borrows the generated `bpy.context` newtype.
pub fn context(py: Python<'_>) -> Result<Context> {
    Ok(blr_sys::bpy::context(py)?)
}

macro_rules! tier1 {
    ($fn:ident, $ty:ty) => {
        #[doc = concat!("`bpy.context.", stringify!($fn), "` (RNA-backed).")]
        pub fn $fn(py: Python) -> Result<$ty> {
            Ok(blr_sys::bpy::context(py)?.$fn(py)?)
        }
    };
}

tier1!(window_manager, WindowManager);
tier1!(window, Window);
tier1!(workspace, WorkSpace);
tier1!(screen, Screen);
tier1!(area, Area);
tier1!(space_data, Space);
tier1!(region, Region);
tier1!(region_popup, Region);
tier1!(region_data, RegionView3D);
tier1!(gizmo_group, GizmoGroup);
tier1!(asset, AssetRepresentation);
tier1!(blend_data, BlendData);
tier1!(scene, Scene);
tier1!(view_layer, ViewLayer);
tier1!(engine, String);
tier1!(collection, Collection);
tier1!(layer_collection, LayerCollection);
tier1!(tool_settings, ToolSettings);
tier1!(preferences, Preferences);
tier1!(mode, Context_mode);

/// Evaluates and returns the current dependency graph.
pub fn evaluated_depsgraph_get(py: Python) -> Result<Depsgraph> {
    Ok(blr_sys::bpy::context(py)?.evaluated_depsgraph_get(py)?)
}

/// Returns the bound `bpy.context.temp_override` callable (a Python method, not an RNA property).
///
/// Call it with the override keyword dict and drive `__enter__`/`__exit__` — see
/// [`crate::types::temp_override::TempOverride`].
pub(crate) fn fn_temp_override(py: Python<'_>) -> Result<Bound<'_, PyAny>> {
    Ok(py
        .import(intern!(py, "bpy"))?
        .getattr(intern!(py, "context"))?
        .getattr(intern!(py, "temp_override"))?)
}
