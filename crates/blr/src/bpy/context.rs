//! Bindings for [`bpy.context`](https://docs.blender.org/api/latest/bpy.context.html).
//!
//! Tier 1: the RNA-backed members present on the generated `blr_sys` `Context` type are exposed
//! as thin wrappers delegating to [`blr_sys::bpy::types::ContextMethods`] (also re-exported here
//! so callers may use it directly). The nullable pointer members return `Result<Option<T>>` —
//! `Ok(None)` when the member is unset (e.g. `window`/`screen` under `--background`), matching
//! the tier-2 accessors. Tier 2: the ~98 members populated dynamically per editor area / mode
//! that are absent from the RNA `Context` live in [`super::context_manifest`].
use crate::foundation::result::Result;
use blr_sys::bpy::types::{
    Area, AssetRepresentation, BlendData, Collection, Context, Context_mode, Depsgraph, GizmoGroup,
    LayerCollection, Preferences, Region, RegionView3D, Scene, Screen, Space, ToolSettings,
    ViewLayer, Window, WindowManager, WorkSpace,
};
use pyo3::intern;
use pyo3::prelude::{Bound, PyAny, Python};

// Re-exported so its inherited accessors are available to callers (and to the wrappers below).
use crate::runtime;
use blr_sys::bpy;
pub use blr_sys::bpy::types::ContextMethods;

/// Borrows the generated `bpy.context` newtype.
///
/// # Errors
///
/// Propagates the Python exception raised when `bpy` cannot be imported or `bpy.context` cannot
/// be read.
pub fn context(py: Python<'_>) -> Result<Context> {
    Ok(bpy::context(py)?)
}

macro_rules! tier1 {
    // Nullable RNA pointer accessor: the generated getter lowers the pointer as `Option<T>`, so
    // absence (e.g. `window`/`screen` in `--background`) is a legitimate `Ok(None)` — mirroring
    // the tier-2 `ctx_opt!` accessors in [`super::context_manifest`].
    ($fn:ident, Option<$ty:ty>) => {
        #[doc = concat!("`bpy.context.", stringify!($fn), "` (RNA-backed; unset -> `None`).")]
        ///
        /// # Errors
        ///
        /// Propagates Python exceptions from reading `bpy.context` or this member, or from
        /// converting a set value to the generated type. An unset member is `Ok(None)`.
        pub fn $fn(py: Python<'_>) -> Result<Option<$ty>> {
            Ok(blr_sys::bpy::context(py)?.$fn(py)?)
        }
    };
    ($fn:ident, $ty:ty) => {
        #[doc = concat!("`bpy.context.", stringify!($fn), "` (RNA-backed).")]
        ///
        /// # Errors
        ///
        /// Propagates Python exceptions from reading `bpy.context` or this member, or from
        /// converting its value to the generated type.
        pub fn $fn(py: Python<'_>) -> Result<$ty> {
            Ok(blr_sys::bpy::context(py)?.$fn(py)?)
        }
    };
}

tier1!(window_manager, Option<WindowManager>);
tier1!(window, Option<Window>);
tier1!(workspace, Option<WorkSpace>);
tier1!(screen, Option<Screen>);
tier1!(area, Option<Area>);
tier1!(space_data, Option<Space>);
tier1!(region, Option<Region>);
tier1!(region_popup, Option<Region>);
tier1!(region_data, Option<RegionView3D>);
tier1!(gizmo_group, Option<GizmoGroup>);
tier1!(asset, Option<AssetRepresentation>);
tier1!(blend_data, Option<BlendData>);
tier1!(scene, Option<Scene>);
tier1!(view_layer, Option<ViewLayer>);
tier1!(engine, String);
tier1!(collection, Option<Collection>);
tier1!(layer_collection, Option<LayerCollection>);
tier1!(tool_settings, Option<ToolSettings>);
tier1!(preferences, Option<Preferences>);
tier1!(mode, Context_mode);

/// Evaluates and returns the current dependency graph.
///
/// Evaluating a dirty graph can free evaluated data and run depsgraph handlers, so this
/// invalidates every held evaluated-mesh temporary before and after the call, as the safe
/// operations that update the graph do. Acquire evaluated meshes after obtaining the graph.
///
/// # Errors
///
/// Propagates Python exceptions from reading `bpy.context` or from calling
/// `bpy.context.evaluated_depsgraph_get()`. Also returns
/// [`crate::BlError::DependencyError`] if evaluated-mesh reservation invalidation fails. If the
/// reservation-registry mutex is poisoned, the runtime is marked terminal. Pre-dispatch
/// invalidation failure prevents the Blender call. Final invalidation always runs. If the prior
/// step (pre-dispatch invalidation or the Blender call) and final invalidation both fail, returns
/// [`crate::BlError::PrimaryAndCleanup`] with the prior error as `primary` and final invalidation
/// error as `cleanup`. If the prior step succeeds and only final invalidation fails, returns that
/// invalidation error.
pub fn evaluated_depsgraph_get(py: Python<'_>) -> Result<Depsgraph> {
    let context = bpy::context(py)?;
    runtime::fenced(|| context.evaluated_depsgraph_get(py))
}

/// Returns the bound `bpy.context.temp_override` callable (a Python method, not an RNA property).
///
/// Call it with the override keyword dict and drive `__enter__`/`__exit__` — see
/// [`crate::types::temp_override::TempOverride`].
pub(crate) fn fn_temp_override(py: Python<'_>) -> Result<Bound<'_, PyAny>> {
    use pyo3::types::PyAnyMethods;

    Ok(py
        .import(intern!(py, "bpy"))?
        .getattr(intern!(py, "context"))?
        .getattr(intern!(py, "temp_override"))?)
}
