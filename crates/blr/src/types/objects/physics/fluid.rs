//! Fluid ergonomics. A fluid modifier is one of three roles selected by `fluid_type`;
//! each exposes its own settings struct.
use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::types::objects::modifier::ModifierExt;
use crate::types::objects::object::ObjectExt;
use blr_sys::bpy::types::{
    FluidDomainSettings, FluidDomainSettingsMethods, FluidDomainSettings_cache_type,
    FluidDomainSettings_domain_type, FluidEffectorSettings, FluidEffectorSettingsMethods,
    FluidEffectorSettings_effector_type, FluidFlowSettings, FluidFlowSettingsMethods,
    FluidFlowSettings_flow_behavior, FluidFlowSettings_flow_type, FluidModifier,
    FluidModifierMethods, FluidModifier_fluid_type, ModifierMethods, Modifier_type, Object,
    ObjectMethods,
};

/// Common fluid-domain settings.
#[derive(Clone, Debug)]
pub struct FluidDomainSpec {
    /// Gas (smoke/fire) or Liquid domain type.
    pub domain_type: FluidDomainSettings_domain_type,
    /// Base resolution divisions.
    pub resolution_max: i64,
    /// Shrink the domain to the simulation bounds.
    pub use_adaptive_domain: bool,
    /// Enable the noise (upres) pass.
    pub use_noise: bool,
    /// Cache strategy.
    pub cache_type: FluidDomainSettings_cache_type,
    /// Simulation time scale.
    pub time_scale: f64,
}

impl Default for FluidDomainSpec {
    fn default() -> Self {
        Self {
            domain_type: FluidDomainSettings_domain_type::Gas,
            resolution_max: 32,
            use_adaptive_domain: false,
            use_noise: false,
            cache_type: FluidDomainSettings_cache_type::Replay,
            time_scale: 1.0,
        }
    }
}

impl FluidDomainSpec {
    /// Gas (smoke/fire) or Liquid.
    pub fn domain_type(mut self, v: FluidDomainSettings_domain_type) -> Self {
        self.domain_type = v;
        self
    }
    /// Base resolution divisions.
    pub fn resolution_max(mut self, v: i64) -> Self {
        self.resolution_max = v;
        self
    }
    /// Shrink the domain to the simulation bounds.
    pub fn use_adaptive_domain(mut self, on: bool) -> Self {
        self.use_adaptive_domain = on;
        self
    }
    /// Enable the noise (upres) pass.
    pub fn use_noise(mut self, on: bool) -> Self {
        self.use_noise = on;
        self
    }
    /// Cache strategy.
    pub fn cache_type(mut self, v: FluidDomainSettings_cache_type) -> Self {
        self.cache_type = v;
        self
    }
    /// Simulation time scale.
    pub fn time_scale(mut self, v: f64) -> Self {
        self.time_scale = v;
        self
    }
}

/// Common fluid-flow settings.
#[derive(Clone, Debug)]
pub struct FluidFlowSpec {
    /// Smoke, Fire, Both, or Liquid flow type.
    pub flow_type: FluidFlowSettings_flow_type,
    /// Inflow, Outflow, or Geometry behavior.
    pub flow_behavior: FluidFlowSettings_flow_behavior,
    /// Whether the flow is emitting.
    pub use_inflow: bool,
    /// Emission surface distance.
    pub surface_distance: f64,
    /// Sub-frame sampling.
    pub subframes: i64,
}

impl Default for FluidFlowSpec {
    fn default() -> Self {
        Self {
            flow_type: FluidFlowSettings_flow_type::Smoke,
            flow_behavior: FluidFlowSettings_flow_behavior::Geometry,
            use_inflow: true,
            surface_distance: 1.5,
            subframes: 0,
        }
    }
}

impl FluidFlowSpec {
    /// Smoke, Fire, Both, or Liquid.
    pub fn flow_type(mut self, v: FluidFlowSettings_flow_type) -> Self {
        self.flow_type = v;
        self
    }
    /// Inflow, Outflow, or Geometry.
    pub fn flow_behavior(mut self, v: FluidFlowSettings_flow_behavior) -> Self {
        self.flow_behavior = v;
        self
    }
    /// Whether the flow is emitting.
    pub fn use_inflow(mut self, on: bool) -> Self {
        self.use_inflow = on;
        self
    }
    /// Emission surface distance.
    pub fn surface_distance(mut self, v: f64) -> Self {
        self.surface_distance = v;
        self
    }
    /// Sub-frame sampling.
    pub fn subframes(mut self, v: i64) -> Self {
        self.subframes = v;
        self
    }
}

/// Common fluid-effector settings.
#[derive(Clone, Debug)]
pub struct FluidEffectorSpec {
    /// Collision or Guide effector type.
    pub effector_type: FluidEffectorSettings_effector_type,
    /// Effector surface distance.
    pub surface_distance: f64,
    /// Whether the effector is active.
    pub use_effector: bool,
    /// Treat the mesh as a closed plane.
    pub use_plane_init: bool,
}

impl Default for FluidEffectorSpec {
    fn default() -> Self {
        Self {
            effector_type: FluidEffectorSettings_effector_type::Collision,
            surface_distance: 0.0,
            use_effector: true,
            use_plane_init: false,
        }
    }
}

impl FluidEffectorSpec {
    /// Collision or Guide.
    pub fn effector_type(mut self, v: FluidEffectorSettings_effector_type) -> Self {
        self.effector_type = v;
        self
    }
    /// Effector surface distance.
    pub fn surface_distance(mut self, v: f64) -> Self {
        self.surface_distance = v;
        self
    }
    /// Whether the effector is active.
    pub fn use_effector(mut self, on: bool) -> Self {
        self.use_effector = on;
        self
    }
    /// Treat the mesh as a closed plane.
    pub fn use_plane_init(mut self, on: bool) -> Self {
        self.use_plane_init = on;
        self
    }
}

fn as_fluid_of_type(
    object: &Object,
    access: SessionAccess<'_, '_>,
    wanted: FluidModifier_fluid_type,
) -> Result<Option<FluidModifier>> {
    let py = access.raw_python();
    for modifier in object.modifiers(py)?.iter(py)? {
        if matches!(modifier.r#type(py)?, Modifier_type::Fluid) {
            let fluid = modifier.as_fluid(access)?;
            if fluid.fluid_type(py)? == wanted {
                return Ok(Some(fluid));
            }
        }
    }
    Ok(None)
}

/// Returns the object's existing Fluid modifier, or adds one if it has none. Blender supports a
/// single Fluid modifier per object (its `fluid_type` selects Domain/Flow/Effector), so the
/// `enable_fluid_*` builders reuse it rather than stacking a duplicate on a repeat call.
fn fluid_modifier_or_add(object: &Object, access: SessionAccess<'_, '_>) -> Result<FluidModifier> {
    let py = access.raw_python();
    for modifier in object.modifiers(py)?.iter(py)? {
        if matches!(modifier.r#type(py)?, Modifier_type::Fluid) {
            return modifier.as_fluid(access);
        }
    }
    object
        .add_modifier(access, Modifier_type::Fluid)?
        .as_fluid(access)
}

pub(crate) fn enable_fluid_domain(
    object: &Object,
    access: SessionAccess<'_, '_>,
    spec: &FluidDomainSpec,
) -> Result<FluidDomainSettings> {
    let py = access.raw_python();
    let fluid = fluid_modifier_or_add(object, access)?;
    fluid.set_fluid_type(py, &FluidModifier_fluid_type::Domain)?;
    let settings = fluid.domain_settings(py)?.ok_or_else(|| {
        BlError::ValueError(
            "Fluid modifier has no domain settings after switching to DOMAIN".to_string(),
        )
    })?;
    settings.set_domain_type(py, &spec.domain_type)?;
    settings.set_resolution_max(py, spec.resolution_max)?;
    settings.set_use_adaptive_domain(py, spec.use_adaptive_domain)?;
    settings.set_use_noise(py, spec.use_noise)?;
    settings.set_cache_type(py, &spec.cache_type)?;
    settings.set_time_scale(py, spec.time_scale)?;
    Ok(settings)
}

pub(crate) fn enable_fluid_flow(
    object: &Object,
    access: SessionAccess<'_, '_>,
    spec: &FluidFlowSpec,
) -> Result<FluidFlowSettings> {
    let py = access.raw_python();
    let fluid = fluid_modifier_or_add(object, access)?;
    fluid.set_fluid_type(py, &FluidModifier_fluid_type::Flow)?;
    let settings = fluid.flow_settings(py)?.ok_or_else(|| {
        BlError::ValueError(
            "Fluid modifier has no flow settings after switching to FLOW".to_string(),
        )
    })?;
    settings.set_flow_type(py, &spec.flow_type)?;
    settings.set_flow_behavior(py, &spec.flow_behavior)?;
    settings.set_use_inflow(py, spec.use_inflow)?;
    settings.set_surface_distance(py, spec.surface_distance)?;
    settings.set_subframes(py, spec.subframes)?;
    Ok(settings)
}

pub(crate) fn enable_fluid_effector(
    object: &Object,
    access: SessionAccess<'_, '_>,
    spec: &FluidEffectorSpec,
) -> Result<FluidEffectorSettings> {
    let py = access.raw_python();
    let fluid = fluid_modifier_or_add(object, access)?;
    fluid.set_fluid_type(py, &FluidModifier_fluid_type::Effector)?;
    let settings = fluid.effector_settings(py)?.ok_or_else(|| {
        BlError::ValueError(
            "Fluid modifier has no effector settings after switching to EFFECTOR".to_string(),
        )
    })?;
    settings.set_effector_type(py, &spec.effector_type)?;
    settings.set_surface_distance(py, spec.surface_distance)?;
    settings.set_use_effector(py, spec.use_effector)?;
    settings.set_use_plane_init(py, spec.use_plane_init)?;
    Ok(settings)
}

pub(crate) fn fluid_domain_settings(
    object: &Object,
    access: SessionAccess<'_, '_>,
) -> Result<Option<FluidDomainSettings>> {
    let py = access.raw_python();
    // A DOMAIN-typed fluid modifier carries its settings; propagate the (theoretical) `None`
    // rather than erroring — absence is already this accessor's "not set up" outcome.
    match as_fluid_of_type(object, access, FluidModifier_fluid_type::Domain)? {
        Some(fluid) => Ok(fluid.domain_settings(py)?),
        None => Ok(None),
    }
}

pub(crate) fn fluid_flow_settings(
    object: &Object,
    access: SessionAccess<'_, '_>,
) -> Result<Option<FluidFlowSettings>> {
    let py = access.raw_python();
    match as_fluid_of_type(object, access, FluidModifier_fluid_type::Flow)? {
        Some(fluid) => Ok(fluid.flow_settings(py)?),
        None => Ok(None),
    }
}

pub(crate) fn fluid_effector_settings(
    object: &Object,
    access: SessionAccess<'_, '_>,
) -> Result<Option<FluidEffectorSettings>> {
    let py = access.raw_python();
    match as_fluid_of_type(object, access, FluidModifier_fluid_type::Effector)? {
        Some(fluid) => Ok(fluid.effector_settings(py)?),
        None => Ok(None),
    }
}
