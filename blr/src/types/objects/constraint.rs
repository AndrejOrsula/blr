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
    ChildOfConstraint, CopyLocationConstraint, CopyRotationConstraint, FollowPathConstraint,
    KinematicConstraint, LimitLocationConstraint, TrackToConstraint, TrackToConstraint_track_axis,
    TrackToConstraint_up_axis,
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
}
