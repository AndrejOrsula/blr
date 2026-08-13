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
use crate::utils::{
    pyx::{finish_with_cleanup, single_object_override},
    transaction::{self, RollbackRunner},
};
use crate::{bpy, error::BlError, result::Result};

use super::transactional::configure_existing;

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
    runner: &mut RollbackRunner<'_>,
    rb: &RigidBodyObject,
    access: SessionAccess<'_, '_>,
    spec: &RigidBodySpec,
) -> Result<()> {
    let py = access.raw_python();
    runner.non_restorable_step(|| rb.set_type(py, &spec.kind).map_err(Into::into))?;
    runner.non_restorable_step(|| {
        rb.set_collision_shape(py, &spec.collision_shape)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| rb.set_mass(py, spec.mass).map_err(Into::into))?;
    runner.non_restorable_step(|| rb.set_friction(py, spec.friction).map_err(Into::into))?;
    runner.non_restorable_step(|| rb.set_restitution(py, spec.restitution).map_err(Into::into))?;
    runner.non_restorable_step(|| rb.set_kinematic(py, spec.kinematic).map_err(Into::into))?;
    runner.non_restorable_step(|| rb.set_use_margin(py, spec.use_margin).map_err(Into::into))?;
    runner.non_restorable_step(|| {
        rb.set_collision_margin(py, spec.collision_margin)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        rb.set_linear_damping(py, spec.linear_damping)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        rb.set_angular_damping(py, spec.angular_damping)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        rb.set_use_deactivation(py, spec.use_deactivation)
            .map_err(Into::into)
    })?;
    Ok(())
}

fn apply_constraint(
    runner: &mut RollbackRunner<'_>,
    c: &RigidBodyConstraint,
    access: SessionAccess<'_, '_>,
    spec: &RigidBodyConstraintSpec,
    object1: &Object,
    object2: &Object,
) -> Result<()> {
    let py = access.raw_python();
    runner.non_restorable_step(|| c.set_type(py, &spec.kind).map_err(Into::into))?;
    runner.non_restorable_step(|| c.set_enabled(py, spec.enabled).map_err(Into::into))?;
    runner.non_restorable_step(|| {
        c.set_disable_collisions(py, spec.disable_collisions)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        c.set_object1(py, Some(object1.clone_ref(py)))
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        c.set_object2(py, Some(object2.clone_ref(py)))
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        c.set_use_breaking(py, spec.use_breaking)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        c.set_breaking_threshold(py, spec.breaking_threshold)
            .map_err(Into::into)
    })?;
    Ok(())
}

struct RigidBodySnapshot {
    kind: RigidBodyObject_type,
    collision_shape: RigidBodyObject_collision_shape,
    mass: f64,
    friction: f64,
    restitution: f64,
    kinematic: bool,
    use_margin: bool,
    collision_margin: f64,
    linear_damping: f64,
    angular_damping: f64,
    use_deactivation: bool,
}

fn snapshot_rigid_body(rb: &RigidBodyObject, py: pyo3::Python<'_>) -> Result<RigidBodySnapshot> {
    Ok(RigidBodySnapshot {
        kind: rb.r#type(py)?,
        collision_shape: rb.collision_shape(py)?,
        mass: rb.mass(py)?,
        friction: rb.friction(py)?,
        restitution: rb.restitution(py)?,
        kinematic: rb.kinematic(py)?,
        use_margin: rb.use_margin(py)?,
        collision_margin: rb.collision_margin(py)?,
        linear_damping: rb.linear_damping(py)?,
        angular_damping: rb.angular_damping(py)?,
        use_deactivation: rb.use_deactivation(py)?,
    })
}

fn restore_rigid_body(
    rb: &RigidBodyObject,
    py: pyo3::Python<'_>,
    snapshot: RigidBodySnapshot,
) -> Result<()> {
    let mut result = rb.set_mass(py, snapshot.mass).map_err(Into::into);
    for step in [
        rb.set_friction(py, snapshot.friction).map_err(Into::into),
        rb.set_restitution(py, snapshot.restitution)
            .map_err(Into::into),
        rb.set_kinematic(py, snapshot.kinematic).map_err(Into::into),
        rb.set_use_margin(py, snapshot.use_margin)
            .map_err(Into::into),
        rb.set_collision_margin(py, snapshot.collision_margin)
            .map_err(Into::into),
        rb.set_linear_damping(py, snapshot.linear_damping)
            .map_err(Into::into),
        rb.set_angular_damping(py, snapshot.angular_damping)
            .map_err(Into::into),
        rb.set_use_deactivation(py, snapshot.use_deactivation)
            .map_err(Into::into),
        rb.set_collision_shape(py, &snapshot.collision_shape)
            .map_err(Into::into),
        rb.set_type(py, &snapshot.kind).map_err(Into::into),
    ] {
        result = finish_with_cleanup(result, step);
    }
    result
}

struct ConstraintSnapshot {
    kind: RigidBodyConstraint_type,
    enabled: bool,
    disable_collisions: bool,
    object1: Option<Object>,
    object2: Option<Object>,
    use_breaking: bool,
    breaking_threshold: f64,
}

fn snapshot_constraint(
    constraint: &RigidBodyConstraint,
    py: pyo3::Python<'_>,
) -> Result<ConstraintSnapshot> {
    Ok(ConstraintSnapshot {
        kind: constraint.r#type(py)?,
        enabled: constraint.enabled(py)?,
        disable_collisions: constraint.disable_collisions(py)?,
        object1: constraint.object1(py)?,
        object2: constraint.object2(py)?,
        use_breaking: constraint.use_breaking(py)?,
        breaking_threshold: constraint.breaking_threshold(py)?,
    })
}

fn restore_constraint(
    constraint: &RigidBodyConstraint,
    py: pyo3::Python<'_>,
    snapshot: ConstraintSnapshot,
) -> Result<()> {
    let mut result = constraint
        .set_enabled(py, snapshot.enabled)
        .map_err(Into::into);
    for step in [
        constraint
            .set_disable_collisions(py, snapshot.disable_collisions)
            .map_err(Into::into),
        constraint
            .set_object1(py, snapshot.object1)
            .map_err(Into::into),
        constraint
            .set_object2(py, snapshot.object2)
            .map_err(Into::into),
        constraint
            .set_use_breaking(py, snapshot.use_breaking)
            .map_err(Into::into),
        constraint
            .set_breaking_threshold(py, snapshot.breaking_threshold)
            .map_err(Into::into),
        constraint.set_type(py, &snapshot.kind).map_err(Into::into),
    ] {
        result = finish_with_cleanup(result, step);
    }
    result
}

fn rigidbody_operator(
    object: &Object,
    access: SessionAccess<'_, '_>,
    operator: &'static str,
) -> Result<()> {
    let py = access.raw_python();
    object.set_active(access)?;
    let overrides = single_object_override(py, object.bind(py).as_any())?;
    let mut guard = TempOverride::new(access, &overrides)?;
    let primary = bpy::ops_call(py, "rigidbody", operator, &PyDict::new(py)).map(|_| ());
    finish_with_cleanup(primary, guard.close(access))
}

pub(crate) fn enable_rigid_body(
    object: &Object,
    access: SessionAccess<'_, '_>,
    spec: &RigidBodySpec,
) -> Result<RigidBodyObject> {
    let py = access.raw_python();
    if let Some(existing) = rigid_body_object(object, access)? {
        let snapshot = snapshot_rigid_body(&existing, py)?;
        let rollback = existing.clone_ref(py);
        return configure_existing(
            "configure existing rigid body",
            move || restore_rigid_body(&rollback, py, snapshot),
            |runner| {
                apply_rigid_body(runner, &existing, access, spec)?;
                Ok(existing)
            },
        );
    }

    let scene = bpy::context::scene(py)?.ok_or_else(|| {
        BlError::ValueError("There is no scene in the current context".to_owned())
    })?;
    let world_missing = scene
        .bind(py)
        .getattr(intern!(py, "rigidbody_world"))?
        .is_none();
    transaction::run("enable rigid body", |runner| {
        if world_missing {
            runner.irreversible_step(|| scene.ensure_rigidbody_world(access))?;
        }
        runner.non_restorable_step(|| rigidbody_operator(object, access, "object_add"))?;
        runner.register_rollback(move || remove_rigid_body(object, access));
        let rb = rigid_body_object(object, access)?.ok_or_else(|| {
            BlError::ValueError("rigidbody.object_add did not add a rigid body".to_owned())
        })?;
        apply_rigid_body(runner, &rb, access, spec)?;
        Ok(rb)
    })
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
    rigidbody_operator(object, access, "object_remove")
}

pub(crate) fn enable_rigid_body_constraint(
    object: &Object,
    access: SessionAccess<'_, '_>,
    spec: &RigidBodyConstraintSpec,
    object1: &Object,
    object2: &Object,
) -> Result<RigidBodyConstraint> {
    let py = access.raw_python();
    if let Some(existing) = rigid_body_constraint_object(object, access)? {
        let snapshot = snapshot_constraint(&existing, py)?;
        let rollback = existing.clone_ref(py);
        return configure_existing(
            "configure existing rigid-body constraint",
            move || restore_constraint(&rollback, py, snapshot),
            |runner| {
                apply_constraint(runner, &existing, access, spec, object1, object2)?;
                Ok(existing)
            },
        );
    }

    let scene = bpy::context::scene(py)?.ok_or_else(|| {
        BlError::ValueError("There is no scene in the current context".to_owned())
    })?;
    let world_missing = scene
        .bind(py)
        .getattr(intern!(py, "rigidbody_world"))?
        .is_none();
    transaction::run("enable rigid-body constraint", |runner| {
        if world_missing {
            runner.irreversible_step(|| scene.ensure_rigidbody_world(access))?;
        }
        runner.non_restorable_step(|| rigidbody_operator(object, access, "constraint_add"))?;
        runner.register_rollback(move || remove_rigid_body_constraint(object, access));
        let constraint = rigid_body_constraint_object(object, access)?.ok_or_else(|| {
            BlError::ValueError("rigidbody.constraint_add did not add a constraint".to_owned())
        })?;
        apply_constraint(runner, &constraint, access, spec, object1, object2)?;
        Ok(constraint)
    })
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
    rigidbody_operator(object, access, "constraint_remove")
}
