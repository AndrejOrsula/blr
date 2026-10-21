//! Subtype ergonomics for the generated [`Constraint`] newtype.
//!
//! A constraint obtained from
//! [`ObjectExt::add_constraint`](super::object::ObjectExt::add_constraint) wraps the concrete
//! subtype instance at runtime, so a checked downcast to the matching subtype succeeds and unlocks
//! its generated setters (e.g. `c.as_track_to(py)?.set_target(py, &target)?`; the subtype method
//! traits are in the prelude). Downcasting to the WRONG subtype fails with an error (checked
//! isinstance), never a panic.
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
pub trait ConstraintExt: Sized {
    /// Downcasts to the concrete [`TrackToConstraint`], erroring on any other constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `TrackToConstraint`. Python errors from resolving the class or from the `isinstance` check
    /// are propagated.
    fn as_track_to(&self, access: SessionAccess<'_, '_>) -> Result<TrackToConstraint>;
    /// Downcasts to the concrete [`CopyLocationConstraint`], erroring on any other constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `CopyLocationConstraint`. Python errors from resolving the class or from the `isinstance`
    /// check are propagated.
    fn as_copy_location(&self, access: SessionAccess<'_, '_>) -> Result<CopyLocationConstraint>;
    /// Downcasts to the concrete [`CopyRotationConstraint`], erroring on any other constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `CopyRotationConstraint`. Python errors from resolving the class or from the `isinstance`
    /// check are propagated.
    fn as_copy_rotation(&self, access: SessionAccess<'_, '_>) -> Result<CopyRotationConstraint>;
    /// Downcasts to the concrete [`ChildOfConstraint`], erroring on any other constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `ChildOfConstraint`. Python errors from resolving the class or from the `isinstance` check
    /// are propagated.
    fn as_child_of(&self, access: SessionAccess<'_, '_>) -> Result<ChildOfConstraint>;
    /// Downcasts to the concrete [`LimitLocationConstraint`], erroring on any other constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `LimitLocationConstraint`. Python errors from resolving the class or from the `isinstance`
    /// check are propagated.
    fn as_limit_location(&self, access: SessionAccess<'_, '_>) -> Result<LimitLocationConstraint>;
    /// Downcasts to the concrete [`FollowPathConstraint`], erroring on any other constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `FollowPathConstraint`. Python errors from resolving the class or from the `isinstance`
    /// check are propagated.
    fn as_follow_path(&self, access: SessionAccess<'_, '_>) -> Result<FollowPathConstraint>;
    /// Downcasts to the concrete [`KinematicConstraint`] (Inverse Kinematics / IK), erroring on any
    /// other constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `KinematicConstraint`. Python errors from resolving the class or from the `isinstance` check
    /// are propagated.
    fn as_kinematic(&self, access: SessionAccess<'_, '_>) -> Result<KinematicConstraint>;
    /// Downcasts to the concrete [`DampedTrackConstraint`], erroring on any other constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `DampedTrackConstraint`. Python errors from resolving the class or from the `isinstance`
    /// check are propagated.
    fn as_damped_track(&self, access: SessionAccess<'_, '_>) -> Result<DampedTrackConstraint>;
    /// Downcasts to the concrete [`LockedTrackConstraint`], erroring on any other constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `LockedTrackConstraint`. Python errors from resolving the class or from the `isinstance`
    /// check are propagated.
    fn as_locked_track(&self, access: SessionAccess<'_, '_>) -> Result<LockedTrackConstraint>;
    /// Downcasts to the concrete [`FloorConstraint`], erroring on any other constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `FloorConstraint`. Python errors from resolving the class or from the `isinstance` check are
    /// propagated.
    fn as_floor(&self, access: SessionAccess<'_, '_>) -> Result<FloorConstraint>;
    /// Downcasts to the concrete [`StretchToConstraint`], erroring on any other constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `StretchToConstraint`. Python errors from resolving the class or from the `isinstance` check
    /// are propagated.
    fn as_stretch_to(&self, access: SessionAccess<'_, '_>) -> Result<StretchToConstraint>;
    /// Downcasts to the concrete [`PivotConstraint`], erroring on any other constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `PivotConstraint`. Python errors from resolving the class or from the `isinstance` check are
    /// propagated.
    fn as_pivot(&self, access: SessionAccess<'_, '_>) -> Result<PivotConstraint>;
    /// Downcasts to the concrete [`ClampToConstraint`], erroring on any other constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `ClampToConstraint`. Python errors from resolving the class or from the `isinstance` check
    /// are propagated.
    fn as_clamp_to(&self, access: SessionAccess<'_, '_>) -> Result<ClampToConstraint>;
    /// Downcasts to the concrete [`ArmatureConstraint`], erroring on any other constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `ArmatureConstraint`. Python errors from resolving the class or from the `isinstance` check
    /// are propagated.
    fn as_armature(&self, access: SessionAccess<'_, '_>) -> Result<ArmatureConstraint>;
    /// Downcasts to the concrete [`TransformCacheConstraint`], erroring on any other constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `TransformCacheConstraint`. Python errors from resolving the class or from the `isinstance`
    /// check are propagated.
    fn as_transform_cache(&self, access: SessionAccess<'_, '_>)
    -> Result<TransformCacheConstraint>;
    /// Downcasts to the concrete [`SplineIKConstraint`] (spline-driven IK), erroring on any other
    /// constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `SplineIKConstraint`. Python errors from resolving the class or from the `isinstance` check
    /// are propagated.
    fn as_spline_ik(&self, access: SessionAccess<'_, '_>) -> Result<SplineIKConstraint>;
    /// Downcasts to the concrete [`CopyScaleConstraint`], erroring on any other constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `CopyScaleConstraint`. Python errors from resolving the class or from the `isinstance` check
    /// are propagated.
    fn as_copy_scale(&self, access: SessionAccess<'_, '_>) -> Result<CopyScaleConstraint>;
    /// Downcasts to the concrete [`CopyTransformsConstraint`], erroring on any other constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `CopyTransformsConstraint`. Python errors from resolving the class or from the `isinstance`
    /// check are propagated.
    fn as_copy_transforms(&self, access: SessionAccess<'_, '_>)
    -> Result<CopyTransformsConstraint>;
    /// Downcasts to the concrete [`LimitDistanceConstraint`], erroring on any other constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `LimitDistanceConstraint`. Python errors from resolving the class or from the `isinstance`
    /// check are propagated.
    fn as_limit_distance(&self, access: SessionAccess<'_, '_>) -> Result<LimitDistanceConstraint>;
    /// Downcasts to the concrete [`LimitRotationConstraint`], erroring on any other constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `LimitRotationConstraint`. Python errors from resolving the class or from the `isinstance`
    /// check are propagated.
    fn as_limit_rotation(&self, access: SessionAccess<'_, '_>) -> Result<LimitRotationConstraint>;
    /// Downcasts to the concrete [`LimitScaleConstraint`], erroring on any other constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `LimitScaleConstraint`. Python errors from resolving the class or from the `isinstance`
    /// check are propagated.
    fn as_limit_scale(&self, access: SessionAccess<'_, '_>) -> Result<LimitScaleConstraint>;
    /// Downcasts to the concrete [`ActionConstraint`], erroring on any other constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `ActionConstraint`. Python errors from resolving the class or from the `isinstance` check
    /// are propagated.
    fn as_action(&self, access: SessionAccess<'_, '_>) -> Result<ActionConstraint>;
    /// Downcasts to the concrete [`CameraSolverConstraint`], erroring on any other constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `CameraSolverConstraint`. Python errors from resolving the class or from the `isinstance`
    /// check are propagated.
    fn as_camera_solver(&self, access: SessionAccess<'_, '_>) -> Result<CameraSolverConstraint>;
    /// Downcasts to the concrete [`FollowTrackConstraint`], erroring on any other constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `FollowTrackConstraint`. Python errors from resolving the class or from the `isinstance`
    /// check are propagated.
    fn as_follow_track(&self, access: SessionAccess<'_, '_>) -> Result<FollowTrackConstraint>;
    /// Downcasts to the concrete [`ObjectSolverConstraint`], erroring on any other constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `ObjectSolverConstraint`. Python errors from resolving the class or from the `isinstance`
    /// check are propagated.
    fn as_object_solver(&self, access: SessionAccess<'_, '_>) -> Result<ObjectSolverConstraint>;
    /// Downcasts to the concrete [`MaintainVolumeConstraint`], erroring on any other constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `MaintainVolumeConstraint`. Python errors from resolving the class or from the `isinstance`
    /// check are propagated.
    fn as_maintain_volume(&self, access: SessionAccess<'_, '_>)
    -> Result<MaintainVolumeConstraint>;
    /// Downcasts to the concrete [`TransformConstraint`] (distinct from the transform-cache
    /// constraint), erroring on any other constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `TransformConstraint`. Python errors from resolving the class or from the `isinstance` check
    /// are propagated.
    fn as_transform(&self, access: SessionAccess<'_, '_>) -> Result<TransformConstraint>;
    /// Downcasts to the concrete [`ShrinkwrapConstraint`] (the constraint, distinct from the
    /// shrinkwrap modifier), erroring on any other constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `ShrinkwrapConstraint`. Python errors from resolving the class or from the `isinstance`
    /// check are propagated.
    fn as_shrinkwrap(&self, access: SessionAccess<'_, '_>) -> Result<ShrinkwrapConstraint>;
    /// Downcasts to the concrete [`GeometryAttributeConstraint`], erroring on any other constraint type.
    ///
    /// # Errors
    ///
    /// Returns a Python `TypeError`, converted to `BlError::PyError`, when this constraint is not a
    /// `GeometryAttributeConstraint`. Python errors from resolving the class or from the
    /// `isinstance` check are propagated.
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
