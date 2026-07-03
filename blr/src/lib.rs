//! Rust bindings for the Python API of Blender.
#![cfg_attr(docsrs, feature(doc_cfg))]
// PORT (pyo3 0.29 + blr_sys): modules are re-enabled chunk-by-chunk as they are ported.
pub mod bmesh;
pub mod bpy;
pub mod enums;
pub mod export;
pub mod import;
pub mod math;
pub mod project;
pub mod types;
pub mod utils;

/// Prelude module for the blr crate that re-exports the most commonly used items.
pub mod prelude {
    pub use crate::bmesh::{Affect, BMesh, BmGeom, BmVert, DeleteContext, NgonMethod, QuadMethod};
    pub use crate::bpy;
    pub use crate::error::BlError;
    pub use crate::project::BlendProject;
    pub use crate::result::BlResult;
    pub use crate::types::{
        BezierPoint, CameraExt, ConstraintExt, CurveExt, LightExt, MaterialExt, MeshExt,
        MeshPrimitivesExt, ModifierExt, ObjectExt, ObjectPrimitivesExt, SceneExt, TextCurveExt,
        ViewLayerExt, WorldExt,
    };
    // Generated per-type method traits (the getters/setters) for the newtypes the ergonomics
    // above hand back, so `use blr::prelude::*` makes the full generated API usable on an obtained
    // newtype without importing from `blr_sys`. `IDMethods`/`PyObjectBase` are the shared
    // supertraits (inherited `name`, the checked `downcast`, ...).
    pub use crate::utils::{
        thread_safety::{bpy_thread_id, is_current_thread_bpy_safe},
        version::{bpy_version, bpy_version_major, bpy_version_minor, bpy_version_patch},
    };
    pub use blr_sys::bpy::types::{
        AreaLightMethods, ArrayModifierMethods, BevelModifierMethods, CameraMethods,
        ChildOfConstraintMethods, ConstraintMethods, CopyLocationConstraintMethods,
        CopyRotationConstraintMethods, CurveMethods, FollowPathConstraintMethods, IDMethods,
        LightMethods, LimitLocationConstraintMethods, MaterialMethods, MeshMethods,
        MirrorModifierMethods, ModifierMethods, ObjectMethods, PointLightMethods, SceneMethods,
        SolidifyModifierMethods, SpotLightMethods, SubsurfModifierMethods, SunLightMethods,
        TextCurveMethods, TrackToConstraintMethods, ViewLayerMethods, WorldMethods,
    };
    pub use blr_sys::PyObjectBase;
}

pub use bmesh::{Affect, BMesh, BmGeom, BmVert, DeleteContext, NgonMethod, QuadMethod};
pub use enums::*;
pub use project::BlendProject;
pub use types::*;
pub(crate) use utils::macros;
pub use utils::{
    error::{self, BlError},
    result::{self, BlResult},
    thread_safety,
};
