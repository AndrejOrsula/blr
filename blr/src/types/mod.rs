//! Idiomatic wrappers around Blender [types](https://docs.blender.org/api/latest/bpy.types.html).
//!
//! The raw per-type newtypes, trait hierarchy, collections, modifiers, nodes and materials are
//! generated into the sibling `blr_sys` crate. This module re-exports the relevant generated
//! newtypes and adds the hand-authored ergonomics that survive the migration as extension traits.
pub mod curve;
pub mod material;
pub mod objects;
pub mod scene;
pub mod temp_override;

pub use curve::{
    BezierPoint, Curve, CurveExt, Curve_dimensions, TextCurve, TextCurveExt, TextCurve_align_x,
};
pub use material::{Material, MaterialExt};
pub use objects::{
    AreaLight, ArrayModifier, BevelModifier, BooleanModifier, Camera, CameraExt, Camera_type,
    CastModifier, ChildOfConstraint, Constraint, ConstraintExt, Constraint_type,
    CopyLocationConstraint, CopyRotationConstraint, DecimateModifier, DisplaceModifier,
    FollowPathConstraint, KinematicConstraint, Light, LightExt, Light_type,
    LimitLocationConstraint, Mesh, MeshExt, MeshPrimitivesExt, MirrorModifier, Modifier,
    ModifierExt, Modifier_type, Object, ObjectExt, ObjectPrimitivesExt, Object_mode, Object_type,
    PointLight, RemeshModifier, ShrinkwrapModifier, SimpleDeformModifier, SolidifyModifier,
    SpotLight, SubsurfModifier, SunLight, TrackToConstraint, TrackToConstraint_track_axis,
    TrackToConstraint_up_axis, WaveModifier, WeldModifier, WireframeModifier,
};
pub use scene::{
    ImageFormatSettings_file_format, Scene, SceneExt, Screen, SpaceView3D, ViewLayer, ViewLayerExt,
    Window, World, WorldExt,
};
pub use temp_override::TempOverride;
