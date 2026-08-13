//! Rigid-body ergonomics: enable a rigid body / constraint on an object and ensure the
//! scene has a rigid-body world. Settings fields come from the generated
//! `RigidBodyObjectMethods` / `RigidBodyConstraintMethods`; this adds the enable/read/
//! remove flow plus specs bundling the common settings.
use blr_sys::bpy::types::{
    Object, RigidBodyConstraint, RigidBodyConstraintMethods, RigidBodyConstraint_type,
    RigidBodyObject, RigidBodyObjectMethods, RigidBodyObject_collision_shape, RigidBodyObject_type,
};
use blr_sys::{PyObjectBase, PyTypeMarker};
use pyo3::{
    intern,
    types::{PyAnyMethods, PyDict},
};

use crate::runtime::SessionAccess;
use crate::types::objects::object::ObjectExt;
use crate::types::scene::scene_ext::SceneExt;
use crate::types::temp_override::TempOverride;
use crate::utils::pyx::{finish_with_cleanup, single_object_override};
use crate::{bpy, error::BlError, result::Result};

/// Common rigid-body settings, applied by [`crate::ObjectPhysicsExt::enable_rigid_body`].
#[derive(Clone, Debug)]
pub struct RigidBodySpec {
    /// Active (driven by the sim) or Passive.
    pub kind: RigidBodyObject_type,
    /// Collision-shape approximation.
    pub collision_shape: RigidBodyObject_collision_shape,
    /// Mass in kilograms.
    pub mass: f64,
    /// Surface friction coefficient.
    pub friction: f64,
    /// Bounciness (coefficient of restitution).
    pub restitution: f64,
    /// Animated body that drives the sim without being driven by it.
    pub kinematic: bool,
    /// Whether to use an explicit collision margin.
    pub use_margin: bool,
    /// Explicit collision margin distance.
    pub collision_margin: f64,
    /// Translational damping coefficient.
    pub linear_damping: f64,
    /// Rotational damping coefficient.
    pub angular_damping: f64,
    /// Whether the body may deactivate (sleep) when slow.
    pub use_deactivation: bool,
}

impl Default for RigidBodySpec {
    fn default() -> Self {
        Self {
            kind: RigidBodyObject_type::Active,
            collision_shape: RigidBodyObject_collision_shape::ConvexHull,
            mass: 1.0,
            friction: 0.5,
            restitution: 0.0,
            kinematic: false,
            use_margin: false,
            collision_margin: 0.04,
            linear_damping: 0.04,
            angular_damping: 0.1,
            use_deactivation: true,
        }
    }
}

impl RigidBodySpec {
    /// Active (driven by the sim) or Passive.
    pub fn kind(mut self, kind: RigidBodyObject_type) -> Self {
        self.kind = kind;
        self
    }
    /// Collision-shape approximation.
    pub fn collision_shape(mut self, shape: RigidBodyObject_collision_shape) -> Self {
        self.collision_shape = shape;
        self
    }
    /// Mass (kg).
    pub fn mass(mut self, mass: f64) -> Self {
        self.mass = mass;
        self
    }
    /// Surface friction.
    pub fn friction(mut self, friction: f64) -> Self {
        self.friction = friction;
        self
    }
    /// Bounciness.
    pub fn restitution(mut self, restitution: f64) -> Self {
        self.restitution = restitution;
        self
    }
    /// Animated body that drives the sim without being driven by it.
    pub fn kinematic(mut self, kinematic: bool) -> Self {
        self.kinematic = kinematic;
        self
    }
    /// Enables the collision margin and sets it.
    pub fn collision_margin(mut self, margin: f64) -> Self {
        self.use_margin = true;
        self.collision_margin = margin;
        self
    }
    /// Translational damping.
    pub fn linear_damping(mut self, damping: f64) -> Self {
        self.linear_damping = damping;
        self
    }
    /// Rotational damping.
    pub fn angular_damping(mut self, damping: f64) -> Self {
        self.angular_damping = damping;
        self
    }
    /// Whether the body may deactivate (sleep) when slow.
    pub fn use_deactivation(mut self, on: bool) -> Self {
        self.use_deactivation = on;
        self
    }
}

/// Common rigid-body-constraint settings. The two constrained objects are passed to
/// [`crate::ObjectPhysicsExt::enable_rigid_body_constraint`] as arguments — the generated
/// `Object` newtype is not `Clone`, so it is not stored in the spec.
#[derive(Clone, Debug)]
pub struct RigidBodyConstraintSpec {
    /// Joint type (Fixed, Hinge, Point, …).
    pub kind: RigidBodyConstraint_type,
    /// Whether the constraint is active in the simulation.
    pub enabled: bool,
    /// Disable collisions between the two constrained bodies.
    pub disable_collisions: bool,
    /// Whether the constraint can be broken.
    pub use_breaking: bool,
    /// Impulse threshold at which the constraint breaks.
    pub breaking_threshold: f64,
}

impl Default for RigidBodyConstraintSpec {
    fn default() -> Self {
        Self {
            kind: RigidBodyConstraint_type::Fixed,
            enabled: true,
            disable_collisions: true,
            use_breaking: false,
            breaking_threshold: 10.0,
        }
    }
}

impl RigidBodyConstraintSpec {
    /// Joint type.
    pub fn kind(mut self, kind: RigidBodyConstraint_type) -> Self {
        self.kind = kind;
        self
    }
    /// Whether the constraint is active.
    pub fn enabled(mut self, on: bool) -> Self {
        self.enabled = on;
        self
    }
    /// Disable collisions between the two constrained bodies.
    pub fn disable_collisions(mut self, on: bool) -> Self {
        self.disable_collisions = on;
        self
    }
    /// Enables breaking and sets its threshold.
    pub fn breaking_threshold(mut self, threshold: f64) -> Self {
        self.use_breaking = true;
        self.breaking_threshold = threshold;
        self
    }
}

fn apply_rigid_body(
    rb: &RigidBodyObject,
    access: SessionAccess<'_, '_>,
    spec: &RigidBodySpec,
) -> Result<()> {
    let py = access.raw_python();
    rb.set_type(py, &spec.kind)?;
    rb.set_collision_shape(py, &spec.collision_shape)?;
    rb.set_mass(py, spec.mass)?;
    rb.set_friction(py, spec.friction)?;
    rb.set_restitution(py, spec.restitution)?;
    rb.set_kinematic(py, spec.kinematic)?;
    rb.set_use_margin(py, spec.use_margin)?;
    rb.set_collision_margin(py, spec.collision_margin)?;
    rb.set_linear_damping(py, spec.linear_damping)?;
    rb.set_angular_damping(py, spec.angular_damping)?;
    rb.set_use_deactivation(py, spec.use_deactivation)?;
    Ok(())
}

fn apply_constraint(
    c: &RigidBodyConstraint,
    access: SessionAccess<'_, '_>,
    spec: &RigidBodyConstraintSpec,
    object1: &Object,
    object2: &Object,
) -> Result<()> {
    let py = access.raw_python();
    c.set_type(py, &spec.kind)?;
    c.set_enabled(py, spec.enabled)?;
    c.set_disable_collisions(py, spec.disable_collisions)?;
    c.set_object1(py, Some(object1.clone_ref(py)))?;
    c.set_object2(py, Some(object2.clone_ref(py)))?;
    c.set_use_breaking(py, spec.use_breaking)?;
    c.set_breaking_threshold(py, spec.breaking_threshold)?;
    Ok(())
}

pub(crate) fn enable_rigid_body(
    object: &Object,
    access: SessionAccess<'_, '_>,
    spec: &RigidBodySpec,
) -> Result<RigidBodyObject> {
    let py = access.raw_python();
    bpy::context::scene(py)?
        .ok_or_else(|| BlError::ValueError("There is no scene in the current context".to_string()))?
        .ensure_rigidbody_world(access)?;
    object.set_active(access)?;
    let bound = object.bind(py);
    {
        let overrides = single_object_override(py, bound.as_any())?;
        let mut guard = TempOverride::new(access, &overrides)?;
        let primary = bpy::ops_call(py, "rigidbody", "object_add", &PyDict::new(py)).map(|_| ());
        finish_with_cleanup(primary, guard.close(access))?;
    }
    let rb = rigid_body_object(object, access)?.ok_or_else(|| {
        BlError::ValueError("rigidbody.object_add did not add a rigid body".to_string())
    })?;
    apply_rigid_body(&rb, access, spec)?;
    Ok(rb)
}

pub(crate) fn rigid_body_object(
    object: &Object,
    access: SessionAccess<'_, '_>,
) -> Result<Option<RigidBodyObject>> {
    let py = access.raw_python();
    let value = object.bind(py).getattr(intern!(py, "rigid_body"))?;
    if value.is_none() {
        return Ok(None);
    }
    Ok(Some(value.extract()?))
}

pub(crate) fn remove_rigid_body(object: &Object, access: SessionAccess<'_, '_>) -> Result<()> {
    let py = access.raw_python();
    object.set_active(access)?;
    let bound = object.bind(py);
    let overrides = single_object_override(py, bound.as_any())?;
    let mut guard = TempOverride::new(access, &overrides)?;
    let primary = bpy::ops_call(py, "rigidbody", "object_remove", &PyDict::new(py)).map(|_| ());
    finish_with_cleanup(primary, guard.close(access))
}

pub(crate) fn enable_rigid_body_constraint(
    object: &Object,
    access: SessionAccess<'_, '_>,
    spec: &RigidBodyConstraintSpec,
    object1: &Object,
    object2: &Object,
) -> Result<RigidBodyConstraint> {
    let py = access.raw_python();
    bpy::context::scene(py)?
        .ok_or_else(|| BlError::ValueError("There is no scene in the current context".to_string()))?
        .ensure_rigidbody_world(access)?;
    object.set_active(access)?;
    let bound = object.bind(py);
    {
        let overrides = single_object_override(py, bound.as_any())?;
        let mut guard = TempOverride::new(access, &overrides)?;
        let primary =
            bpy::ops_call(py, "rigidbody", "constraint_add", &PyDict::new(py)).map(|_| ());
        finish_with_cleanup(primary, guard.close(access))?;
    }
    let con = rigid_body_constraint_object(object, access)?.ok_or_else(|| {
        BlError::ValueError("rigidbody.constraint_add did not add a constraint".to_string())
    })?;
    apply_constraint(&con, access, spec, object1, object2)?;
    Ok(con)
}

pub(crate) fn rigid_body_constraint_object(
    object: &Object,
    access: SessionAccess<'_, '_>,
) -> Result<Option<RigidBodyConstraint>> {
    let py = access.raw_python();
    let value = object
        .bind(py)
        .getattr(intern!(py, "rigid_body_constraint"))?;
    if value.is_none() {
        return Ok(None);
    }
    Ok(Some(value.extract()?))
}

pub(crate) fn remove_rigid_body_constraint(
    object: &Object,
    access: SessionAccess<'_, '_>,
) -> Result<()> {
    let py = access.raw_python();
    object.set_active(access)?;
    let bound = object.bind(py);
    let overrides = single_object_override(py, bound.as_any())?;
    let mut guard = TempOverride::new(access, &overrides)?;
    let primary = bpy::ops_call(py, "rigidbody", "constraint_remove", &PyDict::new(py)).map(|_| ());
    finish_with_cleanup(primary, guard.close(access))
}
