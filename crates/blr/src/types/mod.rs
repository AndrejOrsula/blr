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
pub(crate) mod observation;
pub mod scene;
pub(crate) mod shading_transaction;
pub mod temp_override;

pub use armature::{Armature, Bone, BoneMethods, BoneSpec, EditBone};
pub use blr_sys::bpy::types::Collection;
pub use collection::CollectionExt;
pub use curve::{
    BezierPoint, Curve, Curve_dimensions, CurveExt, NurbsOptions, SplineCycle, TextCurve,
    TextCurve_align_x, TextCurveExt,
};
pub use id::IdExt;
pub use image::{Image, ImageExt};
pub use material::{Material, MaterialExt};
pub use nodes::{
    CompositorNodeGroup, CompositorNodeTree, GeometryNodeClosureToList,
    GeometryNodeClosureToListExt, GeometryNodeGetGeometryBundle, GeometryNodeGroup,
    GeometryNodeRepeatInput, GeometryNodeRepeatInputExt, GeometryNodeRepeatOutput,
    GeometryNodeRepeatOutputExt, GeometryNodeSetGeometryBundle, GeometryNodeSimulationInput,
    GeometryNodeSimulationInputExt, GeometryNodeSimulationOutput, GeometryNodeSimulationOutputExt,
    GeometryNodeTree, Node, NodeClosureInput, NodeClosureInputExt, NodeClosureOutput,
    NodeClosureOutputExt, NodeCombineBundle, NodeCombineBundleExt, NodeEvaluateClosure,
    NodeEvaluateClosureExt, NodeExt, NodeGetBundleItem, NodeGetNestedBundlePaths, NodeGroupInput,
    NodeGroupInstance, NodeGroupOutput, NodeItemCollection, NodeItemKey, NodeJoinBundle, NodeLink,
    NodeLinks, NodeSeparateBundle, NodeSeparateBundleExt, NodeSocket, NodeSocketBool,
    NodeSocketBundle, NodeSocketClosure, NodeSocketColor, NodeSocketFloat, NodeSocketFloatFactor,
    NodeSocketGeometry, NodeSocketInt, NodeSocketString, NodeSocketVector, NodeStoreBundleItem,
    NodeTree, NodeTreeClosureExt, NodeTreeExt, NodeTreeInterface, NodeTreeInterfaceExt,
    NodeTreeInterfaceSocket, NodeTreeInterfaceSocket_attribute_domain,
    NodeTreeInterfaceSocket_default_input, NodeTreeInterfaceSocketExt, NodeTreeNewExt,
    NodeTreeRepeatExt, NodeTreeSimulationExt, Nodes, NodesModifier, NodesModifier_bake_target,
    NodesModifierBake, NodesModifierBake_bake_mode, NodesModifierBake_bake_target,
    NodesModifierExt, ShaderNodeGroup, ShaderNodeTree, SimulationStateItem_attribute_domain,
    SocketItemType, StructureType, TextureNodeTree,
};
pub use objects::{
    ActionConstraint, AreaLight, ArmatureConstraint, ArrayModifier, Attribute, Attribute_data_type,
    Attribute_domain, BevelModifier, BooleanModifier, Camera, Camera_type, CameraCalibration,
    CameraExt, CameraProjectedPoint, CameraProjection, CameraSolverConstraint, CastModifier,
    ChildOfConstraint, ClampToConstraint, ClothCollisionSettings, ClothCollisionSettingsMethods,
    ClothModifier, ClothModifierMethods, ClothSettings, ClothSettingsMethods, ClothSpec,
    CollisionSettings, CollisionSettingsMethods, CollisionSpec, Constraint, Constraint_type,
    ConstraintExt, CopyLocationConstraint, CopyRotationConstraint, CopyScaleConstraint,
    CopyTransformsConstraint, DampedTrackConstraint, DataLayers, DecimateModifier, Depsgraph,
    DisplaceModifier, EvaluatedMesh, FieldSettings, FieldSettings_shape, FieldSettings_type,
    FieldSettingsMethods, FloorConstraint, FluidDomainSettings, FluidDomainSettings_cache_type,
    FluidDomainSettings_domain_type, FluidDomainSettingsMethods, FluidDomainSpec,
    FluidEffectorSettings, FluidEffectorSettings_effector_type, FluidEffectorSettingsMethods,
    FluidEffectorSpec, FluidFlowSettings, FluidFlowSettings_flow_behavior,
    FluidFlowSettings_flow_type, FluidFlowSettingsMethods, FluidFlowSpec, FluidModifier,
    FluidModifier_fluid_type, FluidModifierMethods, FollowPathConstraint, FollowTrackConstraint,
    ForceFieldSpec, GeometryAttributeConstraint, Key, KeyframeTransformOutcome,
    KinematicConstraint, Light, Light_type, LightExt, LimitDistanceConstraint,
    LimitLocationConstraint, LimitRotationConstraint, LimitScaleConstraint, LockedTrackConstraint,
    MaintainVolumeConstraint, Mesh, MeshAttributeData, MeshAttributeExt, MeshAttributeInfo,
    MeshAttributeSnapshot, MeshCoordinateSpace, MeshExt, MeshGeometryExt, MeshPolygonRange,
    MeshPrimitive, MeshPrimitivesExt, MeshSnapshot, MeshSnapshotNormals, MeshSnapshotOptions,
    MeshSnapshotSource, MirrorModifier, ModeAwareKeyframeTransformOutcome, Modifier, Modifier_type,
    ModifierExt, Object, Object_mode, Object_rotation_mode, Object_type, ObjectExt,
    ObjectPhysicsExt, ObjectPrimitivesExt, ObjectSolverConstraint, ParentTransform,
    ParticleSettings, ParticleSettings_emit_from, ParticleSettings_physics_type,
    ParticleSettings_render_type, ParticleSettings_type, ParticleSettingsMethods, ParticleSpec,
    ParticleSystem, ParticleSystemMethods, PivotConstraint, PointLight, Pose, PoseBone,
    PoseBoneExt, PoseBoneMethods, PoseMethods, PrimitiveFill, PrimitivePlacement, PrimitiveUvs,
    RemeshModifier, RigidBodyConstraint, RigidBodyConstraint_type, RigidBodyConstraintMethods,
    RigidBodyConstraintSpec, RigidBodyObject, RigidBodyObject_collision_shape,
    RigidBodyObject_mesh_source, RigidBodyObject_type, RigidBodyObjectMethods, RigidBodySpec,
    ShapeKey, ShapeKeyExt, ShapeKeyMethods, ShapeKeySource, ShrinkwrapConstraint,
    ShrinkwrapModifier, SimpleDeformModifier, SoftBodySettings, SoftBodySettingsMethods,
    SoftBodySpec, SolidifyModifier, SplineIKConstraint, SpotLight, StretchToConstraint,
    SubsurfModifier, SunLight, TorusRadii, TrackToConstraint, TrackToConstraint_track_axis,
    TrackToConstraint_up_axis, TransformCacheConstraint, TransformConstraint, VertexGroup,
    VertexGroupAssign, VertexGroupExt, VertexGroupMethods, VertexGroups, WaveModifier,
    WeldModifier, WireframeModifier,
};
pub use scene::{
    ImageFormatSettings_file_format, RigidBodyWorld, RigidBodyWorldMethods, Scene, SceneExt,
    Screen, SpaceView3D, ViewLayer, ViewLayerExt, ViewLayerPasses, Window, World, WorldExt,
};
pub use temp_override::TempOverride;
