//! Force-field ergonomics over the generated `FieldSettings`.
use blr_sys::bpy::types::{
    FieldSettings, FieldSettingsMethods, FieldSettings_shape, FieldSettings_type, Object,
};
use blr_sys::{PyObjectBase, PyTypeMarker};
use pyo3::{
    intern,
    types::{PyAnyMethods, PyDict},
};

use crate::types::objects::object::ObjectExt;
use crate::types::temp_override::TempOverride;
use crate::utils::{
    pyx::{finish_with_cleanup, single_object_override},
    transaction::{self, RollbackRunner},
};
use crate::{bpy, error::BlError, result::Result, runtime::SessionAccess};

use super::transactional::configure_existing;

/// Common force-field settings, applied by [`crate::ObjectPhysicsExt::set_force_field`].
#[derive(Clone, Debug)]
pub struct ForceFieldSpec {
    /// Field type (Force, Wind, Vortex, …).
    pub kind: FieldSettings_type,
    /// Field strength.
    pub strength: f64,
    /// Convergence toward the field's flow (for wind/vortex).
    pub flow: f64,
    /// Noise amount.
    pub noise: f64,
    /// Noise seed.
    pub seed: i64,
    /// Whether to apply a maximum-distance cutoff.
    pub use_max_distance: bool,
    /// Maximum distance at which the field has an effect.
    pub distance_max: f64,
    /// Falloff power with distance.
    pub falloff_power: f64,
    /// Field shape.
    pub shape: FieldSettings_shape,
}

impl Default for ForceFieldSpec {
    fn default() -> Self {
        Self {
            kind: FieldSettings_type::Force,
            strength: 1.0,
            flow: 0.0,
            noise: 0.0,
            seed: 0,
            use_max_distance: false,
            distance_max: 0.0,
            falloff_power: 0.0,
            shape: FieldSettings_shape::Point,
        }
    }
}

impl ForceFieldSpec {
    /// Field type (Force, Wind, Vortex, …).
    pub fn kind(mut self, kind: FieldSettings_type) -> Self {
        self.kind = kind;
        self
    }

    /// Field strength.
    pub fn strength(mut self, strength: f64) -> Self {
        self.strength = strength;
        self
    }

    /// Convergence toward the field's flow (for wind/vortex).
    pub fn flow(mut self, flow: f64) -> Self {
        self.flow = flow;
        self
    }

    /// Noise amount.
    pub fn noise(mut self, noise: f64) -> Self {
        self.noise = noise;
        self
    }

    /// Noise seed.
    pub fn seed(mut self, seed: i64) -> Self {
        self.seed = seed;
        self
    }

    /// Enables the maximum-distance cutoff and sets it.
    pub fn distance_max(mut self, distance: f64) -> Self {
        self.use_max_distance = true;
        self.distance_max = distance;
        self
    }

    /// Falloff power with distance.
    pub fn falloff_power(mut self, power: f64) -> Self {
        self.falloff_power = power;
        self
    }

    /// Field shape.
    pub fn shape(mut self, shape: FieldSettings_shape) -> Self {
        self.shape = shape;
        self
    }
}

fn apply_field(
    runner: &mut RollbackRunner<'_>,
    field: &FieldSettings,
    access: SessionAccess<'_, '_>,
    spec: &ForceFieldSpec,
) -> Result<()> {
    let py = access.raw_python();
    runner.non_restorable_step(|| field.set_type(py, &spec.kind).map_err(Into::into))?;
    runner.non_restorable_step(|| field.set_strength(py, spec.strength).map_err(Into::into))?;
    runner.non_restorable_step(|| field.set_flow(py, spec.flow).map_err(Into::into))?;
    runner.non_restorable_step(|| field.set_noise(py, spec.noise).map_err(Into::into))?;
    runner.non_restorable_step(|| field.set_seed(py, spec.seed).map_err(Into::into))?;
    runner.non_restorable_step(|| {
        field
            .set_use_max_distance(py, spec.use_max_distance)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        field
            .set_distance_max(py, spec.distance_max)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        field
            .set_falloff_power(py, spec.falloff_power)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| field.set_shape(py, &spec.shape).map_err(Into::into))?;
    Ok(())
}

struct FieldSnapshot {
    kind: FieldSettings_type,
    strength: f64,
    flow: f64,
    noise: f64,
    seed: i64,
    use_max_distance: bool,
    distance_max: f64,
    falloff_power: f64,
    shape: FieldSettings_shape,
}

fn snapshot_field(field: &FieldSettings, py: pyo3::Python<'_>) -> Result<FieldSnapshot> {
    Ok(FieldSnapshot {
        kind: field.r#type(py)?,
        strength: field.strength(py)?,
        flow: field.flow(py)?,
        noise: field.noise(py)?,
        seed: field.seed(py)?,
        use_max_distance: field.use_max_distance(py)?,
        distance_max: field.distance_max(py)?,
        falloff_power: field.falloff_power(py)?,
        shape: field.shape(py)?,
    })
}

fn restore_field(
    field: &FieldSettings,
    py: pyo3::Python<'_>,
    snapshot: FieldSnapshot,
) -> Result<()> {
    let mut result = field
        .set_strength(py, snapshot.strength)
        .map_err(Into::into);
    for step in [
        field.set_flow(py, snapshot.flow).map_err(Into::into),
        field.set_noise(py, snapshot.noise).map_err(Into::into),
        field.set_seed(py, snapshot.seed).map_err(Into::into),
        field
            .set_use_max_distance(py, snapshot.use_max_distance)
            .map_err(Into::into),
        field
            .set_distance_max(py, snapshot.distance_max)
            .map_err(Into::into),
        field
            .set_falloff_power(py, snapshot.falloff_power)
            .map_err(Into::into),
        field.set_shape(py, &snapshot.shape).map_err(Into::into),
        field.set_type(py, &snapshot.kind).map_err(Into::into),
    ] {
        result = finish_with_cleanup(result, step);
    }
    result
}

pub(crate) fn force_field(
    object: &Object,
    access: SessionAccess<'_, '_>,
) -> Result<Option<FieldSettings>> {
    let py = access.raw_python();
    let value = object.bind(py).getattr(intern!(py, "field"))?;
    if value.is_none() {
        return Ok(None);
    }
    Ok(Some(value.extract()?))
}

pub(crate) fn set_force_field(
    object: &Object,
    access: SessionAccess<'_, '_>,
    spec: &ForceFieldSpec,
) -> Result<FieldSettings> {
    let py = access.raw_python();
    if let Some(field) = force_field(object, access)? {
        let snapshot = snapshot_field(&field, py)?;
        let rollback_field = field.clone_ref(py);
        return configure_existing(
            "configure existing force field",
            move || restore_field(&rollback_field, py, snapshot),
            |runner| {
                apply_field(runner, &field, access, spec)?;
                Ok(field)
            },
        );
    }

    transaction::run("enable force field", |runner| {
        object.set_active(access)?;
        let bound = object.bind(py);
        let overrides = single_object_override(py, bound.as_any())?;
        let mut guard = TempOverride::new(access, &overrides)?;
        let primary =
            bpy::ops_call(py, "object", "forcefield_toggle", &PyDict::new(py)).map(|_| ());
        runner.non_restorable_step(|| finish_with_cleanup(primary, guard.close(access)))?;
        runner.register_rollback(move || clear_force_field(object, access));
        let field = force_field(object, access)?
            .ok_or_else(|| BlError::ValueError("could not enable a force field".to_owned()))?;
        apply_field(runner, &field, access, spec)?;
        Ok(field)
    })
}

pub(crate) fn clear_force_field(object: &Object, access: SessionAccess<'_, '_>) -> Result<()> {
    let py = access.raw_python();
    if let Some(field) = force_field(object, access)? {
        field.set_type(py, &FieldSettings_type::None)?;
    }
    Ok(())
}
