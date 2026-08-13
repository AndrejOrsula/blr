//! Cloth / collision / soft-body ergonomics. Cloth settings live on the modifier
//! (`ClothModifier::settings`); collision/soft-body settings are on the object
//! (`ObjectMethods::collision` / `soft_body`, `None` until the modifier is added).
use blr_sys::bpy::types::{
    ClothModifierMethods, ClothSettings, ClothSettingsMethods, CollisionSettings,
    CollisionSettingsMethods, Modifier, ModifierMethods, Modifier_type, Object, ObjectMethods,
    SoftBodySettings, SoftBodySettingsMethods,
};
use blr_sys::{PyObjectBase, PyTypeMarker};
use pyo3::{intern, types::PyAnyMethods};

use crate::runtime::SessionAccess;
use crate::types::objects::modifier::ModifierExt;
use crate::types::objects::object::ObjectExt;
use crate::{error::BlError, result::Result};

use super::transactional::configure_created;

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
    /// Simulation quality (steps per frame).
    pub fn quality(mut self, quality: i64) -> Self {
        self.quality = quality;
        self
    }
    /// Vertex mass.
    pub fn mass(mut self, mass: f64) -> Self {
        self.mass = mass;
        self
    }
    /// Air resistance.
    pub fn air_damping(mut self, damping: f64) -> Self {
        self.air_damping = damping;
        self
    }
    /// Resistance to stretching.
    pub fn tension_stiffness(mut self, v: f64) -> Self {
        self.tension_stiffness = v;
        self
    }
    /// Resistance to compression.
    pub fn compression_stiffness(mut self, v: f64) -> Self {
        self.compression_stiffness = v;
        self
    }
    /// Resistance to shearing.
    pub fn shear_stiffness(mut self, v: f64) -> Self {
        self.shear_stiffness = v;
        self
    }
    /// Resistance to bending.
    pub fn bending_stiffness(mut self, v: f64) -> Self {
        self.bending_stiffness = v;
        self
    }
    /// Enables pressure simulation.
    pub fn use_pressure(mut self, on: bool) -> Self {
        self.use_pressure = on;
        self
    }
    /// Stiffness of pinned (vertex-group) vertices.
    pub fn pin_stiffness(mut self, v: f64) -> Self {
        self.pin_stiffness = v;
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
    /// Stickiness.
    pub stickiness: f64,
    /// Permeability.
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
    /// Whether the collider participates (`CollisionSettings.use`).
    pub fn enabled(mut self, on: bool) -> Self {
        self.enabled = on;
        self
    }
    /// Damping on contact.
    pub fn damping(mut self, v: f64) -> Self {
        self.damping = v;
        self
    }
    /// Outer collision thickness.
    pub fn thickness_outer(mut self, v: f64) -> Self {
        self.thickness_outer = v;
        self
    }
    /// Inner collision thickness.
    pub fn thickness_inner(mut self, v: f64) -> Self {
        self.thickness_inner = v;
        self
    }
    /// Cloth friction against this collider.
    pub fn cloth_friction(mut self, v: f64) -> Self {
        self.cloth_friction = v;
        self
    }
    /// Stickiness.
    pub fn stickiness(mut self, v: f64) -> Self {
        self.stickiness = v;
        self
    }
    /// Permeability.
    pub fn permeability(mut self, v: f64) -> Self {
        self.permeability = v;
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
    /// Surface friction.
    pub fn friction(mut self, v: f64) -> Self {
        self.friction = v;
        self
    }
    /// Vertex mass.
    pub fn mass(mut self, v: f64) -> Self {
        self.mass = v;
        self
    }
    /// Simulation speed multiplier.
    pub fn speed(mut self, v: f64) -> Self {
        self.speed = v;
        self
    }
    /// Default goal (shape-retention) strength.
    pub fn goal_default(mut self, v: f64) -> Self {
        self.goal_default = v;
        self
    }
    /// Goal spring stiffness.
    pub fn goal_spring(mut self, v: f64) -> Self {
        self.goal_spring = v;
        self
    }
    /// Edge pull resistance.
    pub fn pull(mut self, v: f64) -> Self {
        self.pull = v;
        self
    }
    /// Edge push resistance.
    pub fn push(mut self, v: f64) -> Self {
        self.push = v;
        self
    }
    /// Edge bending resistance.
    pub fn bend(mut self, v: f64) -> Self {
        self.bend = v;
        self
    }
    /// Use goal (pin toward original shape).
    pub fn use_goal(mut self, on: bool) -> Self {
        self.use_goal = on;
        self
    }
    /// Use edge springs.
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
    let py = access.raw_python();
    let (_, settings) = configure_created(
        "enable cloth physics",
        |runner| runner.non_restorable_step(|| object.add_modifier(access, Modifier_type::Cloth)),
        |modifier: &Modifier| modifier.clone_ref(py),
        |modifier| object.remove_modifier(access, &modifier),
        |runner, modifier| {
            let settings = modifier.as_cloth(access)?.settings(py)?;
            runner.non_restorable_step(|| {
                settings.set_quality(py, spec.quality).map_err(Into::into)
            })?;
            runner.non_restorable_step(|| settings.set_mass(py, spec.mass).map_err(Into::into))?;
            runner.non_restorable_step(|| {
                settings
                    .set_air_damping(py, spec.air_damping)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_tension_stiffness(py, spec.tension_stiffness)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_compression_stiffness(py, spec.compression_stiffness)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_shear_stiffness(py, spec.shear_stiffness)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_bending_stiffness(py, spec.bending_stiffness)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_use_pressure(py, spec.use_pressure)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_pin_stiffness(py, spec.pin_stiffness)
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
    let py = access.raw_python();
    for modifier in object.modifiers(py)?.iter(py)? {
        if matches!(modifier.r#type(py)?, Modifier_type::Cloth) {
            return Ok(Some(modifier.as_cloth(access)?.settings(py)?));
        }
    }
    Ok(None)
}

pub(crate) fn enable_collision(
    object: &Object,
    access: SessionAccess<'_, '_>,
    spec: &CollisionSpec,
) -> Result<CollisionSettings> {
    let py = access.raw_python();
    let (_, settings) = configure_created(
        "enable collision physics",
        |runner| {
            runner.non_restorable_step(|| object.add_modifier(access, Modifier_type::Collision))
        },
        |modifier: &Modifier| modifier.clone_ref(py),
        |modifier| object.remove_modifier(access, &modifier),
        |runner, _| {
            let settings = collision_settings(object, access)?.ok_or_else(|| {
                BlError::ValueError("collision modifier did not create settings".to_owned())
            })?;
            runner
                .non_restorable_step(|| settings.set_use(py, spec.enabled).map_err(Into::into))?;
            runner.non_restorable_step(|| {
                settings.set_damping(py, spec.damping).map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_thickness_outer(py, spec.thickness_outer)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_thickness_inner(py, spec.thickness_inner)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_cloth_friction(py, spec.cloth_friction)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_stickiness(py, spec.stickiness)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_permeability(py, spec.permeability)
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
    let py = access.raw_python();
    let value = object.bind(py).getattr(intern!(py, "collision"))?;
    if value.is_none() {
        return Ok(None);
    }
    Ok(Some(value.extract()?))
}

pub(crate) fn enable_soft_body(
    object: &Object,
    access: SessionAccess<'_, '_>,
    spec: &SoftBodySpec,
) -> Result<SoftBodySettings> {
    let py = access.raw_python();
    let (_, settings) = configure_created(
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
                settings.set_friction(py, spec.friction).map_err(Into::into)
            })?;
            runner.non_restorable_step(|| settings.set_mass(py, spec.mass).map_err(Into::into))?;
            runner
                .non_restorable_step(|| settings.set_speed(py, spec.speed).map_err(Into::into))?;
            runner.non_restorable_step(|| {
                settings
                    .set_goal_default(py, spec.goal_default)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_goal_spring(py, spec.goal_spring)
                    .map_err(Into::into)
            })?;
            runner.non_restorable_step(|| settings.set_pull(py, spec.pull).map_err(Into::into))?;
            runner.non_restorable_step(|| settings.set_push(py, spec.push).map_err(Into::into))?;
            runner.non_restorable_step(|| settings.set_bend(py, spec.bend).map_err(Into::into))?;
            runner.non_restorable_step(|| {
                settings.set_use_goal(py, spec.use_goal).map_err(Into::into)
            })?;
            runner.non_restorable_step(|| {
                settings
                    .set_use_edges(py, spec.use_edges)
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
    let py = access.raw_python();
    let value = object.bind(py).getattr(intern!(py, "soft_body"))?;
    if value.is_none() {
        return Ok(None);
    }
    Ok(Some(value.extract()?))
}
