//! Particle-system ergonomics. Systems are added by operator (`object.particle_system_add`);
//! their `ParticleSettings` are configured from a spec.
use blr_sys::bpy::types::{
    Object, ObjectMethods, ParticleSettings, ParticleSettingsMethods, ParticleSettings_emit_from,
    ParticleSettings_physics_type, ParticleSettings_render_type, ParticleSettings_type,
    ParticleSystem, ParticleSystemMethods,
};
use blr_sys::PyObjectBase;
use pyo3::{intern, prelude::*, types::PyDict};

use crate::types::objects::object::ObjectExt;
use crate::types::temp_override::TempOverride;
use crate::utils::pyx::single_object_override;
use crate::{bpy, error::BlError, result::Result};

/// Common particle-settings values bundled for [`crate::ObjectPhysicsExt::add_particle_system`].
#[derive(Clone, Debug)]
pub struct ParticleSpec {
    /// Emitter or Hair particle type.
    pub kind: ParticleSettings_type,
    /// Emitted particle count.
    pub count: i64,
    /// First emission frame.
    pub frame_start: f64,
    /// Last emission frame.
    pub frame_end: f64,
    /// Particle lifetime in frames.
    pub lifetime: f64,
    /// Surface element from which particles are emitted.
    pub emit_from: ParticleSettings_emit_from,
    /// Physics model applied to each particle.
    pub physics_type: ParticleSettings_physics_type,
    /// Hair strand length (Hair type only).
    pub hair_length: f64,
    /// Viewport/render representation of particles.
    pub render_type: ParticleSettings_render_type,
}

impl Default for ParticleSpec {
    fn default() -> Self {
        Self {
            kind: ParticleSettings_type::Emitter,
            count: 1000,
            frame_start: 1.0,
            frame_end: 200.0,
            lifetime: 50.0,
            emit_from: ParticleSettings_emit_from::Face,
            physics_type: ParticleSettings_physics_type::Newton,
            hair_length: 4.0,
            render_type: ParticleSettings_render_type::Halo,
        }
    }
}

impl ParticleSpec {
    /// Emitter or Hair particle type.
    pub fn kind(mut self, v: ParticleSettings_type) -> Self {
        self.kind = v;
        self
    }

    /// Emitted particle count.
    pub fn count(mut self, v: i64) -> Self {
        self.count = v;
        self
    }

    /// First emission frame.
    pub fn frame_start(mut self, v: f64) -> Self {
        self.frame_start = v;
        self
    }

    /// Last emission frame.
    pub fn frame_end(mut self, v: f64) -> Self {
        self.frame_end = v;
        self
    }

    /// Particle lifetime (frames).
    pub fn lifetime(mut self, v: f64) -> Self {
        self.lifetime = v;
        self
    }

    /// Emission source.
    pub fn emit_from(mut self, v: ParticleSettings_emit_from) -> Self {
        self.emit_from = v;
        self
    }

    /// Physics model.
    pub fn physics_type(mut self, v: ParticleSettings_physics_type) -> Self {
        self.physics_type = v;
        self
    }

    /// Hair length (Hair type).
    pub fn hair_length(mut self, v: f64) -> Self {
        self.hair_length = v;
        self
    }

    /// Render representation.
    pub fn render_type(mut self, v: ParticleSettings_render_type) -> Self {
        self.render_type = v;
        self
    }
}

fn apply_particle_settings(
    settings: &ParticleSettings,
    py: Python,
    spec: &ParticleSpec,
) -> Result<()> {
    settings.set_type(py, &spec.kind)?;
    settings.set_count(py, spec.count)?;
    settings.set_frame_start(py, spec.frame_start)?;
    settings.set_frame_end(py, spec.frame_end)?;
    settings.set_lifetime(py, spec.lifetime)?;
    settings.set_emit_from(py, &spec.emit_from)?;
    settings.set_physics_type(py, &spec.physics_type)?;
    settings.set_hair_length(py, spec.hair_length)?;
    settings.set_render_type(py, &spec.render_type)?;
    Ok(())
}

pub(crate) fn add_particle_system(
    object: &Object,
    py: Python,
    name: &str,
    spec: &ParticleSpec,
) -> Result<ParticleSystem> {
    object.set_active(py)?;
    let bound = object.bind(py);
    {
        let overrides = single_object_override(py, bound.as_any())?;
        let _guard = TempOverride::new(py, &overrides)?;
        bpy::ops_call(py, "object", "particle_system_add", &PyDict::new(py))?;
    }
    // Retrieve the newly-added system from the active slot (Blender sets it immediately).
    let active = bound
        .getattr(intern!(py, "particle_systems"))?
        .getattr(intern!(py, "active"))?;
    if active.is_none() {
        return Err(BlError::ValueError(
            "particle_system_add did not add a particle system".to_string(),
        ));
    }
    let system: ParticleSystem = active.extract()?;
    system.set_name(py, name)?;
    apply_particle_settings(&system.settings(py)?, py, spec)?;
    Ok(system)
}

pub(crate) fn particle_system(
    object: &Object,
    py: Python,
    name: &str,
) -> Result<Option<ParticleSystem>> {
    for system in object.particle_systems(py)?.iter(py)? {
        if system.name(py)? == name {
            return Ok(Some(system));
        }
    }
    Ok(None)
}

pub(crate) fn remove_particle_system(
    object: &Object,
    py: Python,
    system: &ParticleSystem,
) -> Result<()> {
    // Find this system's index so we can activate it before calling the operator.
    let name = system.name(py)?;
    let systems = object.particle_systems(py)?;
    let index = systems
        .iter(py)?
        .into_iter()
        .enumerate()
        .find_map(|(i, s)| (s.name(py).ok().as_deref() == Some(&name)).then_some(i))
        .ok_or_else(|| {
            BlError::ValueError(format!("particle system '{name}' not found on object"))
        })?;
    object.set_active(py)?;
    let bound = object.bind(py);
    // Activate the target system by index so the operator removes the right one.
    bound
        .getattr(intern!(py, "particle_systems"))?
        .setattr(intern!(py, "active_index"), index)?;
    let overrides = single_object_override(py, bound.as_any())?;
    let _guard = TempOverride::new(py, &overrides)?;
    bpy::ops_call(py, "object", "particle_system_remove", &PyDict::new(py))?;
    Ok(())
}
