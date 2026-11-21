//! Cloth / collision / soft-body ergonomics. Cloth settings live on the modifier
//! (`ClothModifier::settings`); collision settings are exposed through the shared object
//! (`ObjectMethods::collision` / `Object.pd`), while soft-body settings use the separate
//! `Object.soft` storage (exposed by Blender as `Object.soft_body`).
//! Blender may retain collision settings after a role is removed, so the hand-layer collision
//! getter returns `None` unless the owning modifier exists.
use std::collections::BTreeSet;

use pyo3::Python;

use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::types::objects::object::ObjectExt;
use crate::utils::python_helpers;
use crate::utils::transaction::RollbackRunner;
use blr_sys::bpy::types::{
    ClothModifierMethods, ClothSettings, ClothSettingsMethods, CollisionModifier,
    CollisionModifierMethods, CollisionSettings, CollisionSettingsMethods, Modifier, Modifier_type,
    ModifierMethods, Object, ObjectMethods, SoftBodySettings, SoftBodySettingsMethods,
};
use blr_sys::{PyObjectBase, PyTypeMarker};

use super::{numeric, transactional};

/// Common cloth settings.
#[derive(Clone, Debug)]
pub struct ClothSpec {
    /// Simulation quality (steps per frame).
    pub quality: i64,
    /// Vertex mass (kg).
    pub mass: f64,
    /// Air resistance.
    pub air_damping: f64,
    /// Resistance to stretching.
    pub tension_stiffness: f64,
    /// Resistance to compression.
    pub compression_stiffness: f64,
    /// Resistance to shearing.
    pub shear_stiffness: f64,
    /// Resistance to bending.
    pub bending_stiffness: f64,
    /// Whether pressure simulation is enabled.
    pub use_pressure: bool,
    /// Stiffness of pinned (vertex-group) vertices.
    pub pin_stiffness: f64,
}

impl Default for ClothSpec {
    fn default() -> Self {
        Self {
            quality: 5,
            mass: 0.3,
            air_damping: 1.0,
            tension_stiffness: 15.0,
            compression_stiffness: 15.0,
            shear_stiffness: 5.0,
            bending_stiffness: 0.5,
            use_pressure: false,
            pin_stiffness: 1.0,
        }
    }
}

impl ClothSpec {
    /// Checks that all configured numbers fit Blender's float and integer representations.
    /// Blender may still clamp values to property-specific hard ranges.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `quality` does not fit in `i32`, or if `mass`,
    /// `air_damping`, any stiffness value or `pin_stiffness` is non-finite or overflows `f32`.
    pub fn validate(&self) -> Result<()> {
        numeric::validate_i32("quality", self.quality)?;
        for (name, value) in [
            ("mass", self.mass),
            ("air_damping", self.air_damping),
            ("tension_stiffness", self.tension_stiffness),
            ("compression_stiffness", self.compression_stiffness),
            ("shear_stiffness", self.shear_stiffness),
            ("bending_stiffness", self.bending_stiffness),
            ("pin_stiffness", self.pin_stiffness),
        ] {
            numeric::validate_f32(name, value)?;
        }
        Ok(())
    }

    /// Simulation quality (steps per frame).
    #[must_use]
    pub fn quality(mut self, quality: i64) -> Self {
        self.quality = quality;
        self
    }
    /// Vertex mass.
    #[must_use]
    pub fn mass(mut self, mass: f64) -> Self {
        self.mass = mass;
        self
    }
    /// Air resistance.
    #[must_use]
    pub fn air_damping(mut self, damping: f64) -> Self {
        self.air_damping = damping;
        self
    }
    /// Resistance to stretching.
    #[must_use]
    pub fn tension_stiffness(mut self, stiffness: f64) -> Self {
        self.tension_stiffness = stiffness;
        self
    }
    /// Resistance to compression.
    #[must_use]
    pub fn compression_stiffness(mut self, stiffness: f64) -> Self {
        self.compression_stiffness = stiffness;
        self
    }
    /// Resistance to shearing.
    #[must_use]
    pub fn shear_stiffness(mut self, stiffness: f64) -> Self {
        self.shear_stiffness = stiffness;
        self
    }
    /// Resistance to bending.
    #[must_use]
    pub fn bending_stiffness(mut self, stiffness: f64) -> Self {
        self.bending_stiffness = stiffness;
        self
    }
    /// Enables pressure simulation.
    #[must_use]
    pub fn use_pressure(mut self, on: bool) -> Self {
        self.use_pressure = on;
        self
    }
    /// Stiffness of pinned (vertex-group) vertices.
    #[must_use]
    pub fn pin_stiffness(mut self, stiffness: f64) -> Self {
        self.pin_stiffness = stiffness;
        self
    }
}

/// Common collision settings.
#[derive(Clone, Debug)]
pub struct CollisionSpec {
    /// Whether the collider participates in the simulation (`CollisionSettings.use`).
    pub enabled: bool,
    /// Damping on contact (maps to `CollisionSettings.damping`).
    pub damping: f64,
    /// Outer collision thickness.
    pub thickness_outer: f64,
    /// Inner collision thickness.
    pub thickness_inner: f64,
    /// Cloth friction against this collider (maps to `CollisionSettings.cloth_friction`).
    pub cloth_friction: f64,
    /// How strongly particles stick to this collider's surface (`CollisionSettings.stickiness`).
    pub stickiness: f64,
    /// Chance, 0 to 1, that a particle passes through this collider (`CollisionSettings.permeability`).
    pub permeability: f64,
}

impl Default for CollisionSpec {
    fn default() -> Self {
        Self {
            enabled: true,
            damping: 0.1,
            thickness_outer: 0.02,
            thickness_inner: 0.2,
            cloth_friction: 5.0,
            stickiness: 0.0,
            permeability: 0.0,
        }
    }
}

impl CollisionSpec {
    /// Checks that all configured numbers are finite Blender floats.
    /// Blender may still clamp values to property-specific hard ranges.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `damping`, either thickness, `cloth_friction`,
    /// `stickiness` or `permeability` is non-finite or overflows `f32`.
    pub fn validate(&self) -> Result<()> {
        for (name, value) in [
            ("damping", self.damping),
            ("thickness_outer", self.thickness_outer),
            ("thickness_inner", self.thickness_inner),
            ("cloth_friction", self.cloth_friction),
            ("stickiness", self.stickiness),
            ("permeability", self.permeability),
        ] {
            numeric::validate_f32(name, value)?;
        }
        Ok(())
    }

    /// Whether the collider participates (`CollisionSettings.use`).
    #[must_use]
    pub fn enabled(mut self, on: bool) -> Self {
        self.enabled = on;
        self
    }
    /// Damping on contact.
    #[must_use]
    pub fn damping(mut self, damping: f64) -> Self {
        self.damping = damping;
        self
    }
    /// Outer collision thickness.
    #[must_use]
    pub fn thickness_outer(mut self, thickness: f64) -> Self {
        self.thickness_outer = thickness;
        self
    }
    /// Inner collision thickness.
    #[must_use]
    pub fn thickness_inner(mut self, thickness: f64) -> Self {
        self.thickness_inner = thickness;
        self
    }
    /// Cloth friction against this collider.
    #[must_use]
    pub fn cloth_friction(mut self, friction: f64) -> Self {
        self.cloth_friction = friction;
        self
    }
    /// How strongly particles stick to this collider's surface (`CollisionSettings.stickiness`).
    #[must_use]
    pub fn stickiness(mut self, stickiness: f64) -> Self {
        self.stickiness = stickiness;
        self
    }
    /// Chance, 0 to 1, that a particle passes through this collider (`CollisionSettings.permeability`).
    #[must_use]
    pub fn permeability(mut self, permeability: f64) -> Self {
        self.permeability = permeability;
        self
    }
}

/// Common soft-body settings.
#[derive(Clone, Debug)]
pub struct SoftBodySpec {
    /// Surface friction.
    pub friction: f64,
    /// Vertex mass (kg).
    pub mass: f64,
    /// Simulation speed multiplier.
    pub speed: f64,
    /// Default goal (shape-retention) strength.
    pub goal_default: f64,
    /// Goal spring stiffness.
    pub goal_spring: f64,
    /// Edge pull resistance.
    pub pull: f64,
    /// Edge push resistance.
    pub push: f64,
    /// Edge bending resistance.
    pub bend: f64,
    /// Use goal (pin toward original shape).
    pub use_goal: bool,
    /// Use edge springs.
    pub use_edges: bool,
}

impl Default for SoftBodySpec {
    fn default() -> Self {
        Self {
            friction: 0.5,
            mass: 1.0,
            speed: 1.0,
            goal_default: 0.7,
            goal_spring: 0.5,
            pull: 0.5,
            push: 0.5,
            bend: 0.0,
            use_goal: true,
            use_edges: true,
        }
    }
}

impl SoftBodySpec {
    /// Checks that all configured numbers are finite Blender floats.
    /// Blender may still clamp values to property-specific hard ranges.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `friction`, `mass`, `speed`, either goal value, `pull`,
    /// `push` or `bend` is non-finite or overflows `f32`.
    pub fn validate(&self) -> Result<()> {
        for (name, value) in [
            ("friction", self.friction),
            ("mass", self.mass),
            ("speed", self.speed),
            ("goal_default", self.goal_default),
            ("goal_spring", self.goal_spring),
            ("pull", self.pull),
            ("push", self.push),
            ("bend", self.bend),
        ] {
            numeric::validate_f32(name, value)?;
        }
        Ok(())
    }

    /// Surface friction.
    #[must_use]
    pub fn friction(mut self, friction: f64) -> Self {
        self.friction = friction;
        self
    }
    /// Vertex mass.
    #[must_use]
    pub fn mass(mut self, mass: f64) -> Self {
        self.mass = mass;
        self
    }
    /// Simulation speed multiplier.
    #[must_use]
    pub fn speed(mut self, speed: f64) -> Self {
        self.speed = speed;
        self
    }
    /// Default goal (shape-retention) strength.
    #[must_use]
    pub fn goal_default(mut self, strength: f64) -> Self {
        self.goal_default = strength;
        self
    }
    /// Goal spring stiffness.
    #[must_use]
    pub fn goal_spring(mut self, stiffness: f64) -> Self {
        self.goal_spring = stiffness;
        self
    }
    /// Edge pull resistance.
    #[must_use]
    pub fn pull(mut self, pull: f64) -> Self {
        self.pull = pull;
        self
    }
    /// Edge push resistance.
    #[must_use]
    pub fn push(mut self, push: f64) -> Self {
        self.push = push;
        self
    }
    /// Edge bending resistance.
    #[must_use]
    pub fn bend(mut self, bend: f64) -> Self {
        self.bend = bend;
        self
    }
    /// Use goal (pin toward original shape).
    #[must_use]
    pub fn use_goal(mut self, on: bool) -> Self {
        self.use_goal = on;
        self
    }
    /// Use edge springs.
    #[must_use]
    pub fn use_edges(mut self, on: bool) -> Self {
        self.use_edges = on;
        self
    }
}

pub(crate) fn enable_cloth(
    object: &Object,
    access: SessionAccess<'_, '_>,
    spec: &ClothSpec,
) -> Result<ClothSettings> {
    use crate::types::objects::modifier::ModifierExt;

    spec.validate()?;
    let py = access.checked_python()?;
    let (_, settings) = transactional::configure_created(
        "enable cloth physics",
        |runner| runner.non_restorable_step(|| object.add_modifier(access, Modifier_type::Cloth)),
        |modifier: &Modifier| modifier.clone_ref(py),
        |modifier| object.remove_modifier(access, &modifier),
        |runner, modifier| {
            let settings = modifier
                .as_cloth(access)?
                .settings(access.checked_python()?)?;
            runner.non_restorable_step(|| {
                settings
                    .set_quality(access.checked_python()?, spec.quality)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_mass(access.checked_python()?, spec.mass)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_air_damping(access.checked_python()?, spec.air_damping)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_tension_stiffness(access.checked_python()?, spec.tension_stiffness)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_compression_stiffness(access.checked_python()?, spec.compression_stiffness)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_shear_stiffness(access.checked_python()?, spec.shear_stiffness)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_bending_stiffness(access.checked_python()?, spec.bending_stiffness)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_use_pressure(access.checked_python()?, spec.use_pressure)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_pin_stiffness(access.checked_python()?, spec.pin_stiffness)
                    .map_err(Into::into)
            })?;
            Ok(settings)
        },
    )?;
    Ok(settings)
}

pub(crate) fn cloth_settings(
    object: &Object,
    access: SessionAccess<'_, '_>,
) -> Result<Option<ClothSettings>> {
    use crate::types::objects::modifier::ModifierExt;

    let py = access.checked_python()?;
    for modifier in object.modifiers(py)?.iter(py)? {
        if matches!(modifier.r#type(py)?, Modifier_type::Cloth) {
            return Ok(Some(modifier.as_cloth(access)?.settings(py)?));
        }
    }
    Ok(None)
}

fn has_modifier_type(
    object: &Object,
    access: SessionAccess<'_, '_>,
    wanted: Modifier_type,
) -> Result<bool> {
    let py = access.checked_python()?;
    for modifier in object.modifiers(py)?.iter(py)? {
        if modifier.r#type(py)? == wanted {
            return Ok(true);
        }
    }
    Ok(false)
}

fn collision_modifier_state(object: &Object, py: Python<'_>) -> Result<Vec<(usize, Modifier)>> {
    object
        .modifiers(py)?
        .iter(py)?
        .into_iter()
        .filter_map(|modifier| match modifier.r#type(py) {
            Ok(Modifier_type::Collision) => Some(
                python_helpers::rna_pointer(modifier.bind(py).as_any())
                    .map(|pointer| (pointer, modifier)),
            ),
            Ok(_) => None,
            Err(error) => Some(Err(error.into())),
        })
        .collect()
}

fn collision_modifier_delta(
    object: &Object,
    py: Python<'_>,
    before: &BTreeSet<usize>,
) -> Result<Vec<Modifier>> {
    Ok(collision_modifier_state(object, py)?
        .into_iter()
        .filter_map(|(pointer, modifier)| (!before.contains(&pointer)).then_some(modifier))
        .collect())
}

fn remove_collision_modifier_delta(
    object: &Object,
    access: SessionAccess<'_, '_>,
    before: &BTreeSet<usize>,
) -> Result<()> {
    let py = access.checked_python()?;
    let modifiers = collision_modifier_delta(object, py, before)?;
    let mut result = Ok(());
    for modifier in modifiers {
        result = python_helpers::finish_with_cleanup(
            result,
            access
                .ensure_live()
                .and_then(|()| object.remove_modifier(access, &modifier)),
        );
    }
    result
}

fn create_collision_modifier<'a>(
    object: &Object,
    access: SessionAccess<'a, 'a>,
    runner: &mut RollbackRunner<'a>,
    shared_pd_exists: bool,
) -> Result<Modifier> {
    let py = access.checked_python()?;
    let before_state = collision_modifier_state(object, py)?;
    let before: BTreeSet<_> = before_state.iter().map(|(pointer, _)| *pointer).collect();
    let cleanup_before = before.clone();
    let cleanup_object = object.clone_ref(py);

    if shared_pd_exists {
        runner.register_rollback(move || {
            remove_collision_modifier_delta(&cleanup_object, access, &cleanup_before)
        });
        runner.non_restorable_step(|| {
            object
                .add_modifier(access, Modifier_type::Collision)
                .map(|_| ())
        })?;
    } else {
        transactional::run_first_shared_pd_allocation(
            runner,
            || {
                object
                    .add_modifier(access, Modifier_type::Collision)
                    .map(|_| ())
            },
            || {
                access.checked_python().and_then(|py| {
                    let field = object.field(py)?;
                    Ok(field.is_some())
                })
            },
            move || remove_collision_modifier_delta(&cleanup_object, access, &cleanup_before),
        )?;
    }

    let after = runner
        .non_restorable_step(|| collision_modifier_state(object, access.checked_python()?))?;
    let mut created = after
        .into_iter()
        .filter(|(pointer, _)| !before.contains(pointer));
    let Some((_, modifier)) = created.next() else {
        return runner.non_restorable_step(|| {
            Err(BlError::ValueError(
                "collision modifier creation produced no new collision modifier".to_owned(),
            ))
        });
    };
    if created.next().is_some() {
        return runner.non_restorable_step(|| {
            Err(BlError::ValueError(
                "collision modifier creation produced more than one new collision modifier"
                    .to_owned(),
            ))
        });
    }
    Ok(modifier)
}

struct CollisionSnapshot {
    enabled: bool,
    damping: f64,
    thickness_outer: f64,
    thickness_inner: f64,
    cloth_friction: f64,
    stickiness: f64,
    permeability: f64,
}

fn snapshot_collision(settings: &CollisionSettings, py: Python<'_>) -> Result<CollisionSnapshot> {
    Ok(CollisionSnapshot {
        enabled: settings.r#use(py)?,
        damping: settings.damping(py)?,
        thickness_outer: settings.thickness_outer(py)?,
        thickness_inner: settings.thickness_inner(py)?,
        cloth_friction: settings.cloth_friction(py)?,
        stickiness: settings.stickiness(py)?,
        permeability: settings.permeability(py)?,
    })
}

fn restore_collision(
    settings: &CollisionSettings,
    access: SessionAccess<'_, '_>,
    snapshot: &CollisionSnapshot,
) -> Result<()> {
    let mut result = access
        .checked_python()
        .and_then(|py| settings.set_use(py, snapshot.enabled).map_err(Into::into));
    for step in [
        access.checked_python().and_then(|py| {
            settings
                .set_damping(py, snapshot.damping)
                .map_err(Into::into)
        }),
        access.checked_python().and_then(|py| {
            settings
                .set_thickness_outer(py, snapshot.thickness_outer)
                .map_err(Into::into)
        }),
        access.checked_python().and_then(|py| {
            settings
                .set_thickness_inner(py, snapshot.thickness_inner)
                .map_err(Into::into)
        }),
        access.checked_python().and_then(|py| {
            settings
                .set_cloth_friction(py, snapshot.cloth_friction)
                .map_err(Into::into)
        }),
        access.checked_python().and_then(|py| {
            settings
                .set_stickiness(py, snapshot.stickiness)
                .map_err(Into::into)
        }),
        access.checked_python().and_then(|py| {
            settings
                .set_permeability(py, snapshot.permeability)
                .map_err(Into::into)
        }),
    ] {
        result = python_helpers::finish_with_cleanup(result, step);
    }
    result
}

pub(crate) fn enable_collision(
    object: &Object,
    access: SessionAccess<'_, '_>,
    spec: &CollisionSpec,
) -> Result<CollisionSettings> {
    spec.validate()?;
    let py = access.checked_python()?;
    // Collision and force fields share `Object.pd`. Blender does not release that allocation when
    // a collision modifier is removed, so an operation that creates the first `pd` cannot promise
    // exact absence restoration if a later settings write fails.
    let shared_pd_exists = object.field(py)?.is_some();
    let (_, settings) = transactional::configure_created(
        "enable collision physics",
        move |runner| create_collision_modifier(object, access, runner, shared_pd_exists),
        |modifier: &Modifier| modifier.clone_ref(py),
        |modifier| object.remove_modifier(access, &modifier),
        |runner, modifier| {
            let collision_modifier = runner.non_restorable_step(|| {
                Ok(modifier.downcast::<CollisionModifier>(access.checked_python()?)?)
            })?;
            let settings = runner.non_restorable_step(|| {
                Ok(collision_modifier.settings(access.checked_python()?)?)
            })?;
            let snapshot = runner
                .non_restorable_step(|| snapshot_collision(&settings, access.checked_python()?))?;
            let rollback_settings = settings.clone_ref(py);
            runner.register_rollback(move || {
                restore_collision(&rollback_settings, access, &snapshot)
            });
            runner.non_restorable_step(|| {
                settings
                    .set_use(access.checked_python()?, spec.enabled)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_damping(access.checked_python()?, spec.damping)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_thickness_outer(access.checked_python()?, spec.thickness_outer)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_thickness_inner(access.checked_python()?, spec.thickness_inner)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_cloth_friction(access.checked_python()?, spec.cloth_friction)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_stickiness(access.checked_python()?, spec.stickiness)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_permeability(access.checked_python()?, spec.permeability)
                    .map_err(Into::into)
            })?;
            Ok(settings)
        },
    )?;
    Ok(settings)
}

pub(crate) fn collision_settings(
    object: &Object,
    access: SessionAccess<'_, '_>,
) -> Result<Option<CollisionSettings>> {
    let py = access.checked_python()?;
    // Blender keeps the shared `Object.pd` allocation after removing a collision modifier. The
    // generated pointer getter therefore reports a value even though collision is no longer an
    // active role; expose settings only while the owning modifier is present.
    if !has_modifier_type(object, access, Modifier_type::Collision)? {
        return Ok(None);
    }
    Ok(object.collision(py)?)
}

pub(crate) fn enable_soft_body(
    object: &Object,
    access: SessionAccess<'_, '_>,
    spec: &SoftBodySpec,
) -> Result<SoftBodySettings> {
    spec.validate()?;
    let py = access.checked_python()?;
    let (_, settings) = transactional::configure_created(
        "enable soft-body physics",
        |runner| {
            runner.non_restorable_step(|| object.add_modifier(access, Modifier_type::SoftBody))
        },
        |modifier: &Modifier| modifier.clone_ref(py),
        |modifier| object.remove_modifier(access, &modifier),
        |runner, _| {
            let settings = soft_body_settings(object, access)?.ok_or_else(|| {
                BlError::ValueError("soft-body modifier did not create settings".to_owned())
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_friction(access.checked_python()?, spec.friction)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_mass(access.checked_python()?, spec.mass)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_speed(access.checked_python()?, spec.speed)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_goal_default(access.checked_python()?, spec.goal_default)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_goal_spring(access.checked_python()?, spec.goal_spring)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_pull(access.checked_python()?, spec.pull)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_push(access.checked_python()?, spec.push)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_bend(access.checked_python()?, spec.bend)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_use_goal(access.checked_python()?, spec.use_goal)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_use_edges(access.checked_python()?, spec.use_edges)
                    .map_err(Into::into)
            })?;
            Ok(settings)
        },
    )?;
    Ok(settings)
}

pub(crate) fn soft_body_settings(
    object: &Object,
    access: SessionAccess<'_, '_>,
) -> Result<Option<SoftBodySettings>> {
    let py = access.checked_python()?;
    // Keep the getter role-aware even if Blender retains a soft-body pointer after a failed or
    // externally managed modifier transition.
    if !has_modifier_type(object, access, Modifier_type::SoftBody)? {
        return Ok(None);
    }
    Ok(object.soft_body(py)?)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::utils::transaction;

    #[derive(Debug, Default, PartialEq, Eq)]
    struct FakeCollisionPd {
        allocated: bool,
        collision_role_active: bool,
    }

    #[test]
    fn first_collision_pd_allocation_failure_reports_partial_and_retains_pd() {
        let state = Rc::new(RefCell::new(FakeCollisionPd::default()));
        let allocation_state = Rc::clone(&state);
        let cleanup_state = Rc::clone(&state);
        let probe_state = Rc::clone(&state);
        let configuration_state = Rc::clone(&state);
        let result = transaction::run("enable collision physics", |runner| {
            transactional::run_first_shared_pd_allocation(
                runner,
                move || {
                    let mut state = allocation_state.borrow_mut();
                    state.allocated = true;
                    state.collision_role_active = true;
                    Ok(())
                },
                move || Ok(probe_state.borrow().allocated),
                move || {
                    cleanup_state.borrow_mut().collision_role_active = false;
                    Ok(())
                },
            )?;
            runner.non_restorable_step(|| {
                configuration_state.borrow_mut().collision_role_active = true;
                Err(BlError::ValueError(
                    "injected collision settings failure".to_owned(),
                ))
            })?;
            Ok(())
        });

        assert!(
            matches!(
                result,
                Err(BlError::PartialMutation {
                    operation: "enable collision physics",
                    completed_steps: 1,
                    source,
                }) if matches!(&*source, BlError::ValueError(message) if message == "injected collision settings failure")
            ),
            "first collision settings failure should report partial mutation"
        );
        assert_eq!(
            *state.borrow(),
            FakeCollisionPd {
                allocated: true,
                collision_role_active: false,
            }
        );
    }

    #[test]
    fn first_collision_pd_allocator_error_is_partial_after_dispatch() {
        let state = Rc::new(RefCell::new(FakeCollisionPd::default()));
        let probe_state = Rc::clone(&state);
        let cleanup_state = Rc::clone(&state);
        let result = transaction::run("enable collision physics", |runner| {
            transactional::run_first_shared_pd_allocation(
                runner,
                || {
                    Err::<(), _>(BlError::ValueError(
                        "injected collision allocation failure".to_owned(),
                    ))
                },
                move || Ok(probe_state.borrow().allocated),
                move || {
                    cleanup_state.borrow_mut().collision_role_active = false;
                    Ok(())
                },
            )
        });

        assert!(
            matches!(
                result,
                Err(BlError::PartialMutation {
                    operation: "enable collision physics",
                    completed_steps: 0,
                    source,
                }) if matches!(&*source, BlError::ValueError(message)
                    if message == "injected collision allocation failure")
            ),
            "collision allocator failure before allocation should report partial mutation"
        );
        assert_eq!(*state.borrow(), FakeCollisionPd::default());
    }

    #[test]
    fn first_collision_pd_allocator_error_after_allocation_is_partial() {
        let state = Rc::new(RefCell::new(FakeCollisionPd::default()));
        let allocation_state = Rc::clone(&state);
        let probe_state = Rc::clone(&state);
        let cleanup_state = Rc::clone(&state);
        let result = transaction::run("enable collision physics", |runner| {
            transactional::run_first_shared_pd_allocation(
                runner,
                move || {
                    let mut state = allocation_state.borrow_mut();
                    state.allocated = true;
                    state.collision_role_active = true;
                    Err::<(), _>(BlError::ValueError(
                        "injected collision allocation failure".to_owned(),
                    ))
                },
                move || Ok(probe_state.borrow().allocated),
                move || {
                    cleanup_state.borrow_mut().collision_role_active = false;
                    Ok(())
                },
            )
        });

        assert!(
            matches!(
                result,
                Err(BlError::PartialMutation {
                    operation: "enable collision physics",
                    completed_steps: 0,
                    source,
                }) if matches!(&*source, BlError::ValueError(message) if message == "injected collision allocation failure")
            ),
            "collision allocator failure after allocation should report partial mutation"
        );
        assert_eq!(
            *state.borrow(),
            FakeCollisionPd {
                allocated: true,
                collision_role_active: false,
            }
        );
    }
}
