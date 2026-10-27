//! Particle-system ergonomics. Systems are added by operator (`object.particle_system_add`);
//! their `ParticleSettings` are configured from a spec.
use std::collections::BTreeSet;

use blr_sys::bpy::types::{
    Object, ObjectMethods, ParticleSettings, ParticleSettings_emit_from,
    ParticleSettings_physics_type, ParticleSettings_render_type, ParticleSettings_type,
    ParticleSettingsMethods, ParticleSystem, ParticleSystemMethods,
};
use blr_sys::{PyCollection, PyObjectBase};
use pyo3::types::{PyAnyMethods, PyDict};
use pyo3::{Python, intern};

use super::numeric;
use crate::bpy;
use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::types::temp_override::TempOverride;
use crate::utils::python_helpers;
use crate::utils::transaction::{self, RollbackRunner};

type ParticlePointers = BTreeSet<usize>;

fn particle_pointers(object: &Object, py: Python<'_>) -> Result<ParticlePointers> {
    object
        .particle_systems(py)?
        .iter(py)?
        .into_iter()
        .map(|system| python_helpers::rna_pointer(system.bind(py).as_any()))
        .collect()
}

fn particle_system_for_pointer(
    object: &Object,
    py: Python<'_>,
    pointer: usize,
) -> Result<Option<(usize, ParticleSystem)>> {
    for (index, system) in object
        .particle_systems(py)?
        .iter(py)?
        .into_iter()
        .enumerate()
    {
        if python_helpers::rna_pointer(system.bind(py).as_any())? == pointer {
            return Ok(Some((index, system)));
        }
    }
    Ok(None)
}

fn particle_active_index(systems: &PyCollection<ParticleSystem>, py: Python<'_>) -> Result<i64> {
    Ok(systems
        .bind(py)
        .getattr(intern!(py, "active_index"))?
        .extract()?)
}

fn restore_particle_active_index(
    systems: &PyCollection<ParticleSystem>,
    access: SessionAccess<'_, '_>,
    expected: i64,
) -> Result<()> {
    let py = access.checked_python()?;
    systems
        .bind(py)
        .setattr(intern!(py, "active_index"), expected)?;
    let actual = particle_active_index(systems, access.checked_python()?)?;
    if actual != expected {
        return Err(BlError::ValueError(format!(
            "particle active_index restore did not stick: expected {expected}, got {actual}"
        )));
    }
    Ok(())
}

fn validate_particle_active_index(
    systems: &PyCollection<ParticleSystem>,
    py: Python<'_>,
    pointers: &ParticlePointers,
) -> Result<()> {
    let active_index = particle_active_index(systems, py)?;
    let valid = if pointers.is_empty() {
        // Blender 5.2 keeps this selector at zero after the last system is removed.
        active_index == 0
    } else {
        usize::try_from(active_index).is_ok_and(|index| index < pointers.len())
    };
    if valid {
        Ok(())
    } else {
        Err(BlError::ValueError(format!(
            "particle-system removal left an invalid active_index {active_index} for {} system(s)",
            pointers.len()
        )))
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

/// Particle operators run under a temporary override.  An exit failure after a successful
/// dispatch remains a structural mutation outcome and must not be returned as an ordinary error.
fn finish_with_mutation_cleanup(
    operation: &'static str,
    completed_steps: usize,
    primary: transaction::DispatchOutcome<()>,
    cleanup: Result<()>,
) -> transaction::DispatchOutcome<()> {
    match primary {
        transaction::DispatchOutcome::Blocked(primary) => match cleanup {
            Ok(()) => transaction::DispatchOutcome::Blocked(primary),
            Err(cleanup) => {
                tracing::warn!(
                    primary_category = primary.tracing_category(),
                    cleanup_category = cleanup.tracing_category(),
                    "cleanup failed after primary operation failed; preserving both errors",
                );
                transaction::DispatchOutcome::Blocked(with_secondary(primary, cleanup))
            }
        },
        transaction::DispatchOutcome::Attempted(Ok(())) => match cleanup {
            Ok(()) => transaction::DispatchOutcome::Attempted(Ok(())),
            Err(cleanup) => transaction::DispatchOutcome::Attempted(Err(partial(
                operation,
                completed_steps,
                cleanup,
            ))),
        },
        transaction::DispatchOutcome::Attempted(Err(primary)) => {
            transaction::DispatchOutcome::Attempted(python_helpers::finish_with_cleanup(
                Err(primary),
                cleanup,
            ))
        }
    }
}

fn finish_transaction_with_mutation_cleanup(
    operation: &'static str,
    completed_steps: usize,
    primary: Result<()>,
    cleanup: Result<()>,
) -> Result<()> {
    match primary {
        Ok(()) => match cleanup {
            Ok(()) => Ok(()),
            Err(cleanup) => Err(partial(operation, completed_steps, cleanup)),
        },
        Err(primary) => python_helpers::finish_with_cleanup(Err(primary), cleanup),
    }
}

fn remove_particle_system_exact(
    object: &Object,
    access: SessionAccess<'_, '_>,
    expected: usize,
) -> Result<()> {
    let py = access.checked_python()?;
    let Some((_, system)) = particle_system_for_pointer(object, py, expected)? else {
        // The uncertain operator may already have removed this exact system. Never use its name or
        // an index from a changed collection to target a different owner.
        return Ok(());
    };
    remove_particle_system(object, access, &system)
}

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
    /// Checks that numeric values fit Blender's float and integer property representations.
    /// Blender may still clamp values to property-specific hard ranges.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `count` does not fit a signed 32-bit integer, or if
    /// `frame_start`, `frame_end`, `lifetime` or `hair_length` is not finite or not representable
    /// as a Blender float.
    pub fn validate(&self) -> Result<()> {
        numeric::validate_i32("count", self.count)?;
        for (name, value) in [
            ("frame_start", self.frame_start),
            ("frame_end", self.frame_end),
            ("lifetime", self.lifetime),
            ("hair_length", self.hair_length),
        ] {
            numeric::validate_f32(name, value)?;
        }
        Ok(())
    }

    /// Emitter or Hair particle type.
    #[must_use]
    pub fn kind(mut self, v: ParticleSettings_type) -> Self {
        self.kind = v;
        self
    }

    /// Emitted particle count.
    #[must_use]
    pub fn count(mut self, v: i64) -> Self {
        self.count = v;
        self
    }

    /// First emission frame.
    #[must_use]
    pub fn frame_start(mut self, v: f64) -> Self {
        self.frame_start = v;
        self
    }

    /// Last emission frame.
    #[must_use]
    pub fn frame_end(mut self, v: f64) -> Self {
        self.frame_end = v;
        self
    }

    /// Particle lifetime (frames).
    #[must_use]
    pub fn lifetime(mut self, v: f64) -> Self {
        self.lifetime = v;
        self
    }

    /// Emission source.
    #[must_use]
    pub fn emit_from(mut self, v: ParticleSettings_emit_from) -> Self {
        self.emit_from = v;
        self
    }

    /// Physics model.
    #[must_use]
    pub fn physics_type(mut self, v: ParticleSettings_physics_type) -> Self {
        self.physics_type = v;
        self
    }

    /// Hair length (Hair type).
    #[must_use]
    pub fn hair_length(mut self, v: f64) -> Self {
        self.hair_length = v;
        self
    }

    /// Render representation.
    #[must_use]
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
    runner.non_restorable_step(|| {
        settings
            .set_type(access.checked_python()?, &spec.kind)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        settings
            .set_count(access.checked_python()?, spec.count)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        settings
            .set_frame_start(access.checked_python()?, spec.frame_start)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        settings
            .set_frame_end(access.checked_python()?, spec.frame_end)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        settings
            .set_lifetime(access.checked_python()?, spec.lifetime)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        settings
            .set_emit_from(access.checked_python()?, &spec.emit_from)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        settings
            .set_physics_type(access.checked_python()?, &spec.physics_type)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        settings
            .set_hair_length(access.checked_python()?, spec.hair_length)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        settings
            .set_render_type(access.checked_python()?, &spec.render_type)
            .map_err(Into::into)
    })?;
    Ok(())
}

fn particle_operator(
    object: &Object,
    access: SessionAccess<'_, '_>,
    operator: &str,
) -> transaction::DispatchOutcome<()> {
    let py = match access.checked_python() {
        Ok(py) => py,
        Err(error) => return transaction::DispatchOutcome::Blocked(error),
    };
    let overrides = match python_helpers::single_object_override(py, object.bind(py).as_any()) {
        Ok(overrides) => overrides,
        Err(error) => return transaction::DispatchOutcome::Blocked(error),
    };
    let mut guard = match TempOverride::new(access, &overrides) {
        Ok(guard) => guard,
        Err(error) => return transaction::DispatchOutcome::Blocked(error),
    };
    let primary = match access.checked_python() {
        Ok(py) => crate::types::objects::mesh_geometry::fenced_outcome(|| {
            bpy::ops_call(py, "object", operator, &PyDict::new(py)).map(|_| ())
        }),
        Err(error) => transaction::DispatchOutcome::Blocked(error),
    };
    finish_with_mutation_cleanup("particle operator", 1, primary, guard.close(access))
}

#[expect(
    clippy::too_many_lines,
    reason = "one transaction proves the added system, restores active_index and configures it"
)]
pub(crate) fn add_particle_system(
    object: &Object,
    access: SessionAccess<'_, '_>,
    name: &str,
    spec: &ParticleSpec,
) -> Result<ParticleSystem> {
    spec.validate()?;
    let py = access.checked_python()?;
    transaction::run("add particle system", |runner| {
        let systems = object.particle_systems(py)?;
        let before = particle_pointers(object, py)?;
        let previous_active_index = particle_active_index(&systems, py)?;
        // The add operator changes the collection's active index before the typed system handle is
        // resolved. Restore that caller-owned state if any later handoff/configuration step fails.
        let rollback_systems = systems.clone_ref(py);
        runner.register_rollback(move || {
            restore_particle_active_index(&rollback_systems, access, previous_active_index)
        });

        let operator = particle_operator(object, access, "particle_system_add");
        let operator_result = match operator {
            transaction::DispatchOutcome::Blocked(error) => return Err(error),
            transaction::DispatchOutcome::Attempted(operator_result) => operator_result,
        };
        let after = access
            .checked_python()
            .and_then(|py| particle_pointers(object, py));
        let after = match (operator_result, after) {
            (Err(source), Err(probe)) => {
                return Err(partial(
                    "add particle system",
                    0,
                    with_secondary(source, probe),
                ));
            }
            (Err(source), Ok(after)) => {
                let added = after.difference(&before).copied().collect::<Vec<_>>();
                let removed = before.difference(&after).copied().collect::<Vec<_>>();
                if added.is_empty() && removed.is_empty() {
                    // Dispatch may have changed state not represented by the collection pointer
                    // set, so do not turn an operator error into an ordinary error.
                    return Err(partial("add particle system", 0, source));
                }
                if added.len() == 1 && removed.is_empty() {
                    let pointer = added[0];
                    match access
                        .checked_python()
                        .and_then(|py| particle_system_for_pointer(object, py, pointer))
                    {
                        Ok(Some(_)) => {}
                        Ok(None) => {
                            return Err(partial(
                                "add particle system",
                                0,
                                with_secondary(
                                    source,
                                    BlError::ValueError(
                                        "new particle system disappeared during post-failure probe"
                                            .to_owned(),
                                    ),
                                ),
                            ));
                        }
                        Err(probe) => {
                            return Err(partial(
                                "add particle system",
                                0,
                                with_secondary(source, probe),
                            ));
                        }
                    }
                    let cleanup = remove_particle_system_exact(object, access, pointer);
                    let source = partial("add particle system", 0, source);
                    return match cleanup {
                        Ok(()) => Err(source),
                        Err(cleanup) => Err(with_secondary(source, cleanup)),
                    };
                }
                // A mixed or multi-value delta cannot prove ownership of any one system. Leave all
                // identities untouched and return explicit structural evidence.
                return Err(partial("add particle system", 0, source));
            }
            (Ok(()), Err(probe)) => {
                return Err(partial("add particle system", 0, probe));
            }
            (Ok(()), Ok(after)) => after,
        };

        let added = after.difference(&before).copied().collect::<Vec<_>>();
        let removed = before.difference(&after).copied().collect::<Vec<_>>();
        if added.len() != 1 || !removed.is_empty() {
            return Err(partial(
                "add particle system",
                0,
                BlError::ValueError(format!(
                    "particle_system_add did not create exactly one system: before {before:?}, after {after:?}"
                )),
            ));
        }
        let pointer = added[0];
        let (_, system) = match access
            .checked_python()
            .and_then(|py| particle_system_for_pointer(object, py, pointer))
        {
            Ok(Some(system)) => system,
            Ok(None) => {
                let source = partial(
                    "add particle system",
                    0,
                    BlError::ValueError(
                        "particle_system_add did not retain its new system".to_owned(),
                    ),
                );
                let cleanup = remove_particle_system_exact(object, access, pointer);
                return match cleanup {
                    Ok(()) => Err(source),
                    Err(cleanup) => Err(with_secondary(source, cleanup)),
                };
            }
            Err(probe) => {
                let source = partial("add particle system", 0, probe);
                let cleanup = remove_particle_system_exact(object, access, pointer);
                return match cleanup {
                    Ok(()) => Err(source),
                    Err(cleanup) => Err(with_secondary(source, cleanup)),
                };
            }
        };
        runner.register_rollback(move || remove_particle_system_exact(object, access, pointer));
        runner.non_restorable_step(|| {
            system
                .set_name(access.checked_python()?, name)
                .map_err(Into::into)
        })?;
        let settings =
            runner.non_restorable_step(|| Ok(system.settings(access.checked_python()?)?))?;
        apply_particle_settings(runner, &settings, access, spec)?;
        Ok(system)
    })
}

pub(crate) fn particle_system(
    object: &Object,
    access: SessionAccess<'_, '_>,
    name: &str,
) -> Result<Option<ParticleSystem>> {
    let py = access.checked_python()?;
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
    let py = access.checked_python()?;
    // Find the active-index position only after proving that both the exact system and its
    // settings are members of this object's particle-system collection. Names are local labels,
    // and an index found without the identity checks could target a same-named foreign system.
    let requested_system = python_helpers::rna_pointer(system.bind(py).as_any())?;
    let requested_settings = system.settings(py)?;
    let requested_settings = python_helpers::rna_pointer(requested_settings.bind(py).as_any())?;
    let systems = object.particle_systems(py)?;
    let mut before = ParticlePointers::new();
    let mut matched = None;
    for (i, candidate) in systems.iter(py)?.into_iter().enumerate() {
        let pointer = python_helpers::rna_pointer(candidate.bind(py).as_any())?;
        before.insert(pointer);
        if pointer == requested_system && matched.is_none() {
            matched = Some((i, candidate));
        }
    }
    if let Some((_, candidate)) = &matched {
        let candidate_settings = candidate.settings(py)?;
        if python_helpers::rna_pointer(candidate_settings.bind(py).as_any())? != requested_settings
        {
            return Err(BlError::ValueError(
                "particle system settings do not belong to the requested system".to_owned(),
            ));
        }
    }
    let (index, _) = matched.ok_or_else(|| {
        BlError::ValueError("particle system does not belong to this object".to_owned())
    })?;
    let mut expected_after = before;
    expected_after.remove(&requested_system);
    let index = i64::try_from(index).map_err(|_| {
        BlError::ValueError("particle system index does not fit Blender's integer range".to_owned())
    })?;
    let bound = object.bind(py);
    let overrides = python_helpers::single_object_override(py, bound.as_any())?;
    let mut guard = TempOverride::new(access, &overrides)?;
    let primary = transaction::run("remove particle system", |runner| {
        let py = access.checked_python()?;
        let systems = object.particle_systems(py)?;
        let previous_active_index = particle_active_index(&systems, access.checked_python()?)?;
        let rollback_systems = systems.clone_ref(py);
        // `active_index` is a caller-owned selector. Restore it whenever selecting/removing the
        // requested system fails; successful removal intentionally keeps Blender's resulting index.
        runner.register_rollback(move || {
            restore_particle_active_index(&rollback_systems, access, previous_active_index)
        });
        runner.non_restorable_step(|| {
            let py = access.checked_python()?;
            systems.bind(py).setattr(intern!(py, "active_index"), index)?;
            let actual = particle_active_index(&systems, access.checked_python()?)?;
            if actual != index {
                return Err(BlError::ValueError(format!(
                    "particle active_index did not select the requested system: expected {index}, got {actual}"
                )));
            }
            Ok(())
        })?;

        let operator = match access.checked_python() {
            Ok(py) => crate::types::objects::mesh_geometry::fenced_outcome(|| {
                bpy::ops_call(py, "object", "particle_system_remove", &PyDict::new(py)).map(|_| ())
            }),
            Err(error) => transaction::DispatchOutcome::Blocked(error),
        };
        runner.non_restorable_dispatch(|| operator.map_attempted(|operator| {
            let after = access.checked_python().and_then(|py| particle_pointers(object, py));
            match (operator, after) {
            (Err(source), Err(probe)) => Err(with_secondary(source, probe)),
            // There is no inverse for a particle-system removal. Keep the attempted operation
            // structural even when the pointer set happens to be unchanged.
            (Err(source), Ok(_)) => Err(source),
            (Ok(()), Err(probe)) => Err(probe),
            (Ok(()), Ok(after)) => {
                if after == expected_after {
                    validate_particle_active_index(&systems, access.checked_python()?, &after)
                } else {
                    Err(BlError::ValueError(format!(
                        "particle-system removal changed an unexpected RNA identity: expected {expected_after:?}, got {after:?}"
                    )))
                }
            }
            }
        }))?;
        Ok(())
    });
    finish_transaction_with_mutation_cleanup(
        "remove particle system",
        2,
        primary,
        guard.close(access),
    )
}
