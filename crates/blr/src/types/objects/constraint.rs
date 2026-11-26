//! Checked downcasts for the generated [`Constraint`] newtype.
//!
//! [`ObjectExt::add_constraint`](super::object::ObjectExt::add_constraint) returns a wrapper around
//! the concrete constraint subtype. Downcast it to call subtype setters, for example
//! `c.as_track_to(access)?.set_target(py, Some(target.clone_ref(py)))?`. Downcasts use checked
//! [`SessionAccess`]; generated setters take `PyO3`'s Python token, and subtype method traits are in
//! the prelude. A downcast to the wrong subtype returns an error without panicking.
use crate::result::Result;
use crate::runtime::SessionAccess;
use blr_sys::PyObjectBase;
use blr_sys::bpy::types::Constraint;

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
///
/// # Downcast errors
///
/// Each method checks that the wrapped Python object is an instance of its named concrete
/// constraint type. A mismatch raises Python `TypeError`, returned as [`crate::BlError::PyError`];
/// other Python errors while resolving the type or checking the instance also propagate as
/// `PyError`. Checked [`SessionAccess`] failures propagate as [`crate::BlError::ValueError`] when
/// called off the owner thread or [`crate::BlError::DependencyError`] after terminal runtime
/// invalidation. A failed cast returns an error and does not panic or change the wrapped object.
pub trait ConstraintExt: Sized {
    /// Downcasts to [`TrackToConstraint`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_track_to(&self, access: SessionAccess<'_, '_>) -> Result<TrackToConstraint>;
    /// Downcasts to [`CopyLocationConstraint`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_copy_location(&self, access: SessionAccess<'_, '_>) -> Result<CopyLocationConstraint>;
    /// Downcasts to [`CopyRotationConstraint`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_copy_rotation(&self, access: SessionAccess<'_, '_>) -> Result<CopyRotationConstraint>;
    /// Downcasts to [`ChildOfConstraint`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_child_of(&self, access: SessionAccess<'_, '_>) -> Result<ChildOfConstraint>;
    /// Downcasts to [`LimitLocationConstraint`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_limit_location(&self, access: SessionAccess<'_, '_>) -> Result<LimitLocationConstraint>;
    /// Downcasts to [`FollowPathConstraint`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_follow_path(&self, access: SessionAccess<'_, '_>) -> Result<FollowPathConstraint>;
    /// Downcasts to [`KinematicConstraint`] (Inverse Kinematics / IK).
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_kinematic(&self, access: SessionAccess<'_, '_>) -> Result<KinematicConstraint>;
    /// Downcasts to [`DampedTrackConstraint`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_damped_track(&self, access: SessionAccess<'_, '_>) -> Result<DampedTrackConstraint>;
    /// Downcasts to [`LockedTrackConstraint`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_locked_track(&self, access: SessionAccess<'_, '_>) -> Result<LockedTrackConstraint>;
    /// Downcasts to [`FloorConstraint`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_floor(&self, access: SessionAccess<'_, '_>) -> Result<FloorConstraint>;
    /// Downcasts to [`StretchToConstraint`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_stretch_to(&self, access: SessionAccess<'_, '_>) -> Result<StretchToConstraint>;
    /// Downcasts to [`PivotConstraint`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_pivot(&self, access: SessionAccess<'_, '_>) -> Result<PivotConstraint>;
    /// Downcasts to [`ClampToConstraint`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_clamp_to(&self, access: SessionAccess<'_, '_>) -> Result<ClampToConstraint>;
    /// Downcasts to [`ArmatureConstraint`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_armature(&self, access: SessionAccess<'_, '_>) -> Result<ArmatureConstraint>;
    /// Downcasts to [`TransformCacheConstraint`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_transform_cache(&self, access: SessionAccess<'_, '_>)
    -> Result<TransformCacheConstraint>;
    /// Downcasts to [`SplineIKConstraint`] (spline-driven IK).
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_spline_ik(&self, access: SessionAccess<'_, '_>) -> Result<SplineIKConstraint>;
    /// Downcasts to [`CopyScaleConstraint`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_copy_scale(&self, access: SessionAccess<'_, '_>) -> Result<CopyScaleConstraint>;
    /// Downcasts to [`CopyTransformsConstraint`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_copy_transforms(&self, access: SessionAccess<'_, '_>)
    -> Result<CopyTransformsConstraint>;
    /// Downcasts to [`LimitDistanceConstraint`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_limit_distance(&self, access: SessionAccess<'_, '_>) -> Result<LimitDistanceConstraint>;
    /// Downcasts to [`LimitRotationConstraint`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_limit_rotation(&self, access: SessionAccess<'_, '_>) -> Result<LimitRotationConstraint>;
    /// Downcasts to [`LimitScaleConstraint`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_limit_scale(&self, access: SessionAccess<'_, '_>) -> Result<LimitScaleConstraint>;
    /// Downcasts to [`ActionConstraint`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_action(&self, access: SessionAccess<'_, '_>) -> Result<ActionConstraint>;
    /// Downcasts to [`CameraSolverConstraint`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_camera_solver(&self, access: SessionAccess<'_, '_>) -> Result<CameraSolverConstraint>;
    /// Downcasts to [`FollowTrackConstraint`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_follow_track(&self, access: SessionAccess<'_, '_>) -> Result<FollowTrackConstraint>;
    /// Downcasts to [`ObjectSolverConstraint`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_object_solver(&self, access: SessionAccess<'_, '_>) -> Result<ObjectSolverConstraint>;
    /// Downcasts to [`MaintainVolumeConstraint`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_maintain_volume(&self, access: SessionAccess<'_, '_>)
    -> Result<MaintainVolumeConstraint>;
    /// Downcasts to [`TransformConstraint`] (distinct from the transform-cache constraint).
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_transform(&self, access: SessionAccess<'_, '_>) -> Result<TransformConstraint>;
    /// Downcasts to [`ShrinkwrapConstraint`] (the constraint, distinct from the shrinkwrap modifier).
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_shrinkwrap(&self, access: SessionAccess<'_, '_>) -> Result<ShrinkwrapConstraint>;
    /// Downcasts to [`GeometryAttributeConstraint`].
    ///
    /// # Errors
    ///
    /// See [the downcast error contract](ConstraintExt#downcast-errors).
    fn as_geometry_attribute(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<GeometryAttributeConstraint>;
}

impl ConstraintExt for Constraint {
    fn as_track_to(&self, access: SessionAccess<'_, '_>) -> Result<TrackToConstraint> {
        Ok(self.downcast::<TrackToConstraint>(access.checked_python()?)?)
    }

    fn as_copy_location(&self, access: SessionAccess<'_, '_>) -> Result<CopyLocationConstraint> {
        Ok(self.downcast::<CopyLocationConstraint>(access.checked_python()?)?)
    }

    fn as_copy_rotation(&self, access: SessionAccess<'_, '_>) -> Result<CopyRotationConstraint> {
        Ok(self.downcast::<CopyRotationConstraint>(access.checked_python()?)?)
    }

    fn as_child_of(&self, access: SessionAccess<'_, '_>) -> Result<ChildOfConstraint> {
        Ok(self.downcast::<ChildOfConstraint>(access.checked_python()?)?)
    }

    fn as_limit_location(&self, access: SessionAccess<'_, '_>) -> Result<LimitLocationConstraint> {
        Ok(self.downcast::<LimitLocationConstraint>(access.checked_python()?)?)
    }

    fn as_follow_path(&self, access: SessionAccess<'_, '_>) -> Result<FollowPathConstraint> {
        Ok(self.downcast::<FollowPathConstraint>(access.checked_python()?)?)
    }

    fn as_kinematic(&self, access: SessionAccess<'_, '_>) -> Result<KinematicConstraint> {
        Ok(self.downcast::<KinematicConstraint>(access.checked_python()?)?)
    }

    fn as_damped_track(&self, access: SessionAccess<'_, '_>) -> Result<DampedTrackConstraint> {
        Ok(self.downcast::<DampedTrackConstraint>(access.checked_python()?)?)
    }

    fn as_locked_track(&self, access: SessionAccess<'_, '_>) -> Result<LockedTrackConstraint> {
        Ok(self.downcast::<LockedTrackConstraint>(access.checked_python()?)?)
    }

    fn as_floor(&self, access: SessionAccess<'_, '_>) -> Result<FloorConstraint> {
        Ok(self.downcast::<FloorConstraint>(access.checked_python()?)?)
    }

    fn as_stretch_to(&self, access: SessionAccess<'_, '_>) -> Result<StretchToConstraint> {
        Ok(self.downcast::<StretchToConstraint>(access.checked_python()?)?)
    }

    fn as_pivot(&self, access: SessionAccess<'_, '_>) -> Result<PivotConstraint> {
        Ok(self.downcast::<PivotConstraint>(access.checked_python()?)?)
    }

    fn as_clamp_to(&self, access: SessionAccess<'_, '_>) -> Result<ClampToConstraint> {
        Ok(self.downcast::<ClampToConstraint>(access.checked_python()?)?)
    }

    fn as_armature(&self, access: SessionAccess<'_, '_>) -> Result<ArmatureConstraint> {
        Ok(self.downcast::<ArmatureConstraint>(access.checked_python()?)?)
    }

    fn as_transform_cache(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<TransformCacheConstraint> {
        Ok(self.downcast::<TransformCacheConstraint>(access.checked_python()?)?)
    }

    fn as_spline_ik(&self, access: SessionAccess<'_, '_>) -> Result<SplineIKConstraint> {
        Ok(self.downcast::<SplineIKConstraint>(access.checked_python()?)?)
    }

    fn as_copy_scale(&self, access: SessionAccess<'_, '_>) -> Result<CopyScaleConstraint> {
        Ok(self.downcast::<CopyScaleConstraint>(access.checked_python()?)?)
    }

    fn as_copy_transforms(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<CopyTransformsConstraint> {
        Ok(self.downcast::<CopyTransformsConstraint>(access.checked_python()?)?)
    }

    fn as_limit_distance(&self, access: SessionAccess<'_, '_>) -> Result<LimitDistanceConstraint> {
        Ok(self.downcast::<LimitDistanceConstraint>(access.checked_python()?)?)
    }

    fn as_limit_rotation(&self, access: SessionAccess<'_, '_>) -> Result<LimitRotationConstraint> {
        Ok(self.downcast::<LimitRotationConstraint>(access.checked_python()?)?)
    }

    fn as_limit_scale(&self, access: SessionAccess<'_, '_>) -> Result<LimitScaleConstraint> {
        Ok(self.downcast::<LimitScaleConstraint>(access.checked_python()?)?)
    }

    fn as_action(&self, access: SessionAccess<'_, '_>) -> Result<ActionConstraint> {
        Ok(self.downcast::<ActionConstraint>(access.checked_python()?)?)
    }

    fn as_camera_solver(&self, access: SessionAccess<'_, '_>) -> Result<CameraSolverConstraint> {
        Ok(self.downcast::<CameraSolverConstraint>(access.checked_python()?)?)
    }

    fn as_follow_track(&self, access: SessionAccess<'_, '_>) -> Result<FollowTrackConstraint> {
        Ok(self.downcast::<FollowTrackConstraint>(access.checked_python()?)?)
    }

    fn as_object_solver(&self, access: SessionAccess<'_, '_>) -> Result<ObjectSolverConstraint> {
        Ok(self.downcast::<ObjectSolverConstraint>(access.checked_python()?)?)
    }

    fn as_maintain_volume(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<MaintainVolumeConstraint> {
        Ok(self.downcast::<MaintainVolumeConstraint>(access.checked_python()?)?)
    }

    fn as_transform(&self, access: SessionAccess<'_, '_>) -> Result<TransformConstraint> {
        Ok(self.downcast::<TransformConstraint>(access.checked_python()?)?)
    }

    fn as_shrinkwrap(&self, access: SessionAccess<'_, '_>) -> Result<ShrinkwrapConstraint> {
        Ok(self.downcast::<ShrinkwrapConstraint>(access.checked_python()?)?)
    }

    fn as_geometry_attribute(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<GeometryAttributeConstraint> {
        Ok(self.downcast::<GeometryAttributeConstraint>(access.checked_python()?)?)
    }
}
