//! Particle-system ergonomics. Systems are added by operator (`object.particle_system_add`);
//! their `ParticleSettings` are configured from a spec.
use blr_sys::bpy::types::{
    Object, ObjectMethods, ParticleSettings, ParticleSettingsMethods, ParticleSettings_emit_from,
    ParticleSettings_physics_type, ParticleSettings_render_type, ParticleSettings_type,
    ParticleSystem, ParticleSystemMethods,
};
use blr_sys::PyObjectBase;
use pyo3::{
    intern,
    types::{PyAnyMethods, PyDict},
};

use crate::runtime::SessionAccess;
use crate::types::temp_override::TempOverride;
use crate::utils::pyx::{finish_with_cleanup, rna_pointer, single_object_override};
use crate::utils::transaction::{self, RollbackRunner};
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
    runner: &mut RollbackRunner<'_>,
    settings: &ParticleSettings,
    access: SessionAccess<'_, '_>,
    spec: &ParticleSpec,
) -> Result<()> {
    let py = access.raw_python();
    runner.non_restorable_step(|| settings.set_type(py, &spec.kind).map_err(Into::into))?;
    runner.non_restorable_step(|| settings.set_count(py, spec.count).map_err(Into::into))?;
    runner.non_restorable_step(|| {
        settings
            .set_frame_start(py, spec.frame_start)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        settings
            .set_frame_end(py, spec.frame_end)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| settings.set_lifetime(py, spec.lifetime).map_err(Into::into))?;
    runner.non_restorable_step(|| {
        settings
            .set_emit_from(py, &spec.emit_from)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        settings
            .set_physics_type(py, &spec.physics_type)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        settings
            .set_hair_length(py, spec.hair_length)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        settings
            .set_render_type(py, &spec.render_type)
            .map_err(Into::into)
    })?;
    Ok(())
}

fn particle_operator(object: &Object, access: SessionAccess<'_, '_>, operator: &str) -> Result<()> {
    let py = access.raw_python();
    let overrides = single_object_override(py, object.bind(py).as_any())?;
    let mut guard = TempOverride::new(access, &overrides)?;
    let primary = bpy::ops_call(py, "object", operator, &PyDict::new(py)).map(|_| ());
    finish_with_cleanup(primary, guard.close(access))
}

pub(crate) fn add_particle_system(
    object: &Object,
    access: SessionAccess<'_, '_>,
    name: &str,
    spec: &ParticleSpec,
) -> Result<ParticleSystem> {
    let py = access.raw_python();
    transaction::run("add particle system", |runner| {
        runner.non_restorable_step(|| particle_operator(object, access, "particle_system_add"))?;
        // The add operator always selects the new active system. Register its inverse before
        // resolving the typed handle so a malformed handoff is still cleaned up.
        runner
            .register_rollback(move || particle_operator(object, access, "particle_system_remove"));
        let active = object
            .bind(py)
            .getattr(intern!(py, "particle_systems"))?
            .getattr(intern!(py, "active"))?;
        if active.is_none() {
            return Err(BlError::ValueError(
                "particle_system_add did not add a particle system".to_owned(),
            ));
        }
        let system: ParticleSystem = active.extract()?;
        runner.non_restorable_step(|| system.set_name(py, name).map_err(Into::into))?;
        apply_particle_settings(runner, &system.settings(py)?, access, spec)?;
        Ok(system)
    })
}

pub(crate) fn particle_system(
    object: &Object,
    access: SessionAccess<'_, '_>,
    name: &str,
) -> Result<Option<ParticleSystem>> {
    let py = access.raw_python();
    for system in object.particle_systems(py)?.iter(py)? {
        if system.name(py)? == name {
            return Ok(Some(system));
        }
    }
    Ok(None)
}

pub(crate) fn remove_particle_system(
    object: &Object,
    access: SessionAccess<'_, '_>,
    system: &ParticleSystem,
) -> Result<()> {
    let py = access.raw_python();
    // Find the active-index position only after proving that both the exact system and its
    // settings are members of this object's particle-system collection. Names are local labels,
    // and an index found without the identity checks could target a same-named foreign system.
    let requested_system = rna_pointer(system.bind(py).as_any())?;
    let requested_settings = system.settings(py)?;
    let requested_settings = rna_pointer(requested_settings.bind(py).as_any())?;
    let systems = object.particle_systems(py)?;
    let mut index = None;
    for (i, candidate) in systems.iter(py)?.into_iter().enumerate() {
        if rna_pointer(candidate.bind(py).as_any())? == requested_system {
            let candidate_settings = candidate.settings(py)?;
            if rna_pointer(candidate_settings.bind(py).as_any())? != requested_settings {
                return Err(BlError::ValueError(
                    "particle system settings do not belong to the requested system".to_owned(),
                ));
            }
            index = Some(i);
            break;
        }
    }
    let index = index.ok_or_else(|| {
        BlError::ValueError("particle system does not belong to this object".to_owned())
    })?;
    let bound = object.bind(py);
    let overrides = single_object_override(py, bound.as_any())?;
    let mut guard = TempOverride::new(access, &overrides)?;
    let primary = (|| {
        // Blender's remove operator selects the system through active_index. The index is safe to
        // use here because it came from the exact Python-identity match above, never from a name.
        bound
            .getattr(intern!(py, "particle_systems"))?
            .setattr(intern!(py, "active_index"), index)?;
        bpy::ops_call(py, "object", "particle_system_remove", &PyDict::new(py)).map(|_| ())
    })();
    finish_with_cleanup(primary, guard.close(access))
}
