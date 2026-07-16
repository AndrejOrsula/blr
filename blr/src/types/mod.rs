//! Idiomatic wrappers around Blender [types](https://docs.blender.org/api/latest/bpy.types.html).
//!
//! The raw per-type newtypes, trait hierarchy, collections, modifiers, nodes and materials are
//! generated into the sibling `blr_sys` crate. This module re-exports the relevant generated
//! newtypes and adds the hand-authored ergonomics that survive the migration as extension traits.
pub mod armature;
pub mod collection;
pub mod curve;
pub mod id;
pub mod image;
pub mod material;
pub mod nodes;
pub mod objects;
pub mod scene;
pub mod temp_override;

pub use armature::{Armature, Bone, BoneMethods, BoneSpec, EditBone};
pub use blr_sys::bpy::types::Collection;
pub use collection::CollectionExt;
pub use curve::{
    BezierPoint, Curve, CurveExt, Curve_dimensions, TextCurve, TextCurveExt, TextCurve_align_x,
};
pub use id::IdExt;
pub use image::{Image, ImageExt};
pub use material::{Material, MaterialExt};
pub use nodes::{
    CompositorNodeGroup, CompositorNodeTree, GeometryNodeClosureToList,
    GeometryNodeClosureToListExt, GeometryNodeClosureToListItem, GeometryNodeGetGeometryBundle,
    GeometryNodeGroup, GeometryNodeRepeatInput, GeometryNodeRepeatInputExt,
    GeometryNodeRepeatOutput, GeometryNodeRepeatOutputExt, GeometryNodeSetGeometryBundle,
    GeometryNodeSimulationInput, GeometryNodeSimulationInputExt, GeometryNodeSimulationOutput,
    GeometryNodeSimulationOutputExt, GeometryNodeTree, Node, NodeClosureInput, NodeClosureInputExt,
    NodeClosureInputItem, NodeClosureOutput, NodeClosureOutputExt, NodeClosureOutputItem,
    NodeCombineBundle, NodeCombineBundleExt, NodeCombineBundleItem, NodeEvaluateClosure,
    NodeEvaluateClosureExt, NodeEvaluateClosureInputItem, NodeEvaluateClosureOutputItem, NodeExt,
    NodeGetBundleItem, NodeGetNestedBundlePaths, NodeGroupInput, NodeGroupInstance,
    NodeGroupOutput, NodeJoinBundle, NodeLink, NodeLinks, NodeSeparateBundle,
    NodeSeparateBundleExt, NodeSeparateBundleItem, NodeSocket, NodeSocketBool, NodeSocketBundle,
    NodeSocketClosure, NodeSocketColor, NodeSocketFloat, NodeSocketFloatFactor, NodeSocketGeometry,
    NodeSocketInt, NodeSocketString, NodeSocketVector, NodeStoreBundleItem, NodeTree,
    NodeTreeClosureExt, NodeTreeExt, NodeTreeInterface, NodeTreeInterfaceExt,
    NodeTreeInterfaceSocket, NodeTreeInterfaceSocketExt, NodeTreeInterfaceSocket_attribute_domain,
    NodeTreeInterfaceSocket_default_input, NodeTreeNewExt, NodeTreeRepeatExt,
    NodeTreeSimulationExt, Nodes, NodesModifier, NodesModifierBake, NodesModifierBake_bake_mode,
    NodesModifierBake_bake_target, NodesModifierExt, NodesModifier_bake_target, RepeatItem,
    ShaderNodeGroup, ShaderNodeTree, SimulationStateItem, SimulationStateItem_attribute_domain,
    SocketItemType, StructureType, TextureNodeTree,
};
pub use objects::{
    ActionConstraint, AreaLight, ArmatureConstraint, ArrayModifier, Attribute, Attribute_data_type,
    Attribute_domain, BevelModifier, BooleanModifier, Camera, CameraExt, CameraSolverConstraint,
    Camera_type, CastModifier, ChildOfConstraint, ClampToConstraint, ClothCollisionSettings,
    ClothCollisionSettingsMethods, ClothModifier, ClothModifierMethods, ClothSettings,
    ClothSettingsMethods, ClothSpec, CollisionSettings, CollisionSettingsMethods, CollisionSpec,
    Constraint, ConstraintExt, Constraint_type, CopyLocationConstraint, CopyRotationConstraint,
    CopyScaleConstraint, CopyTransformsConstraint, DampedTrackConstraint, DecimateModifier,
    Depsgraph, DisplaceModifier, FieldSettings, FieldSettingsMethods, FieldSettings_shape,
    FieldSettings_type, FloorConstraint, FluidDomainSettings, FluidDomainSettingsMethods,
    FluidDomainSettings_cache_type, FluidDomainSettings_domain_type, FluidDomainSpec,
    FluidEffectorSettings, FluidEffectorSettingsMethods, FluidEffectorSettings_effector_type,
    FluidEffectorSpec, FluidFlowSettings, FluidFlowSettingsMethods,
    FluidFlowSettings_flow_behavior, FluidFlowSettings_flow_type, FluidFlowSpec, FluidModifier,
    FluidModifierMethods, FluidModifier_fluid_type, FollowPathConstraint, FollowTrackConstraint,
    ForceFieldSpec, GeometryAttributeConstraint, Key, KinematicConstraint, Light, LightExt,
    Light_type, LimitDistanceConstraint, LimitLocationConstraint, LimitRotationConstraint,
    LimitScaleConstraint, LockedTrackConstraint, MaintainVolumeConstraint, Mesh, MeshAttributeExt,
    MeshExt, MeshGeometryExt, MeshPrimitivesExt, MirrorModifier, Modifier, ModifierExt,
    Modifier_type, Object, ObjectExt, ObjectPhysicsExt, ObjectPrimitivesExt,
    ObjectSolverConstraint, Object_mode, Object_type, ParticleSettings, ParticleSettingsMethods,
    ParticleSettings_emit_from, ParticleSettings_physics_type, ParticleSettings_render_type,
    ParticleSettings_type, ParticleSpec, ParticleSystem, ParticleSystemMethods, PivotConstraint,
    PointLight, Pose, PoseBone, PoseBoneExt, PoseBoneMethods, PoseMethods, RemeshModifier,
    RigidBodyConstraint, RigidBodyConstraintMethods, RigidBodyConstraintSpec,
    RigidBodyConstraint_type, RigidBodyObject, RigidBodyObjectMethods,
    RigidBodyObject_collision_shape, RigidBodyObject_mesh_source, RigidBodyObject_type,
    RigidBodySpec, ShapeKey, ShapeKeyExt, ShapeKeyMethods, ShrinkwrapConstraint,
    ShrinkwrapModifier, SimpleDeformModifier, SoftBodySettings, SoftBodySettingsMethods,
    SoftBodySpec, SolidifyModifier, SplineIKConstraint, SpotLight, StretchToConstraint,
    SubsurfModifier, SunLight, TrackToConstraint, TrackToConstraint_track_axis,
    TrackToConstraint_up_axis, TransformCacheConstraint, TransformConstraint, VertexGroup,
    VertexGroupAssign, VertexGroupExt, VertexGroupMethods, VertexGroups, WaveModifier,
    WeldModifier, WireframeModifier,
};
pub use scene::{
    ImageFormatSettings_file_format, RigidBodyWorld, RigidBodyWorldMethods, Scene, SceneExt,
    Screen, SpaceView3D, ViewLayer, ViewLayerExt, Window, World, WorldExt,
};
pub use temp_override::TempOverride;
