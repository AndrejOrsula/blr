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
    CompositorNodeGroup, CompositorNodeTree, GeometryNodeGroup, GeometryNodeTree, Node, NodeExt,
    NodeGroupInput, NodeGroupInstance, NodeGroupOutput, NodeLink, NodeLinks, NodeSocket,
    NodeSocketBool, NodeSocketColor, NodeSocketFloat, NodeSocketGeometry, NodeSocketInt,
    NodeSocketString, NodeSocketVector, NodeTree, NodeTreeExt, NodeTreeInterface,
    NodeTreeInterfaceExt, NodeTreeInterfaceSocket, NodeTreeInterfaceSocketExt,
    NodeTreeInterfaceSocket_attribute_domain, NodeTreeInterfaceSocket_default_input,
    NodeTreeNewExt, Nodes, NodesModifier, NodesModifierBake, NodesModifierBake_bake_mode,
    NodesModifierBake_bake_target, NodesModifierExt, NodesModifier_bake_target, ShaderNodeGroup,
    ShaderNodeTree, TextureNodeTree,
};
pub use objects::{
    ActionConstraint, AreaLight, ArmatureConstraint, ArrayModifier, Attribute, Attribute_data_type,
    Attribute_domain, BevelModifier, BooleanModifier, Camera, CameraExt, CameraSolverConstraint,
    Camera_type, CastModifier, ChildOfConstraint, ClampToConstraint, Constraint, ConstraintExt,
    Constraint_type, CopyLocationConstraint, CopyRotationConstraint, CopyScaleConstraint,
    CopyTransformsConstraint, DampedTrackConstraint, DecimateModifier, Depsgraph, DisplaceModifier,
    FloorConstraint, FollowPathConstraint, FollowTrackConstraint, GeometryAttributeConstraint, Key,
    KinematicConstraint, Light, LightExt, Light_type, LimitDistanceConstraint,
    LimitLocationConstraint, LimitRotationConstraint, LimitScaleConstraint, LockedTrackConstraint,
    MaintainVolumeConstraint, Mesh, MeshAttributeExt, MeshExt, MeshGeometryExt, MeshPrimitivesExt,
    MirrorModifier, Modifier, ModifierExt, Modifier_type, Object, ObjectExt, ObjectPrimitivesExt,
    ObjectSolverConstraint, Object_mode, Object_type, PivotConstraint, PointLight, Pose, PoseBone,
    PoseBoneExt, PoseBoneMethods, PoseMethods, RemeshModifier, ShapeKey, ShapeKeyExt,
    ShapeKeyMethods, ShrinkwrapConstraint, ShrinkwrapModifier, SimpleDeformModifier,
    SolidifyModifier, SplineIKConstraint, SpotLight, StretchToConstraint, SubsurfModifier,
    SunLight, TrackToConstraint, TrackToConstraint_track_axis, TrackToConstraint_up_axis,
    TransformCacheConstraint, TransformConstraint, VertexGroup, VertexGroupAssign, VertexGroupExt,
    VertexGroupMethods, VertexGroups, WaveModifier, WeldModifier, WireframeModifier,
};
pub use scene::{
    ImageFormatSettings_file_format, Scene, SceneExt, Screen, SpaceView3D, ViewLayer, ViewLayerExt,
    Window, World, WorldExt,
};
pub use temp_override::TempOverride;
