//! Subtype ergonomics for the generated [`Constraint`] newtype.
//!
//! A constraint obtained from
//! [`ObjectExt::add_constraint`](super::object::ObjectExt::add_constraint) wraps the concrete
//! subtype instance at runtime, so a checked downcast to the matching subtype succeeds and unlocks
//! its generated setters (e.g. `c.as_track_to(py)?.set_target(py, &target)?`; the subtype method
//! traits are in the prelude). Downcasting to the WRONG subtype fails with an error (checked
//! isinstance), never a panic.
use crate::result::Result;
use blr_sys::bpy::types::Constraint;
use blr_sys::PyObjectBase;
use pyo3::prelude::*;

// Re-exported (publicly) so callers can name the subtype newtypes and the track-to axis enums via
// `blr::types::*` without importing from `blr_sys`. The subtype method traits
// (TrackToConstraintMethods, ...) are in the prelude.
pub use blr_sys::bpy::types::{
    ActionConstraint, ArmatureConstraint, CameraSolverConstraint, ChildOfConstraint,
    ClampToConstraint, CopyLocationConstraint, CopyRotationConstraint, CopyScaleConstraint,
    CopyTransformsConstraint, DampedTrackConstraint, FloorConstraint, FollowPathConstraint,
    FollowTrackConstraint, GeometryAttributeConstraint, KinematicConstraint,
    LimitDistanceConstraint, LimitLocationConstraint, LimitRotationConstraint,
    LimitScaleConstraint, LockedTrackConstraint, MaintainVolumeConstraint, ObjectSolverConstraint,
    PivotConstraint, ShrinkwrapConstraint, SplineIKConstraint, StretchToConstraint,
    TrackToConstraint, TrackToConstraint_track_axis, TrackToConstraint_up_axis,
    TransformCacheConstraint, TransformConstraint,
};

/// Ergonomic subtype downcasts for the generated [`Constraint`] newtype.
pub trait ConstraintExt: Sized {
    /// Downcasts to the concrete [`TrackToConstraint`], erroring on any other constraint type.
    fn as_track_to(&self, py: Python) -> Result<TrackToConstraint>;
    /// Downcasts to the concrete [`CopyLocationConstraint`], erroring on any other constraint type.
    fn as_copy_location(&self, py: Python) -> Result<CopyLocationConstraint>;
    /// Downcasts to the concrete [`CopyRotationConstraint`], erroring on any other constraint type.
    fn as_copy_rotation(&self, py: Python) -> Result<CopyRotationConstraint>;
    /// Downcasts to the concrete [`ChildOfConstraint`], erroring on any other constraint type.
    fn as_child_of(&self, py: Python) -> Result<ChildOfConstraint>;
    /// Downcasts to the concrete [`LimitLocationConstraint`], erroring on any other constraint type.
    fn as_limit_location(&self, py: Python) -> Result<LimitLocationConstraint>;
    /// Downcasts to the concrete [`FollowPathConstraint`], erroring on any other constraint type.
    fn as_follow_path(&self, py: Python) -> Result<FollowPathConstraint>;
    /// Downcasts to the concrete [`KinematicConstraint`] (Inverse Kinematics / IK), erroring on any
    /// other constraint type.
    fn as_kinematic(&self, py: Python) -> Result<KinematicConstraint>;
    /// Downcasts to the concrete [`DampedTrackConstraint`], erroring on any other constraint type.
    fn as_damped_track(&self, py: Python) -> Result<DampedTrackConstraint>;
    /// Downcasts to the concrete [`LockedTrackConstraint`], erroring on any other constraint type.
    fn as_locked_track(&self, py: Python) -> Result<LockedTrackConstraint>;
    /// Downcasts to the concrete [`FloorConstraint`], erroring on any other constraint type.
    fn as_floor(&self, py: Python) -> Result<FloorConstraint>;
    /// Downcasts to the concrete [`StretchToConstraint`], erroring on any other constraint type.
    fn as_stretch_to(&self, py: Python) -> Result<StretchToConstraint>;
    /// Downcasts to the concrete [`PivotConstraint`], erroring on any other constraint type.
    fn as_pivot(&self, py: Python) -> Result<PivotConstraint>;
    /// Downcasts to the concrete [`ClampToConstraint`], erroring on any other constraint type.
    fn as_clamp_to(&self, py: Python) -> Result<ClampToConstraint>;
    /// Downcasts to the concrete [`ArmatureConstraint`], erroring on any other constraint type.
    fn as_armature(&self, py: Python) -> Result<ArmatureConstraint>;
    /// Downcasts to the concrete [`TransformCacheConstraint`], erroring on any other constraint type.
    fn as_transform_cache(&self, py: Python) -> Result<TransformCacheConstraint>;
    /// Downcasts to the concrete [`SplineIKConstraint`] (spline-driven IK), erroring on any other
    /// constraint type.
    fn as_spline_ik(&self, py: Python) -> Result<SplineIKConstraint>;
    /// Downcasts to the concrete [`CopyScaleConstraint`], erroring on any other constraint type.
    fn as_copy_scale(&self, py: Python) -> Result<CopyScaleConstraint>;
    /// Downcasts to the concrete [`CopyTransformsConstraint`], erroring on any other constraint type.
    fn as_copy_transforms(&self, py: Python) -> Result<CopyTransformsConstraint>;
    /// Downcasts to the concrete [`LimitDistanceConstraint`], erroring on any other constraint type.
    fn as_limit_distance(&self, py: Python) -> Result<LimitDistanceConstraint>;
    /// Downcasts to the concrete [`LimitRotationConstraint`], erroring on any other constraint type.
    fn as_limit_rotation(&self, py: Python) -> Result<LimitRotationConstraint>;
    /// Downcasts to the concrete [`LimitScaleConstraint`], erroring on any other constraint type.
    fn as_limit_scale(&self, py: Python) -> Result<LimitScaleConstraint>;
    /// Downcasts to the concrete [`ActionConstraint`], erroring on any other constraint type.
    fn as_action(&self, py: Python) -> Result<ActionConstraint>;
    /// Downcasts to the concrete [`CameraSolverConstraint`], erroring on any other constraint type.
    fn as_camera_solver(&self, py: Python) -> Result<CameraSolverConstraint>;
    /// Downcasts to the concrete [`FollowTrackConstraint`], erroring on any other constraint type.
    fn as_follow_track(&self, py: Python) -> Result<FollowTrackConstraint>;
    /// Downcasts to the concrete [`ObjectSolverConstraint`], erroring on any other constraint type.
    fn as_object_solver(&self, py: Python) -> Result<ObjectSolverConstraint>;
    /// Downcasts to the concrete [`MaintainVolumeConstraint`], erroring on any other constraint type.
    fn as_maintain_volume(&self, py: Python) -> Result<MaintainVolumeConstraint>;
    /// Downcasts to the concrete [`TransformConstraint`] (distinct from the transform-cache
    /// constraint), erroring on any other constraint type.
    fn as_transform(&self, py: Python) -> Result<TransformConstraint>;
    /// Downcasts to the concrete [`ShrinkwrapConstraint`] (the constraint, distinct from the
    /// shrinkwrap modifier), erroring on any other constraint type.
    fn as_shrinkwrap(&self, py: Python) -> Result<ShrinkwrapConstraint>;
    /// Downcasts to the concrete [`GeometryAttributeConstraint`], erroring on any other constraint type.
    fn as_geometry_attribute(&self, py: Python) -> Result<GeometryAttributeConstraint>;
}

impl ConstraintExt for Constraint {
    fn as_track_to(&self, py: Python) -> Result<TrackToConstraint> {
        Ok(self.downcast::<TrackToConstraint>(py)?)
    }

    fn as_copy_location(&self, py: Python) -> Result<CopyLocationConstraint> {
        Ok(self.downcast::<CopyLocationConstraint>(py)?)
    }

    fn as_copy_rotation(&self, py: Python) -> Result<CopyRotationConstraint> {
        Ok(self.downcast::<CopyRotationConstraint>(py)?)
    }

    fn as_child_of(&self, py: Python) -> Result<ChildOfConstraint> {
        Ok(self.downcast::<ChildOfConstraint>(py)?)
    }

    fn as_limit_location(&self, py: Python) -> Result<LimitLocationConstraint> {
        Ok(self.downcast::<LimitLocationConstraint>(py)?)
    }

    fn as_follow_path(&self, py: Python) -> Result<FollowPathConstraint> {
        Ok(self.downcast::<FollowPathConstraint>(py)?)
    }

    fn as_kinematic(&self, py: Python) -> Result<KinematicConstraint> {
        Ok(self.downcast::<KinematicConstraint>(py)?)
    }

    fn as_damped_track(&self, py: Python) -> Result<DampedTrackConstraint> {
        Ok(self.downcast::<DampedTrackConstraint>(py)?)
    }

    fn as_locked_track(&self, py: Python) -> Result<LockedTrackConstraint> {
        Ok(self.downcast::<LockedTrackConstraint>(py)?)
    }

    fn as_floor(&self, py: Python) -> Result<FloorConstraint> {
        Ok(self.downcast::<FloorConstraint>(py)?)
    }

    fn as_stretch_to(&self, py: Python) -> Result<StretchToConstraint> {
        Ok(self.downcast::<StretchToConstraint>(py)?)
    }

    fn as_pivot(&self, py: Python) -> Result<PivotConstraint> {
        Ok(self.downcast::<PivotConstraint>(py)?)
    }

    fn as_clamp_to(&self, py: Python) -> Result<ClampToConstraint> {
        Ok(self.downcast::<ClampToConstraint>(py)?)
    }

    fn as_armature(&self, py: Python) -> Result<ArmatureConstraint> {
        Ok(self.downcast::<ArmatureConstraint>(py)?)
    }

    fn as_transform_cache(&self, py: Python) -> Result<TransformCacheConstraint> {
        Ok(self.downcast::<TransformCacheConstraint>(py)?)
    }

    fn as_spline_ik(&self, py: Python) -> Result<SplineIKConstraint> {
        Ok(self.downcast::<SplineIKConstraint>(py)?)
    }

    fn as_copy_scale(&self, py: Python) -> Result<CopyScaleConstraint> {
        Ok(self.downcast::<CopyScaleConstraint>(py)?)
    }

    fn as_copy_transforms(&self, py: Python) -> Result<CopyTransformsConstraint> {
        Ok(self.downcast::<CopyTransformsConstraint>(py)?)
    }

    fn as_limit_distance(&self, py: Python) -> Result<LimitDistanceConstraint> {
        Ok(self.downcast::<LimitDistanceConstraint>(py)?)
    }

    fn as_limit_rotation(&self, py: Python) -> Result<LimitRotationConstraint> {
        Ok(self.downcast::<LimitRotationConstraint>(py)?)
    }

    fn as_limit_scale(&self, py: Python) -> Result<LimitScaleConstraint> {
        Ok(self.downcast::<LimitScaleConstraint>(py)?)
    }

    fn as_action(&self, py: Python) -> Result<ActionConstraint> {
        Ok(self.downcast::<ActionConstraint>(py)?)
    }

    fn as_camera_solver(&self, py: Python) -> Result<CameraSolverConstraint> {
        Ok(self.downcast::<CameraSolverConstraint>(py)?)
    }

    fn as_follow_track(&self, py: Python) -> Result<FollowTrackConstraint> {
        Ok(self.downcast::<FollowTrackConstraint>(py)?)
    }

    fn as_object_solver(&self, py: Python) -> Result<ObjectSolverConstraint> {
        Ok(self.downcast::<ObjectSolverConstraint>(py)?)
    }

    fn as_maintain_volume(&self, py: Python) -> Result<MaintainVolumeConstraint> {
        Ok(self.downcast::<MaintainVolumeConstraint>(py)?)
    }

    fn as_transform(&self, py: Python) -> Result<TransformConstraint> {
        Ok(self.downcast::<TransformConstraint>(py)?)
    }

    fn as_shrinkwrap(&self, py: Python) -> Result<ShrinkwrapConstraint> {
        Ok(self.downcast::<ShrinkwrapConstraint>(py)?)
    }

    fn as_geometry_attribute(&self, py: Python) -> Result<GeometryAttributeConstraint> {
        Ok(self.downcast::<GeometryAttributeConstraint>(py)?)
    }
}
