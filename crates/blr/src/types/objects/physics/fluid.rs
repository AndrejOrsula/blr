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

/// Reads the current fluid role and snapshots its owned settings.
fn snapshot_fluid(fluid: &FluidModifier, access: SessionAccess<'_, '_>) -> Result<FluidSnapshot> {
    let py = access.checked_python()?;
    let kind = fluid.fluid_type(py)?;
    match kind {
        FluidModifier_fluid_type::Domain => snapshot_fluid_domain(py, fluid),
        FluidModifier_fluid_type::Flow => snapshot_fluid_flow(py, fluid),
        FluidModifier_fluid_type::Effector => snapshot_fluid_effector(py, fluid),
        other @ FluidModifier_fluid_type::None => Ok(FluidSnapshot::Other(other)),
    }
}

/// Requires domain settings to be present before snapshotting owned properties.
fn snapshot_domain_settings(
    py: pyo3::Python<'_>,
    fluid: &FluidModifier,
) -> Result<FluidDomainSettings> {
    fluid
        .domain_settings(py)?
        .ok_or_else(|| BlError::ValueError("DOMAIN fluid modifier has no settings".to_owned()))
}

/// Reads the domain settings and the properties owned by the fluid facade.
fn snapshot_fluid_domain(py: pyo3::Python<'_>, fluid: &FluidModifier) -> Result<FluidSnapshot> {
    let settings = snapshot_domain_settings(py, fluid)?;
    Ok(FluidSnapshot::Domain {
        domain_type: settings.domain_type(py)?,
        resolution_max: settings.resolution_max(py)?,
        use_adaptive_domain: settings.use_adaptive_domain(py)?,
        use_noise: settings.use_noise(py)?,
        cache_type: settings.cache_type(py)?,
        time_scale: settings.time_scale(py)?,
    })
}

/// Reads the flow settings and the properties owned by the fluid facade.
fn snapshot_fluid_flow(py: pyo3::Python<'_>, fluid: &FluidModifier) -> Result<FluidSnapshot> {
    let settings = fluid
        .flow_settings(py)?
        .ok_or_else(|| BlError::ValueError("FLOW fluid modifier has no settings".to_owned()))?;
    Ok(FluidSnapshot::Flow {
        flow_type: settings.flow_type(py)?,
        flow_behavior: settings.flow_behavior(py)?,
        use_inflow: settings.use_inflow(py)?,
        surface_distance: settings.surface_distance(py)?,
        subframes: settings.subframes(py)?,
    })
}

/// Reads the effector settings and the properties owned by the fluid facade.
fn snapshot_fluid_effector(py: pyo3::Python<'_>, fluid: &FluidModifier) -> Result<FluidSnapshot> {
    let settings = fluid
        .effector_settings(py)?
        .ok_or_else(|| BlError::ValueError("EFFECTOR fluid modifier has no settings".to_owned()))?;
    Ok(FluidSnapshot::Effector {
        effector_type: settings.effector_type(py)?,
        surface_distance: settings.surface_distance(py)?,
        use_effector: settings.use_effector(py)?,
        use_plane_init: settings.use_plane_init(py)?,
    })
}

/// Borrowed snapshot fields needed to restore a `DOMAIN` fluid modifier.
struct DomainRestore<'a> {
    /// Domain type (`GAS` or `LIQUID`).
    domain_type: &'a FluidDomainSettings_domain_type,
    /// Maximum domain resolution divisions.
    resolution_max: i64,
    /// Whether adaptive domain sizing is enabled.
    use_adaptive_domain: bool,
    /// Whether upres noise is enabled.
    use_noise: bool,
    /// Cache storage strategy.
    cache_type: &'a FluidDomainSettings_cache_type,
    /// Simulation time scale.
    time_scale: f64,
}

/// Borrowed snapshot fields needed to restore a `FLOW` fluid modifier.
struct FlowRestore<'a> {
    /// Flow type (`SMOKE`, `BOTH`, `FIRE`, or `LIQUID`).
    flow_type: &'a FluidFlowSettings_flow_type,
    /// Flow behavior (`INFLOW`, `OUTFLOW`, or `GEOMETRY`).
    flow_behavior: &'a FluidFlowSettings_flow_behavior,
    /// Whether flow emission is enabled.
    use_inflow: bool,
    /// Surface emission offset.
    surface_distance: f64,
    /// Emission subframes.
    subframes: i64,
}

/// Borrowed snapshot fields needed to restore an `EFFECTOR` fluid modifier.
struct EffectorRestore<'a> {
    /// Effector type (`COLLISION` or `GUIDE`).
    effector_type: &'a FluidEffectorSettings_effector_type,
    /// Surface distance margin.
    surface_distance: f64,
    /// Whether the effector is enabled.
    use_effector: bool,
    /// Whether plane initialization is enabled.
    use_plane_init: bool,
}

/// Executes one Python restore setter under `access.checked_python()`.
fn restore_step(
    access: SessionAccess<'_, '_>,
    apply: impl FnOnce(pyo3::Python<'_>) -> pyo3::PyResult<()>,
) -> Result<()> {
    access
        .checked_python()
        .and_then(|py| apply(py).map_err(Into::into))
}

/// Folds sequential restore results so every cleanup write runs and pairs any errors.
fn fold_restore_steps(first: Result<()>, rest: impl IntoIterator<Item = Result<()>>) -> Result<()> {
    let mut result = first;
    for step in rest {
        result = python_helpers::finish_with_cleanup(result, step);
    }
    result
}

/// Restores a snapshotted `DOMAIN` fluid modifier and all owned domain settings.
fn restore_fluid_domain(
    fluid: &FluidModifier,
    access: SessionAccess<'_, '_>,
    domain: &DomainRestore<'_>,
) -> Result<()> {
    fluid.set_fluid_type(access.checked_python()?, &FluidModifier_fluid_type::Domain)?;
    let settings = fluid
        .domain_settings(access.checked_python()?)?
        .ok_or_else(|| BlError::ValueError("could not restore DOMAIN fluid settings".to_owned()))?;
    let first = restore_step(access, |py| {
        settings.set_domain_type(py, domain.domain_type)
    });
    let rest = [
        restore_step(access, |py| {
            settings.set_resolution_max(py, domain.resolution_max)
        }),
        restore_step(access, |py| {
            settings.set_use_adaptive_domain(py, domain.use_adaptive_domain)
        }),
        restore_step(access, |py| settings.set_use_noise(py, domain.use_noise)),
        restore_step(access, |py| settings.set_cache_type(py, domain.cache_type)),
        restore_step(access, |py| settings.set_time_scale(py, domain.time_scale)),
    ];
    fold_restore_steps(first, rest)
}

/// Restores a snapshotted `FLOW` fluid modifier and all owned flow settings.
fn restore_fluid_flow(
    fluid: &FluidModifier,
    access: SessionAccess<'_, '_>,
    flow: &FlowRestore<'_>,
) -> Result<()> {
    fluid.set_fluid_type(access.checked_python()?, &FluidModifier_fluid_type::Flow)?;
    let settings = fluid
        .flow_settings(access.checked_python()?)?
        .ok_or_else(|| BlError::ValueError("could not restore FLOW fluid settings".to_owned()))?;
    let first = restore_step(access, |py| settings.set_flow_type(py, flow.flow_type));
    let rest = [
        restore_step(access, |py| {
            settings.set_flow_behavior(py, flow.flow_behavior)
        }),
        restore_step(access, |py| settings.set_use_inflow(py, flow.use_inflow)),
        restore_step(access, |py| {
            settings.set_surface_distance(py, flow.surface_distance)
        }),
        restore_step(access, |py| settings.set_subframes(py, flow.subframes)),
    ];
    fold_restore_steps(first, rest)
}

/// Restores a snapshotted `EFFECTOR` fluid modifier and all owned effector settings.
fn restore_fluid_effector(
    fluid: &FluidModifier,
    access: SessionAccess<'_, '_>,
    effector: &EffectorRestore<'_>,
) -> Result<()> {
    fluid.set_fluid_type(
        access.checked_python()?,
        &FluidModifier_fluid_type::Effector,
    )?;
    let settings = fluid
        .effector_settings(access.checked_python()?)?
        .ok_or_else(|| {
            BlError::ValueError("could not restore EFFECTOR fluid settings".to_owned())
        })?;
    let first = restore_step(access, |py| {
        settings.set_effector_type(py, effector.effector_type)
    });
    let rest = [
        restore_step(access, |py| {
            settings.set_surface_distance(py, effector.surface_distance)
        }),
        restore_step(access, |py| {
            settings.set_use_effector(py, effector.use_effector)
        }),
        restore_step(access, |py| {
            settings.set_use_plane_init(py, effector.use_plane_init)
        }),
    ];
    fold_restore_steps(first, rest)
}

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
        } => restore_fluid_domain(
            fluid,
            access,
            &DomainRestore {
                domain_type,
                resolution_max: *resolution_max,
                use_adaptive_domain: *use_adaptive_domain,
                use_noise: *use_noise,
                cache_type,
                time_scale: *time_scale,
            },
        ),
        FluidSnapshot::Flow {
            flow_type,
            flow_behavior,
            use_inflow,
            surface_distance,
            subframes,
        } => restore_fluid_flow(
            fluid,
            access,
            &FlowRestore {
                flow_type,
                flow_behavior,
                use_inflow: *use_inflow,
                surface_distance: *surface_distance,
                subframes: *subframes,
            },
        ),
        FluidSnapshot::Effector {
            effector_type,
            surface_distance,
            use_effector,
            use_plane_init,
        } => restore_fluid_effector(
            fluid,
            access,
            &EffectorRestore {
                effector_type,
                surface_distance: *surface_distance,
                use_effector: *use_effector,
                use_plane_init: *use_plane_init,
            },
        ),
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

/// Runs one non-restorable fluid configuration step after checking Python session access.
fn run_fluid_step<T>(
    runner: &mut RollbackRunner<'_>,
    access: SessionAccess<'_, '_>,
    step: impl FnOnce(pyo3::Python<'_>) -> pyo3::PyResult<T>,
) -> Result<T> {
    runner.non_restorable_step(|| step(access.checked_python()?).map_err(Into::into))
}

/// Sets `fluid.fluid_type` when `type_selection` is `Set`.
fn ensure_fluid_type(
    runner: &mut RollbackRunner<'_>,
    fluid: &FluidModifier,
    access: SessionAccess<'_, '_>,
    type_selection: FluidTypeSelection,
    fluid_type: FluidModifier_fluid_type,
) -> Result<()> {
    if type_selection == FluidTypeSelection::Set {
        run_fluid_step(runner, access, |py| fluid.set_fluid_type(py, &fluid_type))?;
    }
    Ok(())
}

/// Acquires `FluidDomainSettings` for `fluid` after optional role selection.
fn acquire_domain_settings(
    runner: &mut RollbackRunner<'_>,
    fluid: &FluidModifier,
    access: SessionAccess<'_, '_>,
    type_selection: FluidTypeSelection,
) -> Result<FluidDomainSettings> {
    ensure_fluid_type(
        runner,
        fluid,
        access,
        type_selection,
        FluidModifier_fluid_type::Domain,
    )?;
    runner.non_restorable_step(|| {
        fluid
            .domain_settings(access.checked_python()?)?
            .ok_or_else(|| {
                BlError::ValueError(
                    "Fluid modifier has no domain settings after switching to DOMAIN".to_owned(),
                )
            })
    })
}

/// Applies all domain spec properties sequentially on `settings`.
fn apply_domain_settings(
    runner: &mut RollbackRunner<'_>,
    settings: &FluidDomainSettings,
    access: SessionAccess<'_, '_>,
    spec: &FluidDomainSpec,
) -> Result<()> {
    run_fluid_step(runner, access, |py| {
        settings.set_domain_type(py, &spec.domain_type)
    })?;
    run_fluid_step(runner, access, |py| {
        settings.set_resolution_max(py, spec.resolution_max)
    })?;
    run_fluid_step(runner, access, |py| {
        settings.set_use_adaptive_domain(py, spec.use_adaptive_domain)
    })?;
    run_fluid_step(runner, access, |py| {
        settings.set_use_noise(py, spec.use_noise)
    })?;
    run_fluid_step(runner, access, |py| {
        settings.set_cache_type(py, &spec.cache_type)
    })?;
    run_fluid_step(runner, access, |py| {
        settings.set_time_scale(py, spec.time_scale)
    })?;
    Ok(())
}

fn configure_domain(
    runner: &mut RollbackRunner<'_>,
    fluid: &FluidModifier,
    access: SessionAccess<'_, '_>,
    spec: &FluidDomainSpec,
    type_selection: FluidTypeSelection,
) -> Result<FluidDomainSettings> {
    let settings = acquire_domain_settings(runner, fluid, access, type_selection)?;
    apply_domain_settings(runner, &settings, access, spec)?;
    Ok(settings)
}

/// Acquires `FluidFlowSettings` for `fluid` after optional role selection.
fn acquire_flow_settings(
    runner: &mut RollbackRunner<'_>,
    fluid: &FluidModifier,
    access: SessionAccess<'_, '_>,
    type_selection: FluidTypeSelection,
) -> Result<FluidFlowSettings> {
    ensure_fluid_type(
        runner,
        fluid,
        access,
        type_selection,
        FluidModifier_fluid_type::Flow,
    )?;
    runner.non_restorable_step(|| {
        fluid
            .flow_settings(access.checked_python()?)?
            .ok_or_else(|| {
                BlError::ValueError(
                    "Fluid modifier has no flow settings after switching to FLOW".to_owned(),
                )
            })
    })
}

/// Applies all flow spec properties sequentially on `settings`.
fn apply_flow_settings(
    runner: &mut RollbackRunner<'_>,
    settings: &FluidFlowSettings,
    access: SessionAccess<'_, '_>,
    spec: &FluidFlowSpec,
) -> Result<()> {
    run_fluid_step(runner, access, |py| {
        settings.set_flow_type(py, &spec.flow_type)
    })?;
    run_fluid_step(runner, access, |py| {
        settings.set_flow_behavior(py, &spec.flow_behavior)
    })?;
    run_fluid_step(runner, access, |py| {
        settings.set_use_inflow(py, spec.use_inflow)
    })?;
    run_fluid_step(runner, access, |py| {
        settings.set_surface_distance(py, spec.surface_distance)
    })?;
    run_fluid_step(runner, access, |py| {
        settings.set_subframes(py, spec.subframes)
    })?;
    Ok(())
}

fn configure_flow(
    runner: &mut RollbackRunner<'_>,
    fluid: &FluidModifier,
    access: SessionAccess<'_, '_>,
    spec: &FluidFlowSpec,
    type_selection: FluidTypeSelection,
) -> Result<FluidFlowSettings> {
    let settings = acquire_flow_settings(runner, fluid, access, type_selection)?;
    apply_flow_settings(runner, &settings, access, spec)?;
    Ok(settings)
}

/// Acquires `FluidEffectorSettings` for `fluid` after optional role selection.
fn acquire_effector_settings(
    runner: &mut RollbackRunner<'_>,
    fluid: &FluidModifier,
    access: SessionAccess<'_, '_>,
    type_selection: FluidTypeSelection,
) -> Result<FluidEffectorSettings> {
    ensure_fluid_type(
        runner,
        fluid,
        access,
        type_selection,
        FluidModifier_fluid_type::Effector,
    )?;
    runner.non_restorable_step(|| {
        fluid
            .effector_settings(access.checked_python()?)?
            .ok_or_else(|| {
                BlError::ValueError(
                    "Fluid modifier has no effector settings after switching to EFFECTOR"
                        .to_owned(),
                )
            })
    })
}

/// Applies all effector spec properties sequentially on `settings`.
fn apply_effector_settings(
    runner: &mut RollbackRunner<'_>,
    settings: &FluidEffectorSettings,
    access: SessionAccess<'_, '_>,
    spec: &FluidEffectorSpec,
) -> Result<()> {
    run_fluid_step(runner, access, |py| {
        settings.set_effector_type(py, &spec.effector_type)
    })?;
    run_fluid_step(runner, access, |py| {
        settings.set_surface_distance(py, spec.surface_distance)
    })?;
    run_fluid_step(runner, access, |py| {
        settings.set_use_effector(py, spec.use_effector)
    })?;
    run_fluid_step(runner, access, |py| {
        settings.set_use_plane_init(py, spec.use_plane_init)
    })?;
    Ok(())
}

fn configure_effector(
    runner: &mut RollbackRunner<'_>,
    fluid: &FluidModifier,
    access: SessionAccess<'_, '_>,
    spec: &FluidEffectorSpec,
    type_selection: FluidTypeSelection,
) -> Result<FluidEffectorSettings> {
    let settings = acquire_effector_settings(runner, fluid, access, type_selection)?;
    apply_effector_settings(runner, &settings, access, spec)?;
    Ok(settings)
}

/// Labels and target role for configuring an existing fluid modifier.
struct ExistingFluidRole {
    /// Expected `FluidModifier.fluid_type` for reversible configuration.
    expected_type: FluidModifier_fluid_type,
    /// Transaction label when the modifier already matches `expected_type`.
    existing_operation: &'static str,
    /// Transaction label when transitioning from another fluid role.
    transition_operation: &'static str,
}

/// Configures an existing fluid modifier reversibly if its role matches, or irreversibly after
/// switching `fluid_type`.
fn configure_existing_fluid<T>(
    py: pyo3::Python<'_>,
    access: SessionAccess<'_, '_>,
    fluid: &FluidModifier,
    role: &ExistingFluidRole,
    configure: impl FnOnce(&mut RollbackRunner<'_>, &FluidModifier) -> Result<T>,
) -> Result<T> {
    if fluid.fluid_type(py)? == role.expected_type {
        let snapshot = snapshot_fluid(fluid, access)?;
        let rollback = fluid.clone_ref(py);
        return transactional::configure_existing(
            role.existing_operation,
            move || restore_fluid(&rollback, access, &snapshot),
            |runner| configure(runner, fluid),
        );
    }
    transaction::run(role.transition_operation, |runner| {
        // Changing roles can make Blender discard role-specific settings that this facade
        // does not own. Do not claim those hidden values are restorable.
        runner.irreversible_step(|| {
            fluid
                .set_fluid_type(py, &role.expected_type)
                .map_err(Into::into)
        })?;
        configure(runner, fluid)
    })
}

/// Adds a new `Fluid` modifier on `object` and configures it inside a create-and-configure
/// transaction.
fn create_fluid_modifier<T>(
    object: &Object,
    py: pyo3::Python<'_>,
    access: SessionAccess<'_, '_>,
    operation: &'static str,
    configure: impl FnOnce(&mut RollbackRunner<'_>, &FluidModifier) -> Result<T>,
) -> Result<T> {
    let (_, settings) = transactional::configure_created(
        operation,
        |runner| runner.non_restorable_step(|| object.add_modifier(access, Modifier_type::Fluid)),
        |modifier: &Modifier| modifier.clone_ref(py),
        |modifier| object.remove_modifier(access, &modifier),
        |runner, modifier| {
            let fluid = runner.non_restorable_step(|| modifier.as_fluid(access))?;
            configure(runner, &fluid)
        },
    )?;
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
        return configure_existing_fluid(
            py,
            access,
            &fluid,
            &ExistingFluidRole {
                expected_type: FluidModifier_fluid_type::Domain,
                existing_operation: "configure existing fluid domain",
                transition_operation: "transition fluid modifier to domain",
            },
            |runner, fluid| configure_domain(runner, fluid, access, spec, FluidTypeSelection::Keep),
        );
    }
    create_fluid_modifier(
        object,
        py,
        access,
        "enable fluid domain",
        |runner, fluid| configure_domain(runner, fluid, access, spec, FluidTypeSelection::Set),
    )
}

pub(crate) fn enable_fluid_flow(
    object: &Object,
    access: SessionAccess<'_, '_>,
    spec: &FluidFlowSpec,
) -> Result<FluidFlowSettings> {
    let py = access.checked_python()?;
    validate_flow_spec(spec)?;
    if let Some((_, fluid)) = existing_fluid_modifier(object, access)? {
        return configure_existing_fluid(
            py,
            access,
            &fluid,
            &ExistingFluidRole {
                expected_type: FluidModifier_fluid_type::Flow,
                existing_operation: "configure existing fluid flow",
                transition_operation: "transition fluid modifier to flow",
            },
            |runner, fluid| configure_flow(runner, fluid, access, spec, FluidTypeSelection::Keep),
        );
    }
    create_fluid_modifier(object, py, access, "enable fluid flow", |runner, fluid| {
        configure_flow(runner, fluid, access, spec, FluidTypeSelection::Set)
    })
}

pub(crate) fn enable_fluid_effector(
    object: &Object,
    access: SessionAccess<'_, '_>,
    spec: &FluidEffectorSpec,
) -> Result<FluidEffectorSettings> {
    let py = access.checked_python()?;
    validate_effector_spec(spec)?;
    if let Some((_, fluid)) = existing_fluid_modifier(object, access)? {
        return configure_existing_fluid(
            py,
            access,
            &fluid,
            &ExistingFluidRole {
                expected_type: FluidModifier_fluid_type::Effector,
                existing_operation: "configure existing fluid effector",
                transition_operation: "transition fluid modifier to effector",
            },
            |runner, fluid| {
                configure_effector(runner, fluid, access, spec, FluidTypeSelection::Keep)
            },
        );
    }
    create_fluid_modifier(
        object,
        py,
        access,
        "enable fluid effector",
        |runner, fluid| configure_effector(runner, fluid, access, spec, FluidTypeSelection::Set),
    )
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
mod tests {
    use std::env;
    use std::ffi::{CStr, CString};
    use std::fmt::Debug;

    use super::super::ObjectPhysicsExt;
    use super::*;
    use crate::runtime::BlenderSession;
    use crate::utils::test_child;
    use blr_sys::PyObjectBase;
    use pyo3::prelude::{Bound, Py, PyAny, Python};
    use pyo3::types::PyAnyMethods;

    const CHILD: &str = "BLR_FLUID_NUMERIC_PREFLIGHT_CHILD";
    const TEST_NAME: &str = "types::objects::physics::fluid::tests::invalid_numeric_specs_skip_modifier_access_and_mutation";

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

    /// Python classes used by the generated bindings during fluid modifier operations.
    const FLUID_CLASSES: &CStr = c"
class Modifier:
    type = 'SUBSURF'
    name = 'unrelated'
    def as_pointer(self):
        return id(self)

class Settings:
    def __init__(self, owner, **values):
        self.__dict__.update(owner=owner, **values)
    def __setattr__(self, name, value):
        self.owner.write(self, name, value)

class FluidDomainSettings(Settings): pass
class FluidFlowSettings(Settings): pass
class FluidEffectorSettings(Settings): pass

class FluidModifier(Modifier):
    type = 'FLUID'
    name = 'Fluid'
    def __init__(self, owner, role):
        self.owner = owner
        self.__dict__['fluid_type'] = role
        self.unowned_state = 'original'
        self.settings = {
            'DOMAIN': FluidDomainSettings(owner, domain_type='GAS', resolution_max=16,
                use_adaptive_domain=False, use_noise=False, cache_type='REPLAY', time_scale=0.5),
            'FLOW': FluidFlowSettings(owner, flow_type='SMOKE', flow_behavior='GEOMETRY',
                use_inflow=True, surface_distance=1.5, subframes=0),
            'EFFECTOR': FluidEffectorSettings(owner, effector_type='COLLISION', surface_distance=0.25,
                use_effector=True, use_plane_init=False),
        }
    def __setattr__(self, name, value):
        if name == 'fluid_type':
            previous = self.fluid_type
            try:
                self.owner.write(self, name, value)
            finally:
                if self.fluid_type != previous:
                    self.unowned_state = None
        else:
            object.__setattr__(self, name, value)
    def active_settings(self, role):
        if self.fluid_type == role and not self.owner.missing_settings:
            return self.settings[role]
    domain_settings = property(lambda self: self.active_settings('DOMAIN'))
    flow_settings = property(lambda self: self.active_settings('FLOW'))
    effector_settings = property(lambda self: self.active_settings('EFFECTOR'))

class Object:
    def __init__(self, role, fail_at, restore_fail_at, missing_settings):
        self.session_uid = id(self)
        self.unrelated = Modifier()
        self.modifiers = [self.unrelated]
        self.writes = []
        self.fail_at = fail_at
        self.restore_fail_at = restore_fail_at
        self.missing_settings = missing_settings
        self.adds = 0
        self.removed = []
        self.last_fluid = None
        if role is not None:
            self.last_fluid = FluidModifier(self, role)
            self.modifiers.append(self.last_fluid)
    def write(self, target, name, value):
        self.writes.append(name)
        index = len(self.writes)
        if index == self.restore_fail_at:
            raise RuntimeError('restore ' + name)
        object.__setattr__(target, name, value)
        if index == self.fail_at:
            raise RuntimeError('write ' + name)
    def setting_values(self, role, fields):
        settings = self.last_fluid.settings[role]
        return [str(getattr(settings, field)) for field in fields]

for cls in (Object, Modifier, FluidModifier, FluidDomainSettings, FluidFlowSettings, FluidEffectorSettings):
    setattr(fake_types, cls.__name__, cls)
";

    /// Implements the object override and modifier operators used by the public fluid entry points.
    const FLUID_OPERATORS: &CStr = c"
from contextlib import contextmanager

@contextmanager
def temp_override(object, active_object, selected_objects, selected_editable_objects):
    if object is not active_object or selected_objects != [object] or selected_editable_objects != [object]:
        raise RuntimeError('wrong modifier operator context')
    previous = fake_bpy.context.active_object
    fake_bpy.context.active_object = active_object
    try:
        yield
    finally:
        fake_bpy.context.active_object = previous

def modifier_add(type):
    if type != 'FLUID':
        raise RuntimeError('expected a FLUID modifier')
    owner = fake_bpy.context.active_object
    owner.adds += 1
    owner.last_fluid = FluidModifier(owner, 'NONE')
    owner.modifiers.append(owner.last_fluid)
    return {'FINISHED'}

def modifier_remove(modifier):
    owner = fake_bpy.context.active_object
    target = next(item for item in owner.modifiers if item.name == modifier)
    owner.modifiers.remove(target)
    owner.removed.append(target)
    return {'FINISHED'}

fake_bpy.context = types.SimpleNamespace(temp_override=temp_override, active_object=None)
fake_bpy.ops = types.SimpleNamespace(object=types.SimpleNamespace(
    modifier_add=modifier_add, modifier_remove=modifier_remove))
";

    type EnableFluid = fn(&Object, SessionAccess<'_, '_>) -> Result<Py<PyAny>>;

    /// A role's field order, initial and requested states, and public entry point.
    struct FluidCase {
        role: &'static str,
        settings_attr: &'static str,
        fields: &'static [&'static str],
        original: &'static [&'static str],
        configured: &'static [&'static str],
        create_operation: &'static str,
        existing_operation: &'static str,
        transition_operation: &'static str,
        enable: EnableFluid,
    }

    const FLUID_CASES: [FluidCase; 3] = [
        FluidCase {
            role: "DOMAIN",
            settings_attr: "domain_settings",
            fields: &[
                "domain_type",
                "resolution_max",
                "use_adaptive_domain",
                "use_noise",
                "cache_type",
                "time_scale",
            ],
            original: &["GAS", "16", "False", "False", "REPLAY", "0.5"],
            configured: &["LIQUID", "64", "True", "True", "MODULAR", "2.5"],
            create_operation: "enable fluid domain",
            existing_operation: "configure existing fluid domain",
            transition_operation: "transition fluid modifier to domain",
            enable: |object, access| {
                let spec = FluidDomainSpec::default()
                    .domain_type(FluidDomainSettings_domain_type::Liquid)
                    .resolution_max(64)
                    .use_adaptive_domain(true)
                    .use_noise(true)
                    .cache_type(FluidDomainSettings_cache_type::Modular)
                    .time_scale(2.5);
                object
                    .enable_fluid_domain(access, &spec)
                    .map(FluidDomainSettings::into_py_any)
            },
        },
        FluidCase {
            role: "FLOW",
            settings_attr: "flow_settings",
            fields: &[
                "flow_type",
                "flow_behavior",
                "use_inflow",
                "surface_distance",
                "subframes",
            ],
            original: &["SMOKE", "GEOMETRY", "True", "1.5", "0"],
            configured: &["FIRE", "INFLOW", "False", "2.5", "3"],
            create_operation: "enable fluid flow",
            existing_operation: "configure existing fluid flow",
            transition_operation: "transition fluid modifier to flow",
            enable: |object, access| {
                let spec = FluidFlowSpec::default()
                    .flow_type(FluidFlowSettings_flow_type::Fire)
                    .flow_behavior(FluidFlowSettings_flow_behavior::Inflow)
                    .use_inflow(false)
                    .surface_distance(2.5)
                    .subframes(3);
                object
                    .enable_fluid_flow(access, &spec)
                    .map(FluidFlowSettings::into_py_any)
            },
        },
        FluidCase {
            role: "EFFECTOR",
            settings_attr: "effector_settings",
            fields: &[
                "effector_type",
                "surface_distance",
                "use_effector",
                "use_plane_init",
            ],
            original: &["COLLISION", "0.25", "True", "False"],
            configured: &["GUIDE", "1.25", "False", "True"],
            create_operation: "enable fluid effector",
            existing_operation: "configure existing fluid effector",
            transition_operation: "transition fluid modifier to effector",
            enable: |object, access| {
                let spec = FluidEffectorSpec::default()
                    .effector_type(FluidEffectorSettings_effector_type::Guide)
                    .surface_distance(1.25)
                    .use_effector(false)
                    .use_plane_init(true);
                object
                    .enable_fluid_effector(access, &spec)
                    .map(FluidEffectorSettings::into_py_any)
            },
        },
    ];

    /// Runs one fluid test in a fresh process with an activated fake Python runtime.
    fn with_fake_fluid_session(
        test_name: &str,
        test: impl FnOnce(SessionAccess<'_, '_>) -> Result<()>,
    ) {
        const CHILD: &str = "BLR_FLUID_TRANSACTION_CHILD";
        if env::var_os(CHILD).is_none() {
            let full_name = format!("types::objects::physics::fluid::tests::{test_name}");
            test_child::run_exact_child(&full_name, CHILD, "1");
            return;
        }

        Python::initialize();
        Python::attach(|py| {
            py.run(
                fake_bpy_source(blr_sys::BLENDER_VERSION).as_c_str(),
                None,
                None,
            )?;
            py.run(FLUID_CLASSES, None, None)?;
            py.run(FLUID_OPERATORS, None, None)?;
            BlenderSession::from_attached(py)?.with_python(test)
        })
        .expect("fake fluid session must complete");
    }

    /// Constructs an object with an optional existing role and selected failure points.
    fn fake_fluid_object(
        py: Python<'_>,
        role: Option<&str>,
        fail_at: usize,
        restore_fail_at: usize,
        missing_settings: bool,
    ) -> Result<Object> {
        let object = py.eval(c"Object", None, None)?.call1((
            role,
            fail_at,
            restore_fail_at,
            missing_settings,
        ))?;
        Ok(Object::from_py_any(object)?)
    }

    /// Reads the fake object's ordered setter attempts.
    fn fluid_writes(object: &Bound<'_, PyAny>) -> Result<Vec<String>> {
        Ok(object.getattr("writes")?.extract()?)
    }

    /// Reads the owned values in fixture order, even after a modifier is removed.
    fn fluid_values(object: &Bound<'_, PyAny>, case: &FluidCase) -> Result<Vec<String>> {
        Ok(object
            .call_method1("setting_values", (case.role, case.fields.to_vec()))?
            .extract()?)
    }

    /// Checks operator counts, the unrelated stack entry, and the exact fluid modifier identity.
    fn assert_fluid_stack(
        object: &Bound<'_, PyAny>,
        retained: bool,
        adds: usize,
        removes: usize,
    ) -> Result<()> {
        let modifiers = object.getattr("modifiers")?;
        let removal_log = object.getattr("removed")?;
        assert_eq!(object.getattr("adds")?.extract::<usize>()?, adds);
        assert_eq!(removal_log.len()?, removes);
        assert_eq!(modifiers.len()?, 1 + usize::from(retained));
        assert!(
            modifiers.get_item(0)?.is(&object.getattr("unrelated")?),
            "the unrelated modifier must remain first"
        );
        if retained {
            assert!(
                modifiers.get_item(1)?.is(&object.getattr("last_fluid")?),
                "the retained fluid modifier must have the original identity"
            );
        }
        if removes != 0 {
            assert!(
                removal_log.get_item(0)?.is(&object.getattr("last_fluid")?),
                "rollback must remove exactly the created fluid modifier"
            );
        }
        Ok(())
    }

    /// Extracts the primary error while proving the operation and number of completed steps.
    fn assert_fluid_partial<'a>(error: &'a BlError, operation: &str, steps: usize) -> &'a BlError {
        let BlError::PartialMutation {
            operation: actual_operation,
            completed_steps,
            source,
        } = error
        else {
            panic!("expected partial mutation for {operation}, got {error:?}");
        };
        assert_eq!(*actual_operation, operation);
        assert_eq!(*completed_steps, steps, "{operation}: {error:?}");
        source
    }

    /// Checks the exact Python error injected by the failed setter.
    fn assert_fluid_write_error(error: &BlError, phase: &str, field: &str) {
        let expected = format!("RuntimeError: {phase} {field}");
        assert!(
            matches!(error, BlError::PyError(error) if error.to_string() == expected),
            "expected {expected}, got {error:?}"
        );
    }

    #[test]
    fn fluid_roles_create_and_reuse_existing_modifier() {
        with_fake_fluid_session("fluid_roles_create_and_reuse_existing_modifier", |access| {
            let py = access.checked_python()?;
            for case in &FLUID_CASES {
                for initial_role in [None, Some(case.role)] {
                    let object = fake_fluid_object(py, initial_role, 0, 0, false)?;
                    let fake = object.bind(py);
                    let mut expected_writes = Vec::new();
                    if initial_role.is_none() {
                        expected_writes.push("fluid_type");
                    } else {
                        assert_eq!(fluid_values(fake, case)?, case.original, "{}", case.role);
                    }
                    expected_writes.extend_from_slice(case.fields);
                    let returned = (case.enable)(&object, access)?;
                    let fluid = fake.getattr("last_fluid")?;
                    assert!(
                        returned.bind(py).is(&fluid.getattr(case.settings_attr)?),
                        "{} must return the settings on the retained modifier",
                        case.role
                    );
                    assert_eq!(fluid.getattr("fluid_type")?.extract::<String>()?, case.role);
                    assert_eq!(fluid_values(fake, case)?, case.configured, "{}", case.role);
                    assert_eq!(fluid_writes(fake)?, expected_writes, "{}", case.role);
                    assert_fluid_stack(fake, true, usize::from(initial_role.is_none()), 0)?;
                }
            }
            Ok(())
        });
    }

    #[test]
    fn fluid_creation_removes_exact_modifier_after_each_failed_write() {
        with_fake_fluid_session(
            "fluid_creation_removes_exact_modifier_after_each_failed_write",
            |access| {
                let py = access.checked_python()?;
                for case in &FLUID_CASES {
                    let mut writes = vec!["fluid_type"];
                    writes.extend_from_slice(case.fields);
                    for (index, field) in writes.iter().enumerate() {
                        let object = fake_fluid_object(py, None, index + 1, 0, false)?;
                        let fake = object.bind(py);
                        let error =
                            (case.enable)(&object, access).expect_err("setter failure must escape");
                        // Before a settings setter, the runner has also acquired the settings.
                        let completed_steps = index + 2 + usize::from(index > 0);
                        let source =
                            assert_fluid_partial(&error, case.create_operation, completed_steps);
                        assert_fluid_write_error(source, "write", field);
                        assert_eq!(
                            fluid_writes(fake)?,
                            &writes[..=index],
                            "{}: {field}",
                            case.role
                        );
                        assert_fluid_stack(fake, false, 1, 1)?;
                    }
                }
                Ok(())
            },
        );
    }

    #[test]
    fn existing_fluid_restores_snapshot_after_each_failed_write() {
        with_fake_fluid_session(
            "existing_fluid_restores_snapshot_after_each_failed_write",
            |access| {
                let py = access.checked_python()?;
                for case in &FLUID_CASES {
                    for (index, field) in case.fields.iter().enumerate() {
                        let object = fake_fluid_object(py, Some(case.role), index + 1, 0, false)?;
                        let fake = object.bind(py);
                        let error =
                            (case.enable)(&object, access).expect_err("setter failure must escape");
                        let source =
                            assert_fluid_partial(&error, case.existing_operation, index + 1);
                        assert_fluid_write_error(source, "write", field);
                        let mut writes = case.fields[..=index].to_vec();
                        writes.push("fluid_type");
                        writes.extend_from_slice(case.fields);
                        assert_eq!(fluid_writes(fake)?, writes, "{}: {field}", case.role);
                        assert_eq!(
                            fluid_values(fake, case)?,
                            case.original,
                            "{}: {field}",
                            case.role
                        );
                        assert_eq!(
                            fake.getattr("last_fluid")?
                                .getattr("fluid_type")?
                                .extract::<String>()?,
                            case.role
                        );
                        assert_fluid_stack(fake, true, 0, 0)?;
                    }
                }
                Ok(())
            },
        );
    }

    #[test]
    fn fluid_restore_failures_pair_errors_and_leave_observable_partial_state() {
        with_fake_fluid_session(
            "fluid_restore_failures_pair_errors_and_leave_observable_partial_state",
            |access| {
                let py = access.checked_python()?;
                for case in &FLUID_CASES {
                    let fail_at = case.fields.len();
                    let primary_field = case.fields[fail_at - 1];
                    let mut restore_writes = vec!["fluid_type"];
                    restore_writes.extend_from_slice(case.fields);
                    for (index, field) in restore_writes.iter().enumerate() {
                        let object = fake_fluid_object(
                            py,
                            Some(case.role),
                            fail_at,
                            fail_at + index + 1,
                            false,
                        )?;
                        let fake = object.bind(py);
                        let error = (case.enable)(&object, access)
                            .expect_err("write and restore failures must escape");
                        let BlError::PrimaryAndCleanup { primary, cleanup } = &error else {
                            panic!(
                                "{}: {field} must report both errors, got {error:?}",
                                case.role
                            );
                        };
                        let source =
                            assert_fluid_partial(primary, case.existing_operation, fail_at);
                        assert_fluid_write_error(source, "write", primary_field);
                        assert_fluid_write_error(cleanup, "restore", field);

                        let mut expected_writes = case.fields.to_vec();
                        let expected_values = if let Some(field_index) = index.checked_sub(1) {
                            expected_writes.extend_from_slice(&restore_writes);
                            let mut values = case.original.to_vec();
                            values[field_index] = case.configured[field_index];
                            values
                        } else {
                            expected_writes.push("fluid_type");
                            case.configured.to_vec()
                        };
                        assert_eq!(
                            fluid_values(fake, case)?,
                            expected_values,
                            "{}: {field}",
                            case.role
                        );
                        assert_eq!(
                            fluid_writes(fake)?,
                            expected_writes,
                            "{}: {field}",
                            case.role
                        );
                        assert_eq!(
                            fake.getattr("last_fluid")?
                                .getattr("fluid_type")?
                                .extract::<String>()?,
                            case.role
                        );
                        assert_fluid_stack(fake, true, 0, 0)?;
                    }
                }
                Ok(())
            },
        );
    }

    #[test]
    fn fluid_role_transition_failure_leaves_new_role_and_partial_settings() {
        with_fake_fluid_session(
            "fluid_role_transition_failure_leaves_new_role_and_partial_settings",
            |access| {
                let py = access.checked_python()?;
                for case in &FLUID_CASES {
                    let previous_role = if case.role == "DOMAIN" {
                        "FLOW"
                    } else {
                        "DOMAIN"
                    };
                    for (fail_at, configured_fields, steps) in [(1, 0, 0), (3, 2, 3)] {
                        let object = fake_fluid_object(py, Some(previous_role), fail_at, 0, false)?;
                        let fake = object.bind(py);
                        let error = (case.enable)(&object, access)
                            .expect_err("transition failure must escape");
                        let source = assert_fluid_partial(&error, case.transition_operation, steps);
                        let mut writes = vec!["fluid_type"];
                        writes.extend_from_slice(&case.fields[..configured_fields]);
                        assert_fluid_write_error(source, "write", writes[fail_at - 1]);
                        let mut values = case.original.to_vec();
                        values[..configured_fields]
                            .copy_from_slice(&case.configured[..configured_fields]);
                        let fluid = fake.getattr("last_fluid")?;
                        assert_eq!(fluid.getattr("fluid_type")?.extract::<String>()?, case.role);
                        assert!(
                            fluid.getattr("unowned_state")?.is_none(),
                            "{} transition discards the old role's unowned state",
                            case.role
                        );
                        assert_eq!(fluid_values(fake, case)?, values, "{}", case.role);
                        assert_eq!(fluid_writes(fake)?, writes, "{}", case.role);
                        assert_fluid_stack(fake, true, 0, 0)?;
                    }
                }
                Ok(())
            },
        );
    }

    #[test]
    fn fluid_missing_settings_abort_before_writes_or_remove_new_modifier() {
        with_fake_fluid_session(
            "fluid_missing_settings_abort_before_writes_or_remove_new_modifier",
            |access| {
                let py = access.checked_python()?;
                for case in &FLUID_CASES {
                    let object = fake_fluid_object(py, Some(case.role), 0, 0, true)?;
                    let fake = object.bind(py);
                    let error = (case.enable)(&object, access)
                        .expect_err("a same-role snapshot must require settings");
                    let expected = format!("{} fluid modifier has no settings", case.role);
                    assert!(
                        matches!(&error, BlError::ValueError(message) if *message == expected),
                        "expected {expected}, got {error:?}"
                    );
                    assert!(
                        fluid_writes(fake)?.is_empty(),
                        "{} snapshot failure must precede writes",
                        case.role
                    );
                    assert_eq!(fluid_values(fake, case)?, case.original, "{}", case.role);
                    assert_fluid_stack(fake, true, 0, 0)?;

                    let object = fake_fluid_object(py, None, 0, 0, true)?;
                    let fake = object.bind(py);
                    let error = (case.enable)(&object, access)
                        .expect_err("newly selected role must expose settings");
                    let source = assert_fluid_partial(&error, case.create_operation, 3);
                    let expected = format!(
                        "Fluid modifier has no {} settings after switching to {}",
                        case.role.to_ascii_lowercase(),
                        case.role
                    );
                    assert!(
                        matches!(source, BlError::ValueError(message) if *message == expected),
                        "expected {expected}, got {source:?}"
                    );
                    assert_eq!(fluid_writes(fake)?, ["fluid_type"], "{}", case.role);
                    assert_fluid_stack(fake, false, 1, 1)?;
                }
                Ok(())
            },
        );
    }
}
