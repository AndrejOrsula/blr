//! Force-field ergonomics over the generated `FieldSettings`.
use blr_sys::bpy::types::{
    FieldSettings, FieldSettingsMethods, FieldSettings_shape, FieldSettings_type, Object,
};
use blr_sys::PyObjectBase;
use pyo3::{
    intern,
    types::{PyAnyMethods, PyDict},
};

use crate::types::objects::object::ObjectExt;
use crate::types::temp_override::TempOverride;
use crate::utils::pyx::{finish_with_cleanup, single_object_override};
use crate::{bpy, error::BlError, result::Result, runtime::SessionAccess};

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
    field: &FieldSettings,
    access: SessionAccess<'_, '_>,
    spec: &ForceFieldSpec,
) -> Result<()> {
    let py = access.raw_python();
    field.set_type(py, &spec.kind)?;
    field.set_strength(py, spec.strength)?;
    field.set_flow(py, spec.flow)?;
    field.set_noise(py, spec.noise)?;
    field.set_seed(py, spec.seed)?;
    field.set_use_max_distance(py, spec.use_max_distance)?;
    field.set_distance_max(py, spec.distance_max)?;
    field.set_falloff_power(py, spec.falloff_power)?;
    field.set_shape(py, &spec.shape)?;
    Ok(())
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
    if force_field(object, access)?.is_none() {
        object.set_active(access)?;
        let bound = object.bind(py);
        let overrides = single_object_override(py, bound.as_any())?;
        let mut guard = TempOverride::new(access, &overrides)?;
        let primary =
            bpy::ops_call(py, "object", "forcefield_toggle", &PyDict::new(py)).map(|_| ());
        finish_with_cleanup(primary, guard.close(access))?;
    }
    let field = force_field(object, access)?
        .ok_or_else(|| BlError::ValueError("could not enable a force field".to_string()))?;
    apply_field(&field, access, spec)?;
    Ok(field)
}

pub(crate) fn clear_force_field(object: &Object, access: SessionAccess<'_, '_>) -> Result<()> {
    let py = access.raw_python();
    if let Some(field) = force_field(object, access)? {
        field.set_type(py, &FieldSettings_type::None)?;
    }
    Ok(())
}
