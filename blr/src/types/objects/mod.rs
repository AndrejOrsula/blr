//! Object newtypes (re-exported from `blr_sys`) and their hand ergonomics.
//!
//! The per-subtype object newtypes and the `Object` -> subtype downcasts are provided generically
//! by `blr_sys` (`PyObjectBase::downcast::<T>()`). Surviving hand ergonomics live in
//! [`object`], [`mesh`] and [`primitives`], implemented as extension traits over the generated
//! [`Object`] / [`Mesh`] newtypes.
pub mod camera;
pub mod constraint;
pub mod light;
pub mod mesh;
pub mod mesh_attributes;
pub mod mesh_geometry;
pub mod modifier;
pub mod object;
pub mod pose_bone;
pub mod primitives;
pub mod shape_key;
pub mod vertex_group;

pub use blr_sys::bpy::types::{
    Attribute, Attribute_data_type, Attribute_domain, Constraint, Constraint_type, Depsgraph, Key,
    Light_type, Mesh, Modifier, Modifier_type, Object, Object_mode, Object_type, Pose, PoseBone,
    PoseBoneMethods, PoseMethods, ShapeKey, ShapeKeyMethods, VertexGroup, VertexGroupMethods,
    VertexGroups,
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
pub use mesh_geometry::MeshGeometryExt;
pub use modifier::{
    ArrayModifier, BevelModifier, BooleanModifier, CastModifier, DecimateModifier,
    DisplaceModifier, MirrorModifier, ModifierExt, RemeshModifier, ShrinkwrapModifier,
    SimpleDeformModifier, SolidifyModifier, SubsurfModifier, WaveModifier, WeldModifier,
    WireframeModifier,
};
pub use object::ObjectExt;
pub use pose_bone::PoseBoneExt;
pub use primitives::{MeshPrimitivesExt, ObjectPrimitivesExt};
pub use shape_key::ShapeKeyExt;
pub use vertex_group::{VertexGroupAssign, VertexGroupExt};
