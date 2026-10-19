//! Idiomatic Rust bindings for [Blender](https://www.blender.org)'s Python API (`bpy`).
//!
//! # Crate split
//!
//! `blr` is the hand-written idiomatic layer. The raw generated bindings live in the companion
//! crate [`blr_sys`](https://crates.io/crates/blr_sys). Most users only need `blr`; `blr_sys`
//! is re-exported for advanced access to the generated getter/setter traits.
//!
//! # Installation
//!
//! This checkout targets `blr = "0.2.0"`. During release preparation, use a local checkout
//! instead. Adding the crate does not install Blender.
//! The repository's [Docker setup](https://github.com/AndrejOrsula/blr#docker) builds the pinned
//! runtime and configures the interpreter and library paths together.
//!
//! # Requirements
//!
//! The runtime activation guard requires `CPython` 3.10 or newer and exactly Blender 5.2.0's
//! `bpy` module. This guard does not qualify every accepted Python version; the repository
//! documents the tested source-built and wheel environments. `pyo3` links against the selected
//! interpreter; adding the crate does not install Blender.
//! Use [`BlenderSession`] to initialize and validate the process-lifetime runtime. A session is
//! owner-thread-bound and is never finalized or reset in-process; start a separate process for a
//! fresh Blender runtime.
//!
//! # Features
//!
#![cfg_attr(
    feature = "glam",
    doc = "- **`glam`** — enables [`math::glam_conv`] with `glam` (f64) conversion helpers for vectors, quaternions, and matrices."
)]
#![cfg_attr(
    not(feature = "glam"),
    doc = "- **`glam`** — enables `math::glam_conv` with `glam` (f64) conversion helpers for vectors, quaternions, and matrices."
)]
//! - **`python`** — retained as a compatibility marker for existing build commands. The
//!   Blender/Python runtime is always required, so this feature does not change the dependency
//!   graph.
//!
//! # Facade tiers
//!
//! - The recommended hand-written tier lives in named modules such as [`types`], [`project`],
//!   [`import`], and [`export`]. The pre-release API may change.
//! - The convenience tier is the existing crate-root reexports and [`prelude`].
//! - The explicit escape hatch is [`raw`], which groups generated `blr_sys`, `PyO3`, and dynamic
//!   [`bpy`] access. Root-level `blr_sys`, `pyo3`, and `bpy` paths remain available for compatibility.
//!   The prelude also retains generated property traits. Their methods take a raw Python token;
//!   importing them does not give them the hand layer's session or document checks.
//!
//! # Example
//!
//! ```no_run
//! use blr::prelude::*;
//! use blr::types::Object;
//!
//! fn main() -> BlResult<()> {
//!     let session = BlenderSession::initialize()?;
//!     let project = BlendProject::empty(&session)?;
//!     session.with_python(|access| {
//!         Object::new_mesh_primitive(
//!             access,
//!             MeshPrimitive::Cube { size: 1.0, calc_uvs: true },
//!             PrimitivePlacement::default(),
//!         )?;
//!         Ok(())
//!     })?;
//!     project.save("scene.blend")?;
//!     Ok(())
//! }
//! ```
#![cfg_attr(docsrs, feature(doc_cfg))]
#![warn(missing_docs)]
pub mod bmesh;
pub mod bpy;
pub mod domain;
pub mod enums;
pub mod export;
pub mod gltf;
pub mod import;
pub mod library;
pub mod math;
pub mod observation;
/// Measurement seams for the `BLR-PERF-*` program.
///
/// Compiled only under `--cfg blr_perf_probe`; never part of an ordinary build or the package.
#[cfg(blr_perf_probe)]
#[doc(hidden)]
pub mod perf;
pub mod project;
/// Explicit escape hatch for generated bindings, `PyO3`, and dynamic `bpy` helpers.
///
/// Prefer the hand-written modules for application code. These reexports expose implementation
/// details whose compatibility follows their upstream crates and Blender's Python API.
pub mod raw {
    pub use crate::bpy;
    pub use crate::{blr_sys, pyo3};
}
pub mod runtime;
pub mod types;
pub mod utils;

/// Common hand-layer items and compatibility imports for generated Blender properties.
///
/// Checked extension methods take [`SessionAccess`]. Generated `*Methods`
/// traits and dynamic [`bpy`] helpers use raw Python access and retain the limits of
/// that tier. For selective imports, keep checked traits under [`types`] and import
/// a generated property trait explicitly, for example
/// `blr::raw::blr_sys::bpy::types::IDMethods` for generated ID properties such as `name`.
pub mod prelude {
    pub use crate::bmesh::{
        Affect, BMesh, BMeshScope, BmGeom, BmVert, DeleteContext, NgonMethod, QuadMethod,
    };
    pub use crate::bpy;
    pub use crate::domain::{OperatorArguments, OperatorId, OperatorRequest, OperatorValue};
    pub use crate::enums::{OriginCenter, OriginType};
    pub use crate::error::BlError;
    pub use crate::project::BlendProject;
    pub use crate::result::BlResult;
    pub use crate::runtime::{
        BlenderOperatorExecutor, BlenderSession, OperatorExecutor, SessionAccess,
    };
    pub use crate::types::{
        Armature, Attribute, Attribute_data_type, Attribute_domain, BezierPoint, Bone, BoneSpec,
        CameraExt, ClothCollisionSettings, ClothModifier, ClothSettings, ClothSpec, CollectionExt,
        CollisionSettings, CollisionSpec, Constraint_type, ConstraintExt, CurveExt, Depsgraph,
        EditBone, EvaluatedMesh, FieldSettings, FieldSettings_shape, FieldSettings_type,
        FluidDomainSettings, FluidDomainSettings_cache_type, FluidDomainSettings_domain_type,
        FluidDomainSpec, FluidEffectorSettings, FluidEffectorSettings_effector_type,
        FluidEffectorSpec, FluidFlowSettings, FluidFlowSettings_flow_behavior,
        FluidFlowSettings_flow_type, FluidFlowSpec, FluidModifier, FluidModifier_fluid_type,
        ForceFieldSpec, GeometryNodeClosureToListExt, GeometryNodeRepeatInputExt,
        GeometryNodeRepeatOutputExt, GeometryNodeSimulationInputExt,
        GeometryNodeSimulationOutputExt, IdExt, Image, ImageExt, ImageFormatSettings_file_format,
        Key, Light_type, LightExt, MaterialExt, MeshAttributeExt, MeshExt, MeshGeometryExt,
        MeshPrimitive, MeshPrimitivesExt, Modifier_type, ModifierExt, NodeClosureInputExt,
        NodeClosureOutputExt, NodeCombineBundleExt, NodeEvaluateClosureExt, NodeExt,
        NodeItemCollection, NodeItemKey, NodeSeparateBundleExt, NodeTreeClosureExt, NodeTreeExt,
        NodeTreeInterfaceExt, NodeTreeInterfaceSocket_attribute_domain,
        NodeTreeInterfaceSocket_default_input, NodeTreeInterfaceSocketExt, NodeTreeNewExt,
        NodeTreeRepeatExt, NodeTreeSimulationExt, NodesModifier_bake_target,
        NodesModifierBake_bake_mode, NodesModifierBake_bake_target, NodesModifierExt, NurbsOptions,
        Object, Object_mode, Object_rotation_mode, ObjectExt, ObjectPhysicsExt,
        ObjectPrimitivesExt, ParticleSettings, ParticleSettings_emit_from,
        ParticleSettings_physics_type, ParticleSettings_render_type, ParticleSettings_type,
        ParticleSpec, ParticleSystem, Pose, PoseBone, PoseBoneExt, PrimitiveFill,
        PrimitivePlacement, RigidBodyConstraint, RigidBodyConstraint_type, RigidBodyConstraintSpec,
        RigidBodyObject, RigidBodyObject_collision_shape, RigidBodyObject_mesh_source,
        RigidBodyObject_type, RigidBodySpec, RigidBodyWorld, SceneExt, ShapeKey, ShapeKeyExt,
        SimulationStateItem_attribute_domain, SocketItemType, SoftBodySettings, SoftBodySpec,
        StructureType, TempOverride, TextCurveExt, TorusRadii, VertexGroup, VertexGroupAssign,
        VertexGroupExt, VertexGroups, ViewLayerExt, WorldExt,
    };
    // Generated per-type method traits (the getters/setters) for the safe newtypes the ergonomics
    // above hand back. Dynamic node-item collections are deliberately omitted: their generated
    // wrappers are raw-tier values, while `NodeItemCollection`/`NodeItemKey` provide the safe
    // generation-checked surface.
    pub use crate::utils::{
        requirements::verify_bpy_requirements,
        thread_safety::{bpy_thread_id, is_current_thread_bpy_safe},
        version::{bpy_version, bpy_version_major, bpy_version_minor, bpy_version_patch},
    };
    pub use blr_sys::PyTypeMarker;
    pub use blr_sys::bpy::types::{
        ActionConstraintMethods, AreaLightMethods, ArmatureConstraintMethods, ArrayModifierMethods,
        AttributeMethods, BevelModifierMethods, BlendDataMethods, BoneMethods,
        BooleanModifierMethods, CameraMethods, CameraSolverConstraintMethods, CastModifierMethods,
        ChildOfConstraintMethods, ClampToConstraintMethods, ClothCollisionSettingsMethods,
        ClothModifierMethods, ClothSettingsMethods, CollectionMethods, CollisionSettingsMethods,
        CompositorNodeGroupMethods, CompositorNodeTreeMethods, ConstraintMethods,
        CopyLocationConstraintMethods, CopyRotationConstraintMethods, CopyScaleConstraintMethods,
        CopyTransformsConstraintMethods, CurveMethods, DampedTrackConstraintMethods,
        DecimateModifierMethods, DisplaceModifierMethods, FieldSettingsMethods,
        FloorConstraintMethods, FluidDomainSettingsMethods, FluidEffectorSettingsMethods,
        FluidFlowSettingsMethods, FluidModifierMethods, FollowPathConstraintMethods,
        FollowTrackConstraintMethods, GeometryAttributeConstraintMethods, GeometryNodeGroupMethods,
        GeometryNodeRepeatInputMethods, GeometryNodeSimulationInputMethods,
        GeometryNodeTreeMethods, IDMethods, ImageMethods, KeyMethods, KinematicConstraintMethods,
        LayerCollectionMethods, LightMethods, LimitDistanceConstraintMethods,
        LimitLocationConstraintMethods, LimitRotationConstraintMethods,
        LimitScaleConstraintMethods, LockedTrackConstraintMethods, MaintainVolumeConstraintMethods,
        MaterialMethods, MeshMethods, MirrorModifierMethods, ModifierMethods,
        NodeClosureInputMethods, NodeGetBundleItemMethods, NodeLinkMethods, NodeLinksMethods,
        NodeMethods, NodeSocketBoolMethods, NodeSocketColorMethods, NodeSocketFloatFactorMethods,
        NodeSocketFloatMethods, NodeSocketIntMethods, NodeSocketMethods, NodeSocketStringMethods,
        NodeSocketVectorMethods, NodeStoreBundleItemMethods, NodeTreeInterfaceMethods,
        NodeTreeInterfaceSocketMethods, NodeTreeMethods, NodesMethods, NodesModifierBakeMethods,
        NodesModifierMethods, ObjectMethods, ObjectSolverConstraintMethods,
        ParticleSettingsMethods, ParticleSystemMethods, PivotConstraintMethods, PointLightMethods,
        PoseBoneMethods, PoseMethods, RemeshModifierMethods, RigidBodyConstraintMethods,
        RigidBodyObjectMethods, RigidBodyWorldMethods, SceneMethods, ShaderNodeGroupMethods,
        ShaderNodeTreeMethods, ShapeKeyMethods, ShrinkwrapConstraintMethods,
        ShrinkwrapModifierMethods, SimpleDeformModifierMethods, SoftBodySettingsMethods,
        SolidifyModifierMethods, SplineIKConstraintMethods, SpotLightMethods,
        StretchToConstraintMethods, SubsurfModifierMethods, SunLightMethods, TextCurveMethods,
        TextureNodeTreeMethods, TrackToConstraintMethods, TransformCacheConstraintMethods,
        TransformConstraintMethods, VertexGroupMethods, VertexGroupsMethods, ViewLayerMethods,
        WaveModifierMethods, WeldModifierMethods, WireframeModifierMethods, WorldMethods,
    };
    pub use blr_sys::{PyCollection, PyObjectBase};
    pub use pyo3;
}

pub use blr_sys;
// Re-export the math backends whose types appear in public signatures (e.g.
// `ObjectExt::rotate_quaternion` takes `nalgebra::UnitQuaternion`), so downstream crates can
// name them without carrying a version-matched dependency of their own.
#[cfg(feature = "glam")]
#[cfg_attr(docsrs, doc(cfg(feature = "glam")))]
pub use glam;
pub use nalgebra;
// Re-export pyo3 so downstream crates inherit the exact version and the
// abi3 / no-auto-initialize contract without declaring their own dependency.
pub use pyo3;
// Re-export semver because `bpy_version` exposes `semver::Version` in its public signature.
pub use semver;
// Re-export derive_builder because the public `BlError` API exposes its
// `UninitializedFieldError` payload.
pub use derive_builder;

pub use bmesh::{Affect, BMesh, BMeshScope, BmGeom, BmVert, DeleteContext, NgonMethod, QuadMethod};
pub use enums::*;
pub use project::BlendProject;
pub use runtime::{BlenderSession, SessionAccess};
pub use types::*;
pub(crate) use utils::macros;
pub use utils::version::{bpy_version, bpy_version_major, bpy_version_minor, bpy_version_patch};
pub use utils::{
    error::{self, BlError},
    result::{self, BlResult},
    thread_safety,
};

// Compile-gates the package and checkout README examples. `build.rs` stages both files in OUT_DIR;
// the checkout README is empty in extracted archives, where that repository-only file is absent.
// These items exist only while rustdoc collects doctests, so neither README appears in rendered
// crate documentation or normal builds.
#[cfg(doctest)]
#[doc = include_str!(concat!(env!("OUT_DIR"), "/README.md"))]
struct PackageReadmeDoctests;

#[cfg(doctest)]
#[doc = include_str!(concat!(env!("OUT_DIR"), "/ROOT_README.md"))]
struct RootReadmeDoctests;
