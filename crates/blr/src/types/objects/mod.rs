//! Object newtypes (re-exported from `blr_sys`) and their hand ergonomics.
//!
//! The per-subtype object newtypes and the `Object` -> subtype downcasts are provided generically
//! by `blr_sys` (`PyObjectBase::downcast::<T>()`). Surviving hand ergonomics live in
//! [`object`], [`mesh`] and [`primitives`], implemented as extension traits over the generated
//! [`Object`] / [`Mesh`] newtypes.
pub mod camera;
pub mod constraint;
pub(crate) mod creation;
pub mod light;
pub mod mesh;
pub mod mesh_attributes;
pub mod mesh_geometry;
pub mod modifier;
pub mod object;
pub mod physics;
pub mod pose_bone;
pub mod primitives;
pub mod shape_key;
pub mod vertex_group;

pub use blr_sys::bpy::types::{
    Attribute, Attribute_data_type, Attribute_domain, ClothCollisionSettings,
    ClothCollisionSettingsMethods, ClothModifierMethods, ClothSettings, ClothSettingsMethods,
    CollisionSettings, CollisionSettingsMethods, Constraint, Constraint_type, Depsgraph,
    FieldSettings, FieldSettingsMethods, FieldSettings_shape, FieldSettings_type,
    FluidDomainSettings, FluidDomainSettingsMethods, FluidDomainSettings_cache_type,
    FluidDomainSettings_domain_type, FluidEffectorSettings, FluidEffectorSettingsMethods,
    FluidEffectorSettings_effector_type, FluidFlowSettings, FluidFlowSettingsMethods,
    FluidFlowSettings_flow_behavior, FluidFlowSettings_flow_type, FluidModifierMethods,
    FluidModifier_fluid_type, Key, Light_type, Mesh, Modifier, Modifier_type, Object, Object_mode,
    Object_type, ParticleSettings, ParticleSettingsMethods, ParticleSettings_emit_from,
    ParticleSettings_physics_type, ParticleSettings_render_type, ParticleSettings_type,
    ParticleSystem, ParticleSystemMethods, Pose, PoseBone, PoseBoneMethods, PoseMethods,
    RigidBodyConstraint, RigidBodyConstraintMethods, RigidBodyConstraint_type, RigidBodyObject,
    RigidBodyObjectMethods, RigidBodyObject_collision_shape, RigidBodyObject_mesh_source,
    RigidBodyObject_type, ShapeKey, ShapeKeyMethods, SoftBodySettings, SoftBodySettingsMethods,
    VertexGroup, VertexGroupMethods, VertexGroups,
};
pub use camera::{Camera, CameraExt, Camera_type};
pub use constraint::{
    ActionConstraint, ArmatureConstraint, CameraSolverConstraint, ChildOfConstraint,
    ClampToConstraint, ConstraintExt, CopyLocationConstraint, CopyRotationConstraint,
    CopyScaleConstraint, CopyTransformsConstraint, DampedTrackConstraint, FloorConstraint,
    FollowPathConstraint, FollowTrackConstraint, GeometryAttributeConstraint, KinematicConstraint,
    LimitDistanceConstraint, LimitLocationConstraint, LimitRotationConstraint,
    LimitScaleConstraint, LockedTrackConstraint, MaintainVolumeConstraint, ObjectSolverConstraint,
    PivotConstraint, ShrinkwrapConstraint, SplineIKConstraint, StretchToConstraint,
    TrackToConstraint, TrackToConstraint_track_axis, TrackToConstraint_up_axis,
    TransformCacheConstraint, TransformConstraint,
};
pub use light::{AreaLight, Light, LightExt, PointLight, SpotLight, SunLight};
pub use mesh::MeshExt;
pub use mesh_attributes::MeshAttributeExt;
pub use mesh_geometry::{EvaluatedMesh, MeshGeometryExt};
pub use modifier::{
    ArrayModifier, BevelModifier, BooleanModifier, CastModifier, ClothModifier, DecimateModifier,
    DisplaceModifier, FluidModifier, MirrorModifier, ModifierExt, RemeshModifier,
    ShrinkwrapModifier, SimpleDeformModifier, SolidifyModifier, SubsurfModifier, WaveModifier,
    WeldModifier, WireframeModifier,
};
pub use object::{KeyframeTransformOutcome, ObjectExt};
pub use physics::{
    ClothSpec, CollisionSpec, FluidDomainSpec, FluidEffectorSpec, FluidFlowSpec, ForceFieldSpec,
    ObjectPhysicsExt, ParticleSpec, RigidBodyConstraintSpec, RigidBodySpec, SoftBodySpec,
};
pub use pose_bone::PoseBoneExt;
pub use primitives::{MeshPrimitivesExt, ObjectPrimitivesExt};
pub use shape_key::ShapeKeyExt;
pub use vertex_group::{VertexGroupAssign, VertexGroupExt};
