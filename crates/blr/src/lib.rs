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
//! The runtime activation guard requires `CPython` 3.10 or newer and exactly Blender 5.2.2's
//! `bpy` module ([`blr_sys::BLENDER_VERSION`]). This guard does not qualify every accepted Python
//! version; the repository documents the tested source-built and wheel environments. `pyo3` links
//! against the selected interpreter; adding the crate does not install Blender.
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
//! - The convenience tier is the crate-root re-export list and [`prelude`]. The root names each
//!   re-exported hand-layer item explicitly, with no glob re-exports, so a new item reaches the
//!   root only through a reviewed change to that list. Submodules of [`types`] and [`enums`] are
//!   reachable only through those module paths.
//! - The explicit escape hatch is [`raw`], which groups generated `blr_sys`, `PyO3`, and dynamic
//!   [`bpy`] access. Root-level `blr_sys`, `pyo3`, and `bpy` paths remain available for compatibility.
//!   The prelude also retains generated property traits. Their methods take a raw Python token;
//!   importing them does not give them the hand layer's session or document checks.
//!
//! # Dependency re-exports
//!
//! The crate root re-exports `blr_sys`, `pyo3`, `nalgebra`, `semver`, `derive_builder` and, with
//! the `glam` feature, `glam`, because their types appear in `blr` signatures. Name those types
//! through these aliases instead of a separately version-matched dependency. The aliased versions
//! are part of the `blr` API: a semver-incompatible update of any of them is a breaking `blr`
//! release.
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
pub mod bmesh;
pub mod bpy;
pub mod domain;
pub mod enums;
pub mod export;
mod foundation;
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
    pub use crate::{blr_sys, bpy, pyo3};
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
        Affect, BMesh, BMeshScope, BmGeom, BmVert, BoundaryTear, DeleteContext, ElementCounts,
        FaceSplit, LeftoverVerts, NgonMethod, QuadMethod, SpinCopy,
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
        CollisionSettings, CollisionSpec, Constraint_type, ConstraintExt, CurveExt, DataLayers,
        Depsgraph, EditBone, EvaluatedMesh, FieldSettings, FieldSettings_shape, FieldSettings_type,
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
        ObjectPrimitivesExt, ParentTransform, ParticleSettings, ParticleSettings_emit_from,
        ParticleSettings_physics_type, ParticleSettings_render_type, ParticleSettings_type,
        ParticleSpec, ParticleSystem, Pose, PoseBone, PoseBoneExt, PrimitiveFill,
        PrimitivePlacement, PrimitiveUvs, RigidBodyConstraint, RigidBodyConstraint_type,
        RigidBodyConstraintSpec, RigidBodyObject, RigidBodyObject_collision_shape,
        RigidBodyObject_mesh_source, RigidBodyObject_type, RigidBodySpec, RigidBodyWorld, SceneExt,
        ShapeKey, ShapeKeyExt, ShapeKeySource, SimulationStateItem_attribute_domain,
        SocketItemType, SoftBodySettings, SoftBodySpec, SplineCycle, StructureType, TempOverride,
        TextCurveExt, TorusRadii, VertexGroup, VertexGroupAssign, VertexGroupExt, VertexGroups,
        ViewLayerExt, ViewLayerPasses, WorldExt,
    };
    // Generated per-type method traits (the getters/setters) for the safe newtypes the ergonomics
    // above hand back. Dynamic node-item collections are deliberately omitted: their generated
    // wrappers are raw-tier values, while `NodeItemCollection`/`NodeItemKey` provide the safe
    // generation-checked surface.
    pub use crate::utils::requirements::verify_bpy_requirements;
    pub use crate::utils::thread_safety::{bpy_thread_id, is_current_thread_bpy_safe};
    pub use crate::utils::version::{
        bpy_version, bpy_version_major, bpy_version_minor, bpy_version_patch,
    };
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
    pub use blr_sys::{PyCollection, PyObjectBase, PyTypeMarker};
    pub use pyo3;
}

/// Generated raw bindings whose newtypes and property traits appear in `blr` signatures.
///
/// Its version is part of the `blr` API; see the crate-level dependency re-export policy.
pub use blr_sys;
/// `derive_builder`, whose `UninitializedFieldError` is the payload of
/// [`BlError::BuilderUninitializedFieldError`].
///
/// Its version is part of the `blr` API; see the crate-level dependency re-export policy.
pub use derive_builder;
/// `glam` (f64) math types accepted by the [`math::glam_conv`] helpers.
///
/// Its version is part of the `blr` API; see the crate-level dependency re-export policy.
#[cfg(feature = "glam")]
pub use glam;
/// `nalgebra` math types used in public signatures, for example the
/// `nalgebra::UnitQuaternion` taken by `ObjectExt::rotate_quaternion`.
///
/// Its version is part of the `blr` API; see the crate-level dependency re-export policy.
pub use nalgebra;
/// `PyO3`, re-exported so downstream crates inherit the exact version and the abi3 /
/// no-auto-initialize contract without declaring their own dependency.
///
/// Its version is part of the `blr` API; see the crate-level dependency re-export policy.
pub use pyo3;
/// `semver`, whose `Version` is returned by [`bpy_version`].
///
/// Its version is part of the `blr` API; see the crate-level dependency re-export policy.
pub use semver;

// Convenience re-exports. Each list is explicit, so adding a public item to a hand-layer module
// does not change the crate root. `tests/facade_contract.rs` pins the complete root namespace and
// requires every public `enums`/`types` name to be either listed here or reviewed as module-only.
pub use bmesh::{
    Affect, BMesh, BMeshScope, BmGeom, BmVert, BoundaryTear, DeleteContext, ElementCounts,
    FaceSplit, LeftoverVerts, NgonMethod, QuadMethod, SpinCopy,
};
pub use enums::{
    AlembicNgonMethod, AlembicQuadMethod, Alignment, AxisEnum, DependencyGraphEvaluationMode,
    DirectionXYZ, ExportPathMode, FbxApplyScaleMode, FbxArmatureNodeType, FbxBatchMode,
    FbxMeshSmoothMode, FbxObjectType, GltfAnimationMode, GltfBoneHeuristic, GltfFormat,
    GltfImageFormat, GltfImportShading, GltfLightingMode, GltfMaterialMode, GltfNegativeFrameMode,
    GltfUiTab, GltfVertexColorMode, OriginCenter, OriginType, PlyImportColors, SceneEvaluationMode,
    UsdMaterialCollisionMode, UsdTextureCollisionMode, UsdTextureExportMode, UsdTextureImportMode,
    VertexColorMode,
};
pub use project::BlendProject;
pub use runtime::{BlenderSession, SessionAccess};
pub use types::{
    ActionConstraint, AreaLight, Armature, ArmatureConstraint, ArrayModifier, Attribute,
    Attribute_data_type, Attribute_domain, BevelModifier, BezierPoint, Bone, BoneMethods, BoneSpec,
    BooleanModifier, Camera, Camera_type, CameraCalibration, CameraExt, CameraProjectedPoint,
    CameraProjection, CameraSolverConstraint, CastModifier, ChildOfConstraint, ClampToConstraint,
    ClothCollisionSettings, ClothCollisionSettingsMethods, ClothModifier, ClothModifierMethods,
    ClothSettings, ClothSettingsMethods, ClothSpec, Collection, CollectionExt, CollisionSettings,
    CollisionSettingsMethods, CollisionSpec, CompositorNodeGroup, CompositorNodeTree, Constraint,
    Constraint_type, ConstraintExt, CopyLocationConstraint, CopyRotationConstraint,
    CopyScaleConstraint, CopyTransformsConstraint, Curve, Curve_dimensions, CurveExt,
    DampedTrackConstraint, DataLayers, DecimateModifier, Depsgraph, DisplaceModifier, EditBone,
    EvaluatedMesh, FieldSettings, FieldSettings_shape, FieldSettings_type, FieldSettingsMethods,
    FloorConstraint, FluidDomainSettings, FluidDomainSettings_cache_type,
    FluidDomainSettings_domain_type, FluidDomainSettingsMethods, FluidDomainSpec,
    FluidEffectorSettings, FluidEffectorSettings_effector_type, FluidEffectorSettingsMethods,
    FluidEffectorSpec, FluidFlowSettings, FluidFlowSettings_flow_behavior,
    FluidFlowSettings_flow_type, FluidFlowSettingsMethods, FluidFlowSpec, FluidModifier,
    FluidModifier_fluid_type, FluidModifierMethods, FollowPathConstraint, FollowTrackConstraint,
    ForceFieldSpec, GeometryAttributeConstraint, GeometryNodeClosureToList,
    GeometryNodeClosureToListExt, GeometryNodeGetGeometryBundle, GeometryNodeGroup,
    GeometryNodeRepeatInput, GeometryNodeRepeatInputExt, GeometryNodeRepeatOutput,
    GeometryNodeRepeatOutputExt, GeometryNodeSetGeometryBundle, GeometryNodeSimulationInput,
    GeometryNodeSimulationInputExt, GeometryNodeSimulationOutput, GeometryNodeSimulationOutputExt,
    GeometryNodeTree, IdExt, Image, ImageExt, ImageFormatSettings_file_format, Key,
    KeyframeTransformOutcome, KinematicConstraint, Light, Light_type, LightExt,
    LimitDistanceConstraint, LimitLocationConstraint, LimitRotationConstraint,
    LimitScaleConstraint, LockedTrackConstraint, MaintainVolumeConstraint, Material, MaterialExt,
    Mesh, MeshAttributeData, MeshAttributeExt, MeshAttributeInfo, MeshAttributeSnapshot,
    MeshCoordinateSpace, MeshExt, MeshGeometryExt, MeshPolygonRange, MeshPrimitive,
    MeshPrimitivesExt, MeshSnapshot, MeshSnapshotNormals, MeshSnapshotOptions, MeshSnapshotSource,
    MirrorModifier, ModeAwareKeyframeTransformOutcome, Modifier, Modifier_type, ModifierExt, Node,
    NodeClosureInput, NodeClosureInputExt, NodeClosureOutput, NodeClosureOutputExt,
    NodeCombineBundle, NodeCombineBundleExt, NodeEvaluateClosure, NodeEvaluateClosureExt, NodeExt,
    NodeGetBundleItem, NodeGetNestedBundlePaths, NodeGroupInput, NodeGroupInstance,
    NodeGroupOutput, NodeItemCollection, NodeItemKey, NodeJoinBundle, NodeLink, NodeLinks,
    NodeSeparateBundle, NodeSeparateBundleExt, NodeSocket, NodeSocketBool, NodeSocketBundle,
    NodeSocketClosure, NodeSocketColor, NodeSocketFloat, NodeSocketFloatFactor, NodeSocketGeometry,
    NodeSocketInt, NodeSocketString, NodeSocketVector, NodeStoreBundleItem, NodeTree,
    NodeTreeClosureExt, NodeTreeExt, NodeTreeInterface, NodeTreeInterfaceExt,
    NodeTreeInterfaceSocket, NodeTreeInterfaceSocket_attribute_domain,
    NodeTreeInterfaceSocket_default_input, NodeTreeInterfaceSocketExt, NodeTreeNewExt,
    NodeTreeRepeatExt, NodeTreeSimulationExt, Nodes, NodesModifier, NodesModifier_bake_target,
    NodesModifierBake, NodesModifierBake_bake_mode, NodesModifierBake_bake_target,
    NodesModifierExt, NurbsOptions, Object, Object_mode, Object_rotation_mode, Object_type,
    ObjectExt, ObjectPhysicsExt, ObjectPrimitivesExt, ObjectSolverConstraint, ParentTransform,
    ParticleSettings, ParticleSettings_emit_from, ParticleSettings_physics_type,
    ParticleSettings_render_type, ParticleSettings_type, ParticleSettingsMethods, ParticleSpec,
    ParticleSystem, ParticleSystemMethods, PivotConstraint, PointLight, Pose, PoseBone,
    PoseBoneExt, PoseBoneMethods, PoseMethods, PrimitiveFill, PrimitivePlacement, PrimitiveUvs,
    RemeshModifier, RigidBodyConstraint, RigidBodyConstraint_type, RigidBodyConstraintMethods,
    RigidBodyConstraintSpec, RigidBodyObject, RigidBodyObject_collision_shape,
    RigidBodyObject_mesh_source, RigidBodyObject_type, RigidBodyObjectMethods, RigidBodySpec,
    RigidBodyWorld, RigidBodyWorldMethods, Scene, SceneExt, Screen, ShaderNodeGroup,
    ShaderNodeTree, ShapeKey, ShapeKeyExt, ShapeKeyMethods, ShapeKeySource, ShrinkwrapConstraint,
    ShrinkwrapModifier, SimpleDeformModifier, SimulationStateItem_attribute_domain, SocketItemType,
    SoftBodySettings, SoftBodySettingsMethods, SoftBodySpec, SolidifyModifier, SpaceView3D,
    SplineCycle, SplineIKConstraint, SpotLight, StretchToConstraint, StructureType,
    SubsurfModifier, SunLight, TempOverride, TextCurve, TextCurve_align_x, TextCurveExt,
    TextureNodeTree, TorusRadii, TrackToConstraint, TrackToConstraint_track_axis,
    TrackToConstraint_up_axis, TransformCacheConstraint, TransformConstraint, VertexGroup,
    VertexGroupAssign, VertexGroupExt, VertexGroupMethods, VertexGroups, ViewLayer, ViewLayerExt,
    ViewLayerPasses, WaveModifier, WeldModifier, Window, WireframeModifier, World, WorldExt,
};
pub use utils::error::{self, BlError};
pub(crate) use utils::macros;
pub use utils::result::{self, BlResult};
pub use utils::thread_safety;
pub use utils::version::{bpy_version, bpy_version_major, bpy_version_minor, bpy_version_patch};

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
