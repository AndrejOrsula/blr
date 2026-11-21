//! Rigid-body ergonomics: enable a rigid body / constraint on an object and ensure the
//! scene has a rigid-body world. Settings fields come from the generated
//! `RigidBodyObjectMethods` / `RigidBodyConstraintMethods`; this adds the enable/read/
//! remove flow plus specs bundling the common settings.
use blr_sys::bpy::types::{
    Object, RigidBodyConstraint, RigidBodyConstraint_type, RigidBodyConstraintMethods,
    RigidBodyObject, RigidBodyObject_collision_shape, RigidBodyObject_type, RigidBodyObjectMethods,
};
use blr_sys::{PyObjectBase, PyTypeMarker};
use pyo3::types::{PyAnyMethods, PyDict};
use pyo3::{Python, intern};

use crate::bpy;
use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::types::objects::mesh_geometry;
use crate::types::temp_override::TempOverride;
use crate::utils::python_helpers;
use crate::utils::transaction::{self, DispatchOutcome, RollbackRunner};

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
    /// Checks that all configured numbers are finite Blender floats.
    /// Blender may still clamp values to property-specific hard ranges.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `mass`, `friction`, `restitution`, `collision_margin`,
    /// `linear_damping` or `angular_damping` is not finite or not representable as a Blender
    /// float.
    pub fn validate(&self) -> Result<()> {
        for (name, value) in [
            ("mass", self.mass),
            ("friction", self.friction),
            ("restitution", self.restitution),
            ("collision_margin", self.collision_margin),
            ("linear_damping", self.linear_damping),
            ("angular_damping", self.angular_damping),
        ] {
            super::numeric::validate_f32(name, value)?;
        }
        Ok(())
    }

    /// Active (driven by the sim) or Passive.
    #[must_use]
    pub fn kind(mut self, kind: RigidBodyObject_type) -> Self {
        self.kind = kind;
        self
    }
    /// Collision-shape approximation.
    #[must_use]
    pub fn collision_shape(mut self, shape: RigidBodyObject_collision_shape) -> Self {
        self.collision_shape = shape;
        self
    }
    /// Mass (kg).
    #[must_use]
    pub fn mass(mut self, mass: f64) -> Self {
        self.mass = mass;
        self
    }
    /// Surface friction.
    #[must_use]
    pub fn friction(mut self, friction: f64) -> Self {
        self.friction = friction;
        self
    }
    /// Bounciness.
    #[must_use]
    pub fn restitution(mut self, restitution: f64) -> Self {
        self.restitution = restitution;
        self
    }
    /// Animated body that drives the sim without being driven by it.
    #[must_use]
    pub fn kinematic(mut self, kinematic: bool) -> Self {
        self.kinematic = kinematic;
        self
    }

    /// Sets whether the collision margin is active without changing its stored value.
    ///
    /// [`collision_margin`](Self::collision_margin) enables the margin, so the last of these
    /// calls sets the final flag. A disabled margin retains its configured value:
    ///
    /// ```ignore
    /// let spec = RigidBodySpec::default()
    ///     .collision_margin(0.02)
    ///     .use_margin(false);
    /// assert_eq!(spec.collision_margin, 0.02);
    /// assert!(!spec.use_margin);
    /// ```
    #[must_use]
    pub fn use_margin(mut self, on: bool) -> Self {
        self.use_margin = on;
        self
    }

    /// Enables the collision margin and sets it.
    #[must_use]
    pub fn collision_margin(mut self, margin: f64) -> Self {
        self.use_margin = true;
        self.collision_margin = margin;
        self
    }
    /// Translational damping.
    #[must_use]
    pub fn linear_damping(mut self, damping: f64) -> Self {
        self.linear_damping = damping;
        self
    }
    /// Rotational damping.
    #[must_use]
    pub fn angular_damping(mut self, damping: f64) -> Self {
        self.angular_damping = damping;
        self
    }
    /// Whether the body may deactivate (sleep) when slow.
    #[must_use]
    pub fn use_deactivation(mut self, on: bool) -> Self {
        self.use_deactivation = on;
        self
    }
}

/// Common rigid-body-constraint settings.
///
/// The two constrained objects are passed to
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
    /// Checks that the breaking threshold is a finite Blender float.
    /// Blender may still clamp it to its property-specific hard range.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `breaking_threshold` is not finite or not representable
    /// as a Blender float.
    pub fn validate(&self) -> Result<()> {
        super::numeric::validate_f32("breaking_threshold", self.breaking_threshold)
    }

    /// Joint type.
    #[must_use]
    pub fn kind(mut self, kind: RigidBodyConstraint_type) -> Self {
        self.kind = kind;
        self
    }
    /// Whether the constraint is active.
    #[must_use]
    pub fn enabled(mut self, on: bool) -> Self {
        self.enabled = on;
        self
    }
    /// Disable collisions between the two constrained bodies.
    #[must_use]
    pub fn disable_collisions(mut self, on: bool) -> Self {
        self.disable_collisions = on;
        self
    }

    /// Sets whether breaking is enabled without changing its stored threshold.
    ///
    /// [`breaking_threshold`](Self::breaking_threshold) enables breaking, so the last of these
    /// calls sets the final flag. A disabled constraint retains its threshold:
    ///
    /// ```ignore
    /// let spec = RigidBodyConstraintSpec::default()
    ///     .breaking_threshold(12.0)
    ///     .use_breaking(false);
    /// assert_eq!(spec.breaking_threshold, 12.0);
    /// assert!(!spec.use_breaking);
    /// ```
    #[must_use]
    pub fn use_breaking(mut self, on: bool) -> Self {
        self.use_breaking = on;
        self
    }

    /// Enables breaking and sets its threshold.
    #[must_use]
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
    runner.non_restorable_step(|| {
        rb.set_type(access.checked_python()?, &spec.kind)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        rb.set_collision_shape(access.checked_python()?, &spec.collision_shape)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        rb.set_mass(access.checked_python()?, spec.mass)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        rb.set_friction(access.checked_python()?, spec.friction)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        rb.set_restitution(access.checked_python()?, spec.restitution)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        rb.set_kinematic(access.checked_python()?, spec.kinematic)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        rb.set_use_margin(access.checked_python()?, spec.use_margin)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        rb.set_collision_margin(access.checked_python()?, spec.collision_margin)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        rb.set_linear_damping(access.checked_python()?, spec.linear_damping)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        rb.set_angular_damping(access.checked_python()?, spec.angular_damping)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        rb.set_use_deactivation(access.checked_python()?, spec.use_deactivation)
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
    runner.non_restorable_step(|| {
        c.set_type(access.checked_python()?, &spec.kind)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        c.set_enabled(access.checked_python()?, spec.enabled)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        c.set_disable_collisions(access.checked_python()?, spec.disable_collisions)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        let py = access.checked_python()?;
        c.set_object1(py, Some(object1.clone_ref(py)))
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        let py = access.checked_python()?;
        c.set_object2(py, Some(object2.clone_ref(py)))
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        c.set_use_breaking(access.checked_python()?, spec.use_breaking)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        c.set_breaking_threshold(access.checked_python()?, spec.breaking_threshold)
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

fn snapshot_rigid_body(rb: &RigidBodyObject, py: Python<'_>) -> Result<RigidBodySnapshot> {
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
    access: SessionAccess<'_, '_>,
    snapshot: &RigidBodySnapshot,
) -> Result<()> {
    let mut result = access
        .checked_python()
        .and_then(|py| rb.set_mass(py, snapshot.mass).map_err(Into::into));
    for step in [
        access
            .checked_python()
            .and_then(|py| rb.set_friction(py, snapshot.friction).map_err(Into::into)),
        access.checked_python().and_then(|py| {
            rb.set_restitution(py, snapshot.restitution)
                .map_err(Into::into)
        }),
        access
            .checked_python()
            .and_then(|py| rb.set_kinematic(py, snapshot.kinematic).map_err(Into::into)),
        access.checked_python().and_then(|py| {
            rb.set_use_margin(py, snapshot.use_margin)
                .map_err(Into::into)
        }),
        access.checked_python().and_then(|py| {
            rb.set_collision_margin(py, snapshot.collision_margin)
                .map_err(Into::into)
        }),
        access.checked_python().and_then(|py| {
            rb.set_linear_damping(py, snapshot.linear_damping)
                .map_err(Into::into)
        }),
        access.checked_python().and_then(|py| {
            rb.set_angular_damping(py, snapshot.angular_damping)
                .map_err(Into::into)
        }),
        access.checked_python().and_then(|py| {
            rb.set_use_deactivation(py, snapshot.use_deactivation)
                .map_err(Into::into)
        }),
        access.checked_python().and_then(|py| {
            rb.set_collision_shape(py, &snapshot.collision_shape)
                .map_err(Into::into)
        }),
        access
            .checked_python()
            .and_then(|py| rb.set_type(py, &snapshot.kind).map_err(Into::into)),
    ] {
        result = python_helpers::finish_with_cleanup(result, step);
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
    py: Python<'_>,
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
    access: SessionAccess<'_, '_>,
    snapshot: ConstraintSnapshot,
) -> Result<()> {
    let mut result = access.checked_python().and_then(|py| {
        constraint
            .set_enabled(py, snapshot.enabled)
            .map_err(Into::into)
    });
    for step in [
        access.checked_python().and_then(|py| {
            constraint
                .set_disable_collisions(py, snapshot.disable_collisions)
                .map_err(Into::into)
        }),
        access.checked_python().and_then(|py| {
            constraint
                .set_object1(py, snapshot.object1)
                .map_err(Into::into)
        }),
        access.checked_python().and_then(|py| {
            constraint
                .set_object2(py, snapshot.object2)
                .map_err(Into::into)
        }),
        access.checked_python().and_then(|py| {
            constraint
                .set_use_breaking(py, snapshot.use_breaking)
                .map_err(Into::into)
        }),
        access.checked_python().and_then(|py| {
            constraint
                .set_breaking_threshold(py, snapshot.breaking_threshold)
                .map_err(Into::into)
        }),
        access
            .checked_python()
            .and_then(|py| constraint.set_type(py, &snapshot.kind).map_err(Into::into)),
    ] {
        result = python_helpers::finish_with_cleanup(result, step);
    }
    result
}

fn object_role_pointer(
    object: &Object,
    py: Python<'_>,
    role: &'static str,
) -> Result<Option<usize>> {
    let value = object.bind(py).getattr(role)?;
    if value.is_none() {
        Ok(None)
    } else {
        Ok(Some(python_helpers::rna_pointer(value.as_any())?))
    }
}

fn partial(operation: &'static str, completed_steps: usize, source: BlError) -> BlError {
    BlError::PartialMutation {
        operation,
        completed_steps,
        source: Box::new(source),
    }
}

fn with_secondary(primary: BlError, secondary: BlError) -> BlError {
    BlError::PrimaryAndCleanup {
        primary: Box::new(primary),
        cleanup: Box::new(secondary),
    }
}

/// An override exit happens after the rigid-body operator.  Preserve structural uncertainty when
/// that exit fails after the operator itself returned success.
fn finish_with_mutation_cleanup<T>(
    operation: &'static str,
    primary: DispatchOutcome<T>,
    cleanup: Result<()>,
) -> DispatchOutcome<T> {
    match primary {
        DispatchOutcome::Blocked(primary) => match cleanup {
            Ok(()) => DispatchOutcome::Blocked(primary),
            Err(cleanup) => {
                tracing::warn!(
                    primary_category = primary.tracing_category(),
                    cleanup_category = cleanup.tracing_category(),
                    "cleanup failed after primary operation failed; preserving both errors",
                );
                DispatchOutcome::Blocked(with_secondary(primary, cleanup))
            }
        },
        DispatchOutcome::Attempted(Ok(value)) => match cleanup {
            Ok(()) => DispatchOutcome::Attempted(Ok(value)),
            Err(cleanup) => DispatchOutcome::Attempted(Err(partial(operation, 1, cleanup))),
        },
        DispatchOutcome::Attempted(Err(primary)) => {
            DispatchOutcome::Attempted(python_helpers::finish_with_cleanup(Err(primary), cleanup))
        }
    }
}

fn classify_add_rigidbody_role<Cleanup>(
    operator: &'static str,
    role: &'static str,
    operation: &'static str,
    operator_result: DispatchOutcome<()>,
    after: impl FnOnce() -> Result<Option<usize>>,
    cleanup: Cleanup,
) -> DispatchOutcome<usize>
where
    Cleanup: FnOnce(usize) -> Result<()>,
{
    let operator_result = match operator_result {
        DispatchOutcome::Blocked(error) => {
            return DispatchOutcome::Blocked(error);
        }
        DispatchOutcome::Attempted(result) => result,
    };
    let result = match (operator_result, after()) {
        (Err(source), Err(probe)) => Err(partial(operation, 0, with_secondary(source, probe))),
        (Err(source), Ok(None)) => {
            // The exact pre/post RNA state proves that no new role is visible, but the dispatched
            // operator may still have changed hidden state.
            Err(partial(operation, 0, source))
        }
        (Err(source), Ok(Some(pointer))) => {
            // The operator failed after creating a role. The pointer delta proves ownership of
            // this exact value; cleanup must not resolve a name or touch a foreign handle.
            let source = partial(operation, 0, source);
            match cleanup(pointer) {
                Ok(()) => Err(source),
                Err(cleanup) => Err(with_secondary(source, cleanup)),
            }
        }
        (Ok(()), Err(probe)) => Err(partial(operation, 0, probe)),
        (Ok(()), Ok(Some(pointer))) => Ok(pointer),
        (Ok(()), Ok(None)) => Err(partial(
            operation,
            0,
            BlError::ValueError(format!(
                "{operator}. operator reported success but did not create {role}"
            )),
        )),
    };
    DispatchOutcome::Attempted(result)
}

fn add_rigidbody_role(
    object: &Object,
    access: SessionAccess<'_, '_>,
    operator: &'static str,
    remove_operator: &'static str,
    role: &'static str,
    operation: &'static str,
) -> DispatchOutcome<usize> {
    let py = match access.checked_python() {
        Ok(py) => py,
        Err(error) => return DispatchOutcome::Blocked(error),
    };
    let before = match object_role_pointer(object, py, role) {
        Ok(before) => before,
        Err(error) => return DispatchOutcome::Blocked(error),
    };
    if before.is_some() {
        return DispatchOutcome::Blocked(BlError::ValueError(format!(
            "cannot add {role}: the object already has this role"
        )));
    }

    let operator_result = rigidbody_operator(object, access, operator, operation);
    classify_add_rigidbody_role(
        operator,
        role,
        operation,
        operator_result,
        || {
            access
                .checked_python()
                .and_then(|py| object_role_pointer(object, py, role))
        },
        |pointer| {
            remove_rigidbody_role(
                object,
                access,
                remove_operator,
                role,
                Some(pointer),
                operation,
            )
        },
    )
}

fn classify_remove_rigidbody_role(
    before: Option<usize>,
    operator_result: DispatchOutcome<()>,
    after: impl FnOnce() -> Result<Option<usize>>,
    operation: &'static str,
) -> Result<()> {
    let operator_result = match operator_result {
        DispatchOutcome::Blocked(error) => return Err(error),
        DispatchOutcome::Attempted(result) => result,
    };
    match (operator_result, after()) {
        (Err(source), Err(probe)) => Err(partial(operation, 0, with_secondary(source, probe))),
        (Err(source), Ok(_)) => {
            // Rigid-body removal has no inverse. Any operator error is therefore structural even
            // when the pointer happens to remain unchanged; hidden settings may have changed.
            Err(partial(operation, 0, source))
        }
        (Ok(()), Err(probe)) => Err(partial(operation, 0, probe)),
        (Ok(()), Ok(after)) => {
            if before.is_some() && after.is_none() {
                Ok(())
            } else {
                Err(partial(
                    operation,
                    0,
                    BlError::ValueError(format!(
                        "operator did not remove rigid-body role: before {before:?}, after {after:?}"
                    )),
                ))
            }
        }
    }
}

fn remove_rigidbody_role(
    object: &Object,
    access: SessionAccess<'_, '_>,
    operator: &'static str,
    role: &'static str,
    expected: Option<usize>,
    operation: &'static str,
) -> Result<()> {
    let py = access.checked_python()?;
    let before = object_role_pointer(object, py, role)?;
    if let Some(expected) = expected
        && before != Some(expected)
    {
        // A rollback is idempotent only when the exact value is already gone. Never remove a
        // different role value that could have been installed by another owner.
        if before.is_none() {
            return Ok(());
        }
        return Err(BlError::ValueError(format!(
            "refusing to remove a different {role} during rollback: expected {expected}, got {before:?}"
        )));
    }

    let operator_result = rigidbody_operator(object, access, operator, operation);
    classify_remove_rigidbody_role(
        before,
        operator_result,
        || {
            access
                .checked_python()
                .and_then(|py| object_role_pointer(object, py, role))
        },
        operation,
    )
}

fn rigidbody_operator(
    object: &Object,
    access: SessionAccess<'_, '_>,
    operator: &'static str,
    operation: &'static str,
) -> DispatchOutcome<()> {
    let py = match access.checked_python() {
        Ok(py) => py,
        Err(error) => return DispatchOutcome::Blocked(error),
    };
    let overrides = match python_helpers::single_object_override(py, object.bind(py).as_any()) {
        Ok(overrides) => overrides,
        Err(error) => return DispatchOutcome::Blocked(error),
    };
    let mut guard = match TempOverride::try_new(access, &overrides) {
        Ok(guard) => guard,
        Err(error) => return DispatchOutcome::Blocked(error),
    };
    let primary = match access.checked_python() {
        Ok(py) => mesh_geometry::fenced_outcome(|| {
            bpy::ops_call(py, "rigidbody", operator, &PyDict::new(py)).map(|_| ())
        }),
        Err(error) => DispatchOutcome::Blocked(error),
    };
    finish_with_mutation_cleanup(operation, primary, guard.close(access))
}

pub(crate) fn enable_rigid_body(
    object: &Object,
    access: SessionAccess<'_, '_>,
    spec: &RigidBodySpec,
) -> Result<RigidBodyObject> {
    use crate::types::scene::scene_ext::SceneExt;

    spec.validate()?;
    let py = access.checked_python()?;
    if let Some(existing) = rigid_body_object(object, access)? {
        let snapshot = snapshot_rigid_body(&existing, py)?;
        let rollback = existing.clone_ref(py);
        return super::transactional::configure_existing(
            "configure existing rigid body",
            move || restore_rigid_body(&rollback, access, &snapshot),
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
        let pointer = runner.non_restorable_dispatch(|| {
            add_rigidbody_role(
                object,
                access,
                "object_add",
                "object_remove",
                "rigid_body",
                "enable rigid body",
            )
        })?;
        runner.register_rollback(move || {
            remove_rigidbody_role(
                object,
                access,
                "object_remove",
                "rigid_body",
                Some(pointer),
                "rollback rigid body",
            )
        });
        let rb = runner.non_restorable_step(|| {
            let py = access.checked_python()?;
            let actual = object_role_pointer(object, py, "rigid_body")?;
            if actual != Some(pointer) {
                return Err(BlError::ValueError(format!(
                    "rigidbody.object_add returned an unexpected rigid-body identity: expected {pointer}, got {actual:?}"
                )));
            }
            object
                .bind(py)
                .getattr(intern!(py, "rigid_body"))?
                .extract::<RigidBodyObject>()
                .map_err(Into::into)
        })?;
        apply_rigid_body(runner, &rb, access, spec)?;
        Ok(rb)
    })
}

pub(crate) fn rigid_body_object(
    object: &Object,
    access: SessionAccess<'_, '_>,
) -> Result<Option<RigidBodyObject>> {
    let py = access.checked_python()?;
    let value = object.bind(py).getattr(intern!(py, "rigid_body"))?;
    if value.is_none() {
        return Ok(None);
    }
    Ok(Some(value.extract()?))
}

pub(crate) fn remove_rigid_body(object: &Object, access: SessionAccess<'_, '_>) -> Result<()> {
    let expected = object_role_pointer(object, access.checked_python()?, "rigid_body")?;
    remove_rigidbody_role(
        object,
        access,
        "object_remove",
        "rigid_body",
        expected,
        "remove rigid body",
    )
}

pub(crate) fn enable_rigid_body_constraint(
    object: &Object,
    access: SessionAccess<'_, '_>,
    spec: &RigidBodyConstraintSpec,
    object1: &Object,
    object2: &Object,
) -> Result<RigidBodyConstraint> {
    use crate::types::scene::scene_ext::SceneExt;

    spec.validate()?;
    let py = access.checked_python()?;
    if let Some(existing) = rigid_body_constraint_object(object, access)? {
        let snapshot = snapshot_constraint(&existing, py)?;
        let rollback = existing.clone_ref(py);
        return super::transactional::configure_existing(
            "configure existing rigid-body constraint",
            move || restore_constraint(&rollback, access, snapshot),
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
        let pointer = runner.non_restorable_dispatch(|| {
            add_rigidbody_role(
                object,
                access,
                "constraint_add",
                "constraint_remove",
                "rigid_body_constraint",
                "enable rigid-body constraint",
            )
        })?;
        runner.register_rollback(move || {
            remove_rigidbody_role(
                object,
                access,
                "constraint_remove",
                "rigid_body_constraint",
                Some(pointer),
                "rollback rigid-body constraint",
            )
        });
        let constraint = runner.non_restorable_step(|| {
            let py = access.checked_python()?;
            let actual = object_role_pointer(object, py, "rigid_body_constraint")?;
            if actual != Some(pointer) {
                return Err(BlError::ValueError(format!(
                    "rigidbody.constraint_add returned an unexpected constraint identity: expected {pointer}, got {actual:?}"
                )));
            }
            object
                .bind(py)
                .getattr(intern!(py, "rigid_body_constraint"))?
                .extract::<RigidBodyConstraint>()
                .map_err(Into::into)
        })?;
        apply_constraint(runner, &constraint, access, spec, object1, object2)?;
        Ok(constraint)
    })
}

pub(crate) fn rigid_body_constraint_object(
    object: &Object,
    access: SessionAccess<'_, '_>,
) -> Result<Option<RigidBodyConstraint>> {
    let py = access.checked_python()?;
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
    let expected = object_role_pointer(object, access.checked_python()?, "rigid_body_constraint")?;
    remove_rigidbody_role(
        object,
        access,
        "constraint_remove",
        "rigid_body_constraint",
        expected,
        "remove rigid-body constraint",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    fn probe(result: Result<Option<usize>>) -> impl FnOnce() -> Result<Option<usize>> {
        move || result
    }

    fn has_partial(error: &BlError) -> bool {
        match error {
            BlError::PartialMutation { .. } => true,
            BlError::PrimaryAndCleanup { primary, cleanup } => {
                has_partial(primary) || has_partial(cleanup)
            }
            BlError::BuilderUninitializedFieldError(_)
            | BlError::DependencyError(_)
            | BlError::IoError(_)
            | BlError::PyError(_)
            | BlError::TypeError(_)
            | BlError::ResourceClosed { .. }
            | BlError::WrongOwner { .. }
            | BlError::StaleDocument { .. }
            | BlError::PrimaryAndValidation { .. }
            | BlError::OperatorOutcome(_)
            | BlError::OperatorAdapter(_)
            | BlError::ValueError(_) => false,
        }
    }

    #[derive(Debug, Default, PartialEq, Eq)]
    struct FakeRoleState {
        role: Option<usize>,
        events: Vec<&'static str>,
    }

    #[test]
    fn blocked_add_role_skips_post_dispatch_readback_and_cleanup() {
        let probe_called = Cell::new(false);
        let blocked = classify_add_rigidbody_role(
            "object_add",
            "rigid_body",
            "fake add",
            DispatchOutcome::Blocked(BlError::DependencyError("leading fence failed".to_owned())),
            || {
                probe_called.set(true);
                Ok(None)
            },
            |_| panic!("a blocked operator has no cleanup identity"),
        );
        assert!(
            matches!(
                blocked,
                DispatchOutcome::Blocked(
                    BlError::DependencyError(message)
                ) if message == "leading fence failed"
            ),
            "blocked add role should preserve its dependency error"
        );
        assert!(
            !probe_called.get(),
            "blocked dispatch must skip role readback"
        );
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one case matrix reads clearest in sequence; each case carries its own context string"
    )]
    fn add_role_failure_matrix_preserves_exact_visible_role_delta() {
        let dispatch_error =
            || DispatchOutcome::Attempted(Err(BlError::ValueError("operator failed".to_owned())));

        let state = RefCell::new(FakeRoleState::default());
        let result = classify_add_rigidbody_role(
            "object_add",
            "rigid_body",
            "fake add",
            dispatch_error(),
            || Ok(None),
            |_| panic!("no visible role must not be removed"),
        )
        .into_result();
        assert!(
            result.as_ref().is_err_and(has_partial),
            "failed add without a visible role should report partial mutation"
        );
        assert_eq!(*state.borrow(), FakeRoleState::default());

        let state = RefCell::new(FakeRoleState {
            role: Some(17),
            events: vec!["operator"],
        });
        let result = classify_add_rigidbody_role(
            "object_add",
            "rigid_body",
            "fake add",
            dispatch_error(),
            || Ok(Some(17)),
            |pointer| {
                assert_eq!(pointer, 17);
                let mut state = state.borrow_mut();
                state.events.push("remove");
                state.role = None;
                Ok(())
            },
        )
        .into_result();
        assert!(
            result.as_ref().is_err_and(has_partial),
            "failed add with a removed role should report partial mutation"
        );
        assert_eq!(state.borrow().role, None);
        assert_eq!(state.borrow().events, ["operator", "remove"]);

        let state = RefCell::new(FakeRoleState {
            role: Some(23),
            ..Default::default()
        });
        let result = classify_add_rigidbody_role(
            "object_add",
            "rigid_body",
            "fake add",
            dispatch_error(),
            || Ok(Some(23)),
            |_| {
                state.borrow_mut().events.push("remove");
                Err(BlError::ValueError("remove failed".to_owned()))
            },
        )
        .into_result();
        let error = result.expect_err("cleanup failure must fail");
        assert!(
            has_partial(&error),
            "cleanup failure should report partial mutation"
        );
        assert!(
            matches!(error, BlError::PrimaryAndCleanup { .. }),
            "cleanup failure should preserve both errors"
        );
        assert_eq!(state.borrow().role, Some(23));

        let result = classify_add_rigidbody_role(
            "object_add",
            "rigid_body",
            "fake add",
            DispatchOutcome::Attempted(Ok(())),
            || Ok(None),
            |_| panic!("success without a role has no cleanup identity"),
        )
        .into_result();
        assert!(
            result.as_ref().is_err_and(has_partial),
            "successful add without a visible role should report partial mutation"
        );

        let result = classify_add_rigidbody_role(
            "object_add",
            "rigid_body",
            "fake add",
            DispatchOutcome::Attempted(Ok(())),
            || Ok(Some(31)),
            |_| panic!("successful role creation needs no cleanup"),
        )
        .into_result();
        assert_eq!(result.expect("successful visible role"), 31);

        let state = RefCell::new(FakeRoleState {
            role: Some(41),
            ..Default::default()
        });
        let result = classify_add_rigidbody_role(
            "object_add",
            "rigid_body",
            "fake add",
            DispatchOutcome::Attempted(Ok(())),
            || Err(BlError::ValueError("post-dispatch probe failed".to_owned())),
            |_| panic!("probe failure has no proven identity"),
        )
        .into_result();
        assert!(
            result.as_ref().is_err_and(has_partial),
            "post-dispatch probe failure should report partial mutation"
        );
        assert_eq!(state.borrow().role, Some(41));
    }

    #[test]
    fn remove_role_failure_matrix_never_returns_an_ordinary_dispatch_error() {
        let cases = [
            (
                Some(7),
                DispatchOutcome::Attempted(Err(BlError::ValueError("operator failed".to_owned()))),
                probe(Ok(Some(7))),
            ),
            (
                Some(7),
                DispatchOutcome::Attempted(Err(BlError::ValueError("operator failed".to_owned()))),
                probe(Ok(None)),
            ),
            (
                Some(7),
                DispatchOutcome::Attempted(Ok(())),
                probe(Err(BlError::ValueError(
                    "post-dispatch probe failed".to_owned(),
                ))),
            ),
            (
                Some(7),
                DispatchOutcome::Attempted(Ok(())),
                probe(Ok(Some(7))),
            ),
            (None, DispatchOutcome::Attempted(Ok(())), probe(Ok(None))),
        ];
        for (before, operator, after) in cases {
            let result = classify_remove_rigidbody_role(before, operator, after, "fake remove");
            assert!(
                result.is_err(),
                "role removal without a visible before/after delta must fail"
            );
            assert!(
                result.as_ref().is_err_and(has_partial),
                "dispatched removal failure must be structural"
            );
        }

        let probe_called = Cell::new(false);
        let blocked = classify_remove_rigidbody_role(
            Some(7),
            DispatchOutcome::Blocked(BlError::DependencyError("leading fence failed".to_owned())),
            || {
                probe_called.set(true);
                Ok(None)
            },
            "fake remove",
        );
        assert!(
            matches!(
                blocked,
                Err(BlError::DependencyError(message)) if message == "leading fence failed"
            ),
            "blocked removal should preserve its dependency error"
        );
        assert!(
            !probe_called.get(),
            "blocked dispatch must skip role readback"
        );

        assert!(
            classify_remove_rigidbody_role(
                Some(7),
                DispatchOutcome::Attempted(Ok(())),
                || Ok(None),
                "fake remove"
            )
            .is_ok(),
            "visible role removal should succeed"
        );
    }
}
