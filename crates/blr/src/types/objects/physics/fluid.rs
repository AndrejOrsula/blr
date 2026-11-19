//! Fluid ergonomics. A fluid modifier is one of three roles selected by `fluid_type`;
//! each exposes its own settings struct.
use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::types::objects::modifier::ModifierExt;
use crate::types::objects::object::ObjectExt;
use crate::utils::transaction::RollbackRunner;
use crate::utils::{python_helpers, transaction};
use blr_sys::PyTypeMarker;
use blr_sys::bpy::types::{
    FluidDomainSettings, FluidDomainSettings_cache_type, FluidDomainSettings_domain_type,
    FluidDomainSettingsMethods, FluidEffectorSettings, FluidEffectorSettings_effector_type,
    FluidEffectorSettingsMethods, FluidFlowSettings, FluidFlowSettings_flow_behavior,
    FluidFlowSettings_flow_type, FluidFlowSettingsMethods, FluidModifier, FluidModifier_fluid_type,
    FluidModifierMethods, Modifier, Modifier_type, ModifierMethods, Object, ObjectMethods,
};

use super::{numeric, transactional};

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
    #[must_use]
    pub fn domain_type(mut self, v: FluidDomainSettings_domain_type) -> Self {
        self.domain_type = v;
        self
    }
    /// Base resolution divisions.
    #[must_use]
    pub fn resolution_max(mut self, v: i64) -> Self {
        self.resolution_max = v;
        self
    }
    /// Shrink the domain to the simulation bounds.
    #[must_use]
    pub fn use_adaptive_domain(mut self, on: bool) -> Self {
        self.use_adaptive_domain = on;
        self
    }
    /// Enable the noise (upres) pass.
    #[must_use]
    pub fn use_noise(mut self, on: bool) -> Self {
        self.use_noise = on;
        self
    }
    /// Cache strategy.
    #[must_use]
    pub fn cache_type(mut self, v: FluidDomainSettings_cache_type) -> Self {
        self.cache_type = v;
        self
    }
    /// Simulation time scale.
    #[must_use]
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
    #[must_use]
    pub fn flow_type(mut self, v: FluidFlowSettings_flow_type) -> Self {
        self.flow_type = v;
        self
    }
    /// Inflow, Outflow, or Geometry.
    #[must_use]
    pub fn flow_behavior(mut self, v: FluidFlowSettings_flow_behavior) -> Self {
        self.flow_behavior = v;
        self
    }
    /// Whether the flow is emitting.
    #[must_use]
    pub fn use_inflow(mut self, on: bool) -> Self {
        self.use_inflow = on;
        self
    }
    /// Emission surface distance.
    #[must_use]
    pub fn surface_distance(mut self, v: f64) -> Self {
        self.surface_distance = v;
        self
    }
    /// Sub-frame sampling.
    #[must_use]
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
    #[must_use]
    pub fn effector_type(mut self, v: FluidEffectorSettings_effector_type) -> Self {
        self.effector_type = v;
        self
    }
    /// Effector surface distance.
    #[must_use]
    pub fn surface_distance(mut self, v: f64) -> Self {
        self.surface_distance = v;
        self
    }
    /// Whether the effector is active.
    #[must_use]
    pub fn use_effector(mut self, on: bool) -> Self {
        self.use_effector = on;
        self
    }
    /// Treat the mesh as a closed plane.
    #[must_use]
    pub fn use_plane_init(mut self, on: bool) -> Self {
        self.use_plane_init = on;
        self
    }
}

fn validate_domain_spec(spec: &FluidDomainSpec) -> Result<()> {
    numeric::validate_i32("resolution_max", spec.resolution_max)?;
    numeric::validate_f32("time_scale", spec.time_scale)
}

fn validate_flow_spec(spec: &FluidFlowSpec) -> Result<()> {
    numeric::validate_f32("surface_distance", spec.surface_distance)?;
    numeric::validate_i32("subframes", spec.subframes)
}

fn validate_effector_spec(spec: &FluidEffectorSpec) -> Result<()> {
    numeric::validate_f32("surface_distance", spec.surface_distance)
}

fn as_fluid_of_type(
    object: &Object,
    access: SessionAccess<'_, '_>,
    wanted: FluidModifier_fluid_type,
) -> Result<Option<FluidModifier>> {
    let py = access.checked_python()?;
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
fn existing_fluid_modifier(
    object: &Object,
    access: SessionAccess<'_, '_>,
) -> Result<Option<(Modifier, FluidModifier)>> {
    let py = access.checked_python()?;
    for modifier in object.modifiers(py)?.iter(py)? {
        if matches!(modifier.r#type(py)?, Modifier_type::Fluid) {
            let fluid = modifier.as_fluid(access)?;
            return Ok(Some((modifier, fluid)));
        }
    }
    Ok(None)
}

enum FluidSnapshot {
    Domain {
        domain_type: FluidDomainSettings_domain_type,
        resolution_max: i64,
        use_adaptive_domain: bool,
        use_noise: bool,
        cache_type: FluidDomainSettings_cache_type,
        time_scale: f64,
    },
    Flow {
        flow_type: FluidFlowSettings_flow_type,
        flow_behavior: FluidFlowSettings_flow_behavior,
        use_inflow: bool,
        surface_distance: f64,
        subframes: i64,
    },
    Effector {
        effector_type: FluidEffectorSettings_effector_type,
        surface_distance: f64,
        use_effector: bool,
        use_plane_init: bool,
    },
    Other(FluidModifier_fluid_type),
}

fn snapshot_fluid(fluid: &FluidModifier, access: SessionAccess<'_, '_>) -> Result<FluidSnapshot> {
    let py = access.checked_python()?;
    let kind = fluid.fluid_type(py)?;
    match kind {
        FluidModifier_fluid_type::Domain => {
            let settings = fluid.domain_settings(py)?.ok_or_else(|| {
                BlError::ValueError("DOMAIN fluid modifier has no settings".to_owned())
            })?;
            Ok(FluidSnapshot::Domain {
                domain_type: settings.domain_type(py)?,
                resolution_max: settings.resolution_max(py)?,
                use_adaptive_domain: settings.use_adaptive_domain(py)?,
                use_noise: settings.use_noise(py)?,
                cache_type: settings.cache_type(py)?,
                time_scale: settings.time_scale(py)?,
            })
        }
        FluidModifier_fluid_type::Flow => {
            let settings = fluid.flow_settings(py)?.ok_or_else(|| {
                BlError::ValueError("FLOW fluid modifier has no settings".to_owned())
            })?;
            Ok(FluidSnapshot::Flow {
                flow_type: settings.flow_type(py)?,
                flow_behavior: settings.flow_behavior(py)?,
                use_inflow: settings.use_inflow(py)?,
                surface_distance: settings.surface_distance(py)?,
                subframes: settings.subframes(py)?,
            })
        }
        FluidModifier_fluid_type::Effector => {
            let settings = fluid.effector_settings(py)?.ok_or_else(|| {
                BlError::ValueError("EFFECTOR fluid modifier has no settings".to_owned())
            })?;
            Ok(FluidSnapshot::Effector {
                effector_type: settings.effector_type(py)?,
                surface_distance: settings.surface_distance(py)?,
                use_effector: settings.use_effector(py)?,
                use_plane_init: settings.use_plane_init(py)?,
            })
        }
        other @ FluidModifier_fluid_type::None => Ok(FluidSnapshot::Other(other)),
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one inverse restores every fluid snapshot variant and continues cleanup writes"
)]
fn restore_fluid(
    fluid: &FluidModifier,
    access: SessionAccess<'_, '_>,
    snapshot: &FluidSnapshot,
) -> Result<()> {
    match snapshot {
        FluidSnapshot::Domain {
            domain_type,
            resolution_max,
            use_adaptive_domain,
            use_noise,
            cache_type,
            time_scale,
        } => {
            fluid.set_fluid_type(access.checked_python()?, &FluidModifier_fluid_type::Domain)?;
            let settings = fluid
                .domain_settings(access.checked_python()?)?
                .ok_or_else(|| {
                    BlError::ValueError("could not restore DOMAIN fluid settings".to_owned())
                })?;
            let mut result = access.checked_python().and_then(|py| {
                settings
                    .set_domain_type(py, domain_type)
                    .map_err(Into::into)
            });
            for step in [
                access.checked_python().and_then(|py| {
                    settings
                        .set_resolution_max(py, *resolution_max)
                        .map_err(Into::into)
                }),
                access.checked_python().and_then(|py| {
                    settings
                        .set_use_adaptive_domain(py, *use_adaptive_domain)
                        .map_err(Into::into)
                }),
                access
                    .checked_python()
                    .and_then(|py| settings.set_use_noise(py, *use_noise).map_err(Into::into)),
                access
                    .checked_python()
                    .and_then(|py| settings.set_cache_type(py, cache_type).map_err(Into::into)),
                access
                    .checked_python()
                    .and_then(|py| settings.set_time_scale(py, *time_scale).map_err(Into::into)),
            ] {
                result = python_helpers::finish_with_cleanup(result, step);
            }
            result
        }
        FluidSnapshot::Flow {
            flow_type,
            flow_behavior,
            use_inflow,
            surface_distance,
            subframes,
        } => {
            fluid.set_fluid_type(access.checked_python()?, &FluidModifier_fluid_type::Flow)?;
            let settings = fluid
                .flow_settings(access.checked_python()?)?
                .ok_or_else(|| {
                    BlError::ValueError("could not restore FLOW fluid settings".to_owned())
                })?;
            let mut result = access
                .checked_python()
                .and_then(|py| settings.set_flow_type(py, flow_type).map_err(Into::into));
            for step in [
                access.checked_python().and_then(|py| {
                    settings
                        .set_flow_behavior(py, flow_behavior)
                        .map_err(Into::into)
                }),
                access
                    .checked_python()
                    .and_then(|py| settings.set_use_inflow(py, *use_inflow).map_err(Into::into)),
                access.checked_python().and_then(|py| {
                    settings
                        .set_surface_distance(py, *surface_distance)
                        .map_err(Into::into)
                }),
                access
                    .checked_python()
                    .and_then(|py| settings.set_subframes(py, *subframes).map_err(Into::into)),
            ] {
                result = python_helpers::finish_with_cleanup(result, step);
            }
            result
        }
        FluidSnapshot::Effector {
            effector_type,
            surface_distance,
            use_effector,
            use_plane_init,
        } => {
            fluid.set_fluid_type(
                access.checked_python()?,
                &FluidModifier_fluid_type::Effector,
            )?;
            let settings = fluid
                .effector_settings(access.checked_python()?)?
                .ok_or_else(|| {
                    BlError::ValueError("could not restore EFFECTOR fluid settings".to_owned())
                })?;
            let mut result = access.checked_python().and_then(|py| {
                settings
                    .set_effector_type(py, effector_type)
                    .map_err(Into::into)
            });
            for step in [
                access.checked_python().and_then(|py| {
                    settings
                        .set_surface_distance(py, *surface_distance)
                        .map_err(Into::into)
                }),
                access.checked_python().and_then(|py| {
                    settings
                        .set_use_effector(py, *use_effector)
                        .map_err(Into::into)
                }),
                access.checked_python().and_then(|py| {
                    settings
                        .set_use_plane_init(py, *use_plane_init)
                        .map_err(Into::into)
                }),
            ] {
                result = python_helpers::finish_with_cleanup(result, step);
            }
            result
        }
        FluidSnapshot::Other(kind) => {
            fluid.set_fluid_type(access.checked_python()?, kind)?;
            Ok(())
        }
    }
}

/// Whether configuration writes the Blender modifier's `fluid_type` first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum FluidTypeSelection {
    /// Use the modifier's already selected `fluid_type`.
    Keep,
    /// Write the `fluid_type` for the settings being configured.
    Set,
}

fn configure_domain(
    runner: &mut RollbackRunner<'_>,
    fluid: &FluidModifier,
    access: SessionAccess<'_, '_>,
    spec: &FluidDomainSpec,
    type_selection: FluidTypeSelection,
) -> Result<FluidDomainSettings> {
    if type_selection == FluidTypeSelection::Set {
        runner.non_restorable_step(|| {
            fluid
                .set_fluid_type(access.checked_python()?, &FluidModifier_fluid_type::Domain)
                .map_err(Into::into)
        })?;
    }
    let settings = runner.non_restorable_step(|| {
        fluid
            .domain_settings(access.checked_python()?)?
            .ok_or_else(|| {
                BlError::ValueError(
                    "Fluid modifier has no domain settings after switching to DOMAIN".to_owned(),
                )
            })
    })?;
    runner.non_restorable_step(|| {
        settings
            .set_domain_type(access.checked_python()?, &spec.domain_type)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        settings
            .set_resolution_max(access.checked_python()?, spec.resolution_max)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        settings
            .set_use_adaptive_domain(access.checked_python()?, spec.use_adaptive_domain)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        settings
            .set_use_noise(access.checked_python()?, spec.use_noise)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        settings
            .set_cache_type(access.checked_python()?, &spec.cache_type)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        settings
            .set_time_scale(access.checked_python()?, spec.time_scale)
            .map_err(Into::into)
    })?;
    Ok(settings)
}

fn configure_flow(
    runner: &mut RollbackRunner<'_>,
    fluid: &FluidModifier,
    access: SessionAccess<'_, '_>,
    spec: &FluidFlowSpec,
    type_selection: FluidTypeSelection,
) -> Result<FluidFlowSettings> {
    if type_selection == FluidTypeSelection::Set {
        runner.non_restorable_step(|| {
            fluid
                .set_fluid_type(access.checked_python()?, &FluidModifier_fluid_type::Flow)
                .map_err(Into::into)
        })?;
    }
    let settings = runner.non_restorable_step(|| {
        fluid
            .flow_settings(access.checked_python()?)?
            .ok_or_else(|| {
                BlError::ValueError(
                    "Fluid modifier has no flow settings after switching to FLOW".to_owned(),
                )
            })
    })?;
    runner.non_restorable_step(|| {
        settings
            .set_flow_type(access.checked_python()?, &spec.flow_type)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        settings
            .set_flow_behavior(access.checked_python()?, &spec.flow_behavior)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        settings
            .set_use_inflow(access.checked_python()?, spec.use_inflow)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        settings
            .set_surface_distance(access.checked_python()?, spec.surface_distance)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        settings
            .set_subframes(access.checked_python()?, spec.subframes)
            .map_err(Into::into)
    })?;
    Ok(settings)
}

fn configure_effector(
    runner: &mut RollbackRunner<'_>,
    fluid: &FluidModifier,
    access: SessionAccess<'_, '_>,
    spec: &FluidEffectorSpec,
    type_selection: FluidTypeSelection,
) -> Result<FluidEffectorSettings> {
    if type_selection == FluidTypeSelection::Set {
        runner.non_restorable_step(|| {
            fluid
                .set_fluid_type(
                    access.checked_python()?,
                    &FluidModifier_fluid_type::Effector,
                )
                .map_err(Into::into)
        })?;
    }
    let settings = runner.non_restorable_step(|| {
        fluid
            .effector_settings(access.checked_python()?)?
            .ok_or_else(|| {
                BlError::ValueError(
                    "Fluid modifier has no effector settings after switching to EFFECTOR"
                        .to_owned(),
                )
            })
    })?;
    runner.non_restorable_step(|| {
        settings
            .set_effector_type(access.checked_python()?, &spec.effector_type)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        settings
            .set_surface_distance(access.checked_python()?, spec.surface_distance)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        settings
            .set_use_effector(access.checked_python()?, spec.use_effector)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        settings
            .set_use_plane_init(access.checked_python()?, spec.use_plane_init)
            .map_err(Into::into)
    })?;
    Ok(settings)
}

pub(crate) fn enable_fluid_domain(
    object: &Object,
    access: SessionAccess<'_, '_>,
    spec: &FluidDomainSpec,
) -> Result<FluidDomainSettings> {
    let py = access.checked_python()?;
    validate_domain_spec(spec)?;
    if let Some((_, fluid)) = existing_fluid_modifier(object, access)? {
        if matches!(fluid.fluid_type(py)?, FluidModifier_fluid_type::Domain) {
            let snapshot = snapshot_fluid(&fluid, access)?;
            let rollback = fluid.clone_ref(py);
            return transactional::configure_existing(
                "configure existing fluid domain",
                move || restore_fluid(&rollback, access, &snapshot),
                |runner| configure_domain(runner, &fluid, access, spec, FluidTypeSelection::Keep),
            );
        }
        return transaction::run("transition fluid modifier to domain", |runner| {
            // Changing roles can make Blender discard role-specific settings that this facade
            // does not own. Do not claim those hidden values are restorable.
            runner.irreversible_step(|| {
                fluid
                    .set_fluid_type(py, &FluidModifier_fluid_type::Domain)
                    .map_err(Into::into)
            })?;
            configure_domain(runner, &fluid, access, spec, FluidTypeSelection::Keep)
        });
    }
    let (_, settings) = transactional::configure_created(
        "enable fluid domain",
        |runner| runner.non_restorable_step(|| object.add_modifier(access, Modifier_type::Fluid)),
        |modifier: &Modifier| modifier.clone_ref(py),
        |modifier| object.remove_modifier(access, &modifier),
        |runner, modifier| {
            let fluid = runner.non_restorable_step(|| modifier.as_fluid(access))?;
            configure_domain(runner, &fluid, access, spec, FluidTypeSelection::Set)
        },
    )?;
    Ok(settings)
}

pub(crate) fn enable_fluid_flow(
    object: &Object,
    access: SessionAccess<'_, '_>,
    spec: &FluidFlowSpec,
) -> Result<FluidFlowSettings> {
    let py = access.checked_python()?;
    validate_flow_spec(spec)?;
    if let Some((_, fluid)) = existing_fluid_modifier(object, access)? {
        if matches!(fluid.fluid_type(py)?, FluidModifier_fluid_type::Flow) {
            let snapshot = snapshot_fluid(&fluid, access)?;
            let rollback = fluid.clone_ref(py);
            return transactional::configure_existing(
                "configure existing fluid flow",
                move || restore_fluid(&rollback, access, &snapshot),
                |runner| configure_flow(runner, &fluid, access, spec, FluidTypeSelection::Keep),
            );
        }
        return transaction::run("transition fluid modifier to flow", |runner| {
            runner.irreversible_step(|| {
                fluid
                    .set_fluid_type(py, &FluidModifier_fluid_type::Flow)
                    .map_err(Into::into)
            })?;
            configure_flow(runner, &fluid, access, spec, FluidTypeSelection::Keep)
        });
    }
    let (_, settings) = transactional::configure_created(
        "enable fluid flow",
        |runner| runner.non_restorable_step(|| object.add_modifier(access, Modifier_type::Fluid)),
        |modifier: &Modifier| modifier.clone_ref(py),
        |modifier| object.remove_modifier(access, &modifier),
        |runner, modifier| {
            let fluid = runner.non_restorable_step(|| modifier.as_fluid(access))?;
            configure_flow(runner, &fluid, access, spec, FluidTypeSelection::Set)
        },
    )?;
    Ok(settings)
}

pub(crate) fn enable_fluid_effector(
    object: &Object,
    access: SessionAccess<'_, '_>,
    spec: &FluidEffectorSpec,
) -> Result<FluidEffectorSettings> {
    let py = access.checked_python()?;
    validate_effector_spec(spec)?;
    if let Some((_, fluid)) = existing_fluid_modifier(object, access)? {
        if matches!(fluid.fluid_type(py)?, FluidModifier_fluid_type::Effector) {
            let snapshot = snapshot_fluid(&fluid, access)?;
            let rollback = fluid.clone_ref(py);
            return transactional::configure_existing(
                "configure existing fluid effector",
                move || restore_fluid(&rollback, access, &snapshot),
                |runner| configure_effector(runner, &fluid, access, spec, FluidTypeSelection::Keep),
            );
        }
        return transaction::run("transition fluid modifier to effector", |runner| {
            runner.irreversible_step(|| {
                fluid
                    .set_fluid_type(py, &FluidModifier_fluid_type::Effector)
                    .map_err(Into::into)
            })?;
            configure_effector(runner, &fluid, access, spec, FluidTypeSelection::Keep)
        });
    }
    let (_, settings) = transactional::configure_created(
        "enable fluid effector",
        |runner| runner.non_restorable_step(|| object.add_modifier(access, Modifier_type::Fluid)),
        |modifier: &Modifier| modifier.clone_ref(py),
        |modifier| object.remove_modifier(access, &modifier),
        |runner, modifier| {
            let fluid = runner.non_restorable_step(|| modifier.as_fluid(access))?;
            configure_effector(runner, &fluid, access, spec, FluidTypeSelection::Set)
        },
    )?;
    Ok(settings)
}

pub(crate) fn fluid_domain_settings(
    object: &Object,
    access: SessionAccess<'_, '_>,
) -> Result<Option<FluidDomainSettings>> {
    let py = access.checked_python()?;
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
    let py = access.checked_python()?;
    match as_fluid_of_type(object, access, FluidModifier_fluid_type::Flow)? {
        Some(fluid) => Ok(fluid.flow_settings(py)?),
        None => Ok(None),
    }
}

pub(crate) fn fluid_effector_settings(
    object: &Object,
    access: SessionAccess<'_, '_>,
) -> Result<Option<FluidEffectorSettings>> {
    let py = access.checked_python()?;
    match as_fluid_of_type(object, access, FluidModifier_fluid_type::Effector)? {
        Some(fluid) => Ok(fluid.effector_settings(py)?),
        None => Ok(None),
    }
}

#[cfg(test)]
mod numeric_preflight_tests {
    use std::ffi::CString;
    use std::fmt::Debug;

    use super::super::ObjectPhysicsExt;
    use super::*;
    use crate::runtime::BlenderSession;
    use crate::utils::test_child;
    use pyo3::prelude::{Bound, PyAny, Python};
    use pyo3::types::PyAnyMethods;
    use std::env;

    const CHILD: &str = "BLR_FLUID_NUMERIC_PREFLIGHT_CHILD";
    const TEST_NAME: &str = "types::objects::physics::fluid::numeric_preflight_tests::invalid_numeric_specs_skip_modifier_access_and_mutation";

    fn fake_bpy_source((major, minor, patch): (u64, u64, u64)) -> CString {
        CString::new(format!(
            r"import sys, types
fake_bpy = types.SimpleNamespace()
fake_bpy.app = types.SimpleNamespace()
fake_bpy.app.version = ({major}, {minor}, {patch})
fake_bpy.app.handlers = types.SimpleNamespace()
fake_bpy.app.handlers.load_pre = []
fake_bpy.app.handlers.load_post = []
fake_bpy.app.handlers.load_post_fail = []
def persistent(callback):
    callback._bpy_persistent = None
    return callback
fake_bpy.app.handlers.persistent = persistent
class Object:
    def __init__(self):
        object.__setattr__(self, 'modifier_reads', 0)
        object.__setattr__(self, 'mutation_writes', 0)
    @property
    def modifiers(self):
        self.modifier_reads += 1
        raise RuntimeError('modifier collection must not be inspected')
    def __setattr__(self, name, value):
        if name not in ('modifier_reads', 'mutation_writes'):
            object.__setattr__(self, 'mutation_writes', self.mutation_writes + 1)
        object.__setattr__(self, name, value)
fake_types = types.ModuleType('bpy.types')
fake_types.Object = Object
fake_bpy.types = fake_types
sys.modules['bpy.types'] = fake_types
fake_bpy.data = types.SimpleNamespace()
sys.modules['bpy'] = fake_bpy
"
        ))
        .expect("fake bpy source has no interior NUL")
    }

    fn assert_rejected_before_object_access<T: Debug>(
        fake_object: &Bound<'_, PyAny>,
        call: impl FnOnce() -> Result<T>,
    ) {
        fake_object
            .setattr("modifier_reads", 0)
            .expect("reset modifier read counter");
        fake_object
            .setattr("mutation_writes", 0)
            .expect("reset mutation counter");
        let result = call();
        let modifier_reads = fake_object
            .getattr("modifier_reads")
            .and_then(|value| value.extract::<usize>())
            .expect("read modifier counter");
        assert_eq!(modifier_reads, 0, "invalid spec inspected modifiers");
        let mutation_writes = fake_object
            .getattr("mutation_writes")
            .and_then(|value| value.extract::<usize>())
            .expect("read mutation counter");
        assert_eq!(mutation_writes, 0, "invalid spec mutated fake object");
        assert!(
            matches!(&result, Err(BlError::ValueError(_))),
            "invalid numeric spec must return ValueError, got {result:?}"
        );
    }

    #[test]
    fn invalid_numeric_specs_skip_modifier_access_and_mutation() {
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(TEST_NAME, CHILD, "1");
            return;
        }

        Python::initialize();
        Python::attach(|py| {
            let version = blr_sys::BLENDER_VERSION;
            py.run(fake_bpy_source(version).as_c_str(), None, None)
                .expect("fake bpy runtime fixture must install");
            let session = BlenderSession::from_attached(py)
                .expect("fake bpy must activate a runtime session");
            let fake_object = py
                .eval(c"fake_bpy.types.Object()", None, None)
                .expect("fake object constructs");
            let object = Object::from_py_any(fake_object.clone())
                .expect("fake object satisfies generated Object wrapper");

            session
                .with_python(|access| {
                    let domain_integer = FluidDomainSpec::default().resolution_max(i64::MAX);
                    assert_rejected_before_object_access(&fake_object, || {
                        object.enable_fluid_domain(access, &domain_integer)
                    });
                    let domain_float = FluidDomainSpec::default().time_scale(f64::NAN);
                    assert_rejected_before_object_access(&fake_object, || {
                        object.enable_fluid_domain(access, &domain_float)
                    });
                    let flow_integer = FluidFlowSpec::default().subframes(i64::MAX);
                    assert_rejected_before_object_access(&fake_object, || {
                        object.enable_fluid_flow(access, &flow_integer)
                    });
                    let flow_float = FluidFlowSpec::default().surface_distance(f64::INFINITY);
                    assert_rejected_before_object_access(&fake_object, || {
                        object.enable_fluid_flow(access, &flow_float)
                    });
                    let effector_float = FluidEffectorSpec::default().surface_distance(f64::MAX);
                    assert_rejected_before_object_access(&fake_object, || {
                        object.enable_fluid_effector(access, &effector_float)
                    });
                    Ok(())
                })
                .expect("invalid specs are rejected before fake-object access");
        });
    }
}
