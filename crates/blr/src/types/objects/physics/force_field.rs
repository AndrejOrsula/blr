//! Force-field ergonomics over the generated `FieldSettings`.
use std::collections::{BTreeSet, HashMap};
use std::sync::{Mutex, MutexGuard, OnceLock};

use blr_sys::bpy::types::{
    FieldSettings, FieldSettings_shape, FieldSettings_type, FieldSettingsMethods, IDMethods,
    Modifier, Modifier_type, ModifierMethods, Object, Object_empty_display_type, ObjectMethods,
    Texture,
};
use blr_sys::{PyObjectBase, PyTypeMarker};
use pyo3::Python;
use pyo3::types::PyDict;

use crate::bpy;
use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::types::objects::object::ObjectExt;
use crate::types::temp_override::TempOverride;
use crate::utils::python_helpers;
use crate::utils::transaction::{self, RollbackRunner};

use super::{numeric, transactional};
use crate::runtime;
use crate::runtime::invalidation;
use crate::runtime::invalidation::DocumentCache;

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
    /// Checks that numeric values can be passed to Blender's float and integer properties.
    ///
    /// This rejects non-finite/overflowing floats and seeds outside Blender's signed 32-bit
    /// integer range. Blender may still clamp values to property-specific hard ranges.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `kind` is `FieldSettings_type::None`, if `strength`,
    /// `flow`, `noise`, `distance_max` or `falloff_power` is non-finite or overflows `f32`, or if
    /// `seed` does not fit in `i32`.
    pub fn validate(&self) -> Result<()> {
        if matches!(self.kind, FieldSettings_type::None) {
            return Err(BlError::ValueError(
                "ForceFieldSpec::kind(None) is not an enabling operation; use clear_force_field"
                    .to_owned(),
            ));
        }
        for (name, value) in [
            ("strength", self.strength),
            ("flow", self.flow),
            ("noise", self.noise),
            ("distance_max", self.distance_max),
            ("falloff_power", self.falloff_power),
        ] {
            numeric::validate_f32(name, value)?;
        }
        numeric::validate_i32("seed", self.seed)
    }

    /// Field type (Force, Wind, Vortex, …).
    #[must_use]
    pub fn kind(mut self, kind: FieldSettings_type) -> Self {
        self.kind = kind;
        self
    }

    /// Field strength.
    #[must_use]
    pub fn strength(mut self, strength: f64) -> Self {
        self.strength = strength;
        self
    }

    /// Convergence toward the field's flow (for wind/vortex).
    #[must_use]
    pub fn flow(mut self, flow: f64) -> Self {
        self.flow = flow;
        self
    }

    /// Noise amount.
    #[must_use]
    pub fn noise(mut self, noise: f64) -> Self {
        self.noise = noise;
        self
    }

    /// Noise seed.
    #[must_use]
    pub fn seed(mut self, seed: i64) -> Self {
        self.seed = seed;
        self
    }

    /// Sets whether the maximum-distance cutoff is active without changing its stored distance.
    ///
    /// [`distance_max`](Self::distance_max) enables the cutoff, so the last of these calls sets
    /// the final flag. A disabled cutoff retains its configured distance:
    ///
    /// ```ignore
    /// let spec = ForceFieldSpec::default()
    ///     .distance_max(12.0)
    ///     .use_max_distance(false);
    /// assert_eq!(spec.distance_max, 12.0);
    /// assert!(!spec.use_max_distance);
    /// ```
    #[must_use]
    pub fn use_max_distance(mut self, on: bool) -> Self {
        self.use_max_distance = on;
        self
    }

    /// Enables the maximum-distance cutoff and sets it.
    #[must_use]
    pub fn distance_max(mut self, distance: f64) -> Self {
        self.use_max_distance = true;
        self.distance_max = distance;
        self
    }

    /// Falloff power with distance.
    #[must_use]
    pub fn falloff_power(mut self, power: f64) -> Self {
        self.falloff_power = power;
        self
    }

    /// Field shape.
    #[must_use]
    pub fn shape(mut self, shape: FieldSettings_shape) -> Self {
        self.shape = shape;
        self
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct SurfaceModifierOwnerKey {
    document_epoch: u64,
    object_session_uid: i64,
}

/// The name the facade gives a Surface modifier it creates, so ownership never depends on
/// Blender's default name "Surface".
const OWNED_SURFACE_MODIFIER_NAME: &str = "Surface (blr)";

/// The Surface modifier a facade write created, by address and name. Blender can reuse a freed
/// modifier's address, and a user's replacement created under Blender's default name "Surface"
/// matched both while the facade kept that default, so the facade renames the modifier it
/// creates to [`OWNED_SURFACE_MODIFIER_NAME`]. Blender exposes no other per-modifier mark:
/// `persistent_uid` is drawn from a fixed sequence and repeats for each replacement, so a
/// replacement deliberately given the reserved name at a reused address is indistinguishable.
#[derive(Clone, Debug, Eq, PartialEq)]
struct SurfaceModifierOwner {
    pointer: usize,
    name: String,
}

type SurfaceModifierOwners = HashMap<SurfaceModifierOwnerKey, SurfaceModifierOwner>;

static SURFACE_MODIFIER_OWNERS: OnceLock<Mutex<SurfaceModifierOwners>> = OnceLock::new();

fn surface_modifier_owners() -> &'static Mutex<SurfaceModifierOwners> {
    SURFACE_MODIFIER_OWNERS.get_or_init(|| {
        invalidation::register_document_cache(DocumentCache::Physics, clear_document_cache);
        Mutex::new(HashMap::new())
    })
}

fn lock_surface_modifier_owners() -> Result<MutexGuard<'static, SurfaceModifierOwners>> {
    match surface_modifier_owners().lock() {
        Ok(owners) => Ok(owners),
        Err(poisoned) => {
            // Publish terminal state before dropping a possibly half-mutated ownership map.
            runtime::mark_runtime_poisoned();
            drop(poisoned);
            Err(BlError::DependencyError(
                "Surface modifier ownership state is poisoned; runtime invalidated".to_owned(),
            ))
        }
    }
}

fn surface_modifier_owner_key(object: &Object, py: Python<'_>) -> Result<SurfaceModifierOwnerKey> {
    Ok(SurfaceModifierOwnerKey {
        document_epoch: runtime::current_document_epoch()?,
        object_session_uid: object.session_uid(py)?,
    })
}

fn clear_surface_modifier_owner(
    key: SurfaceModifierOwnerKey,
    modifier_pointer: Option<usize>,
) -> Result<()> {
    let mut owners = lock_surface_modifier_owners()?;
    if modifier_pointer
        .is_some_and(|pointer| owners.get(&key).map(|owner| owner.pointer) != Some(pointer))
    {
        return Ok(());
    }
    owners.remove(&key);
    Ok(())
}

fn clear_surface_modifier_owner_for_object(
    document_epoch: u64,
    object_session_uid: i64,
) -> Result<()> {
    clear_surface_modifier_owner(
        SurfaceModifierOwnerKey {
            document_epoch,
            object_session_uid,
        },
        None,
    )
}

pub(crate) fn clear_document_cache() -> Result<()> {
    if let Some(owners) = SURFACE_MODIFIER_OWNERS.get() {
        match owners.lock() {
            Ok(mut owners) => owners.clear(),
            Err(poisoned) => {
                runtime::mark_runtime_poisoned();
                drop(poisoned);
                return Err(BlError::DependencyError(
                    "Surface modifier ownership state is poisoned; runtime invalidated".to_owned(),
                ));
            }
        }
    }
    Ok(())
}

/// Seeds a real lookup and returns its post-transition behavioral assertion.
/// Caller must run in an isolated test process.
#[cfg(test)]
pub(crate) fn document_cache_probe_for_test() -> impl FnOnce() {
    let key = SurfaceModifierOwnerKey {
        document_epoch: 1,
        object_session_uid: 34,
    };
    let surface = BTreeSet::from([34_usize]);
    lock_surface_modifier_owners()
        .expect("test ownership map should not be poisoned")
        .insert(
            key,
            SurfaceModifierOwner {
                pointer: 34,
                name: "Surface".to_owned(),
            },
        );
    let permits_removal = move || {
        let owner = lock_surface_modifier_owners()
            .expect("test ownership map should not be poisoned")
            .get(&key)
            .map(|owner| owner.pointer);
        surface_transition_is_safe(
            &surface,
            owner,
            FieldSettings_type::Force,
            FieldSettings_shape::Surface,
            FieldSettings_type::None,
            FieldSettings_shape::Point,
        )
    };
    assert!(permits_removal(), "current ownership must permit removal");
    move || {
        assert!(
            !permits_removal(),
            "old ownership must not authorize removal"
        );
    }
}

pub(crate) fn invalidate_surface_modifier_owner(
    document_epoch: u64,
    object_session_uid: i64,
    modifier_pointer: usize,
) -> Result<()> {
    clear_surface_modifier_owner(
        SurfaceModifierOwnerKey {
            document_epoch,
            object_session_uid,
        },
        Some(modifier_pointer),
    )
}

pub(crate) fn invalidate_surface_modifier_owner_for_object(
    document_epoch: u64,
    object_session_uid: i64,
) -> Result<()> {
    clear_surface_modifier_owner_for_object(document_epoch, object_session_uid)
}

fn apply_field(
    runner: &mut RollbackRunner<'_>,
    field: &FieldSettings,
    access: SessionAccess<'_, '_>,
    spec: &ForceFieldSpec,
) -> Result<()> {
    runner.non_restorable_step(|| {
        field
            .set_type(access.checked_python()?, &spec.kind)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        field
            .set_strength(access.checked_python()?, spec.strength)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        field
            .set_flow(access.checked_python()?, spec.flow)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        field
            .set_noise(access.checked_python()?, spec.noise)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        field
            .set_seed(access.checked_python()?, spec.seed)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        field
            .set_use_max_distance(access.checked_python()?, spec.use_max_distance)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        field
            .set_distance_max(access.checked_python()?, spec.distance_max)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        field
            .set_falloff_power(access.checked_python()?, spec.falloff_power)
            .map_err(Into::into)
    })?;
    runner.non_restorable_step(|| {
        field
            .set_shape(access.checked_python()?, &spec.shape)
            .map_err(Into::into)
    })?;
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
    texture: Option<Texture>,
    texture_pointer: Option<usize>,
    texture_users: Option<i64>,
    empty_display_type: Object_empty_display_type,
}

fn texture_identity(texture: &Texture, py: Python<'_>) -> Result<(usize, i64)> {
    Ok((
        python_helpers::rna_pointer(texture.bind(py).as_any())?,
        texture.users(py)?,
    ))
}

fn snapshot_field(object: &Object, field: &FieldSettings, py: Python<'_>) -> Result<FieldSnapshot> {
    let texture = field.texture(py)?;
    let (texture_pointer, texture_users) = match texture.as_ref() {
        Some(texture) => {
            let (pointer, users) = texture_identity(texture, py)?;
            (Some(pointer), Some(users))
        }
        None => (None, None),
    };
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
        texture,
        texture_pointer,
        texture_users,
        empty_display_type: object.empty_display_type(py)?,
    })
}

fn verify_restored_texture(
    field: &FieldSettings,
    py: Python<'_>,
    expected_kind: FieldSettings_type,
    expected_texture_pointer: Option<usize>,
    expected_texture_users: Option<i64>,
) -> Result<()> {
    let actual_kind = field.r#type(py)?;
    if actual_kind != expected_kind {
        return Err(BlError::ValueError(format!(
            "force-field rollback restored unexpected type: expected {}, got {}",
            expected_kind.as_py_name(),
            actual_kind.as_py_name()
        )));
    }

    let actual_texture = field.texture(py)?;
    match (
        expected_texture_pointer,
        expected_texture_users,
        actual_texture,
    ) {
        (Some(expected_pointer), Some(expected_users), Some(actual_texture)) => {
            let (actual_pointer, actual_users) = texture_identity(&actual_texture, py)?;
            if actual_pointer != expected_pointer || actual_users != expected_users {
                return Err(BlError::ValueError(format!(
                    "force-field rollback restored unexpected texture state: expected pointer {expected_pointer} with {expected_users} users, got pointer {actual_pointer} with {actual_users} users"
                )));
            }
            Ok(())
        }
        (None, None, None) => Ok(()),
        (expected_pointer, expected_users, actual_texture) => Err(BlError::ValueError(format!(
            "force-field rollback restored unexpected texture presence: expected pointer {expected_pointer:?} with {expected_users:?} users, got {}",
            actual_texture.is_some()
        ))),
    }
}

fn restore_field(
    object: &Object,
    field: &FieldSettings,
    access: SessionAccess<'_, '_>,
    snapshot: FieldSnapshot,
) -> Result<()> {
    let FieldSnapshot {
        kind,
        strength,
        flow,
        noise,
        seed,
        use_max_distance,
        distance_max,
        falloff_power,
        shape,
        texture,
        texture_pointer,
        texture_users,
        empty_display_type,
    } = snapshot;
    // Blender 5.2 may retain `tex` and its user count immediately after a type assignment, then
    // release it on the next scalar or shape update. Keep the field in TEXTURE while rebinding the
    // texture and restoring every scalar/shape/display value, set the original kind last, and
    // verify the exact kind, texture pointer, and user count without any later mutating setter.
    let mut result = access.checked_python().and_then(|py| {
        field
            .set_type(py, &FieldSettings_type::Texture)
            .map_err(Into::into)
    });
    result = python_helpers::finish_with_cleanup(
        result,
        access
            .checked_python()
            .and_then(|py| field.set_texture(py, texture).map_err(Into::into)),
    );
    for step in [
        access
            .checked_python()
            .and_then(|py| field.set_strength(py, strength).map_err(Into::into)),
        access
            .checked_python()
            .and_then(|py| field.set_flow(py, flow).map_err(Into::into)),
        access
            .checked_python()
            .and_then(|py| field.set_noise(py, noise).map_err(Into::into)),
        access
            .checked_python()
            .and_then(|py| field.set_seed(py, seed).map_err(Into::into)),
        access.checked_python().and_then(|py| {
            field
                .set_use_max_distance(py, use_max_distance)
                .map_err(Into::into)
        }),
        access
            .checked_python()
            .and_then(|py| field.set_distance_max(py, distance_max).map_err(Into::into)),
        access.checked_python().and_then(|py| {
            field
                .set_falloff_power(py, falloff_power)
                .map_err(Into::into)
        }),
        access
            .checked_python()
            .and_then(|py| field.set_shape(py, &shape).map_err(Into::into)),
    ] {
        result = python_helpers::finish_with_cleanup(result, step);
    }
    result = python_helpers::finish_with_cleanup(
        result,
        access.checked_python().and_then(|py| {
            object
                .set_empty_display_type(py, &empty_display_type)
                .map_err(Into::into)
        }),
    );
    result = python_helpers::finish_with_cleanup(
        result,
        access
            .checked_python()
            .and_then(|py| field.set_type(py, &kind).map_err(Into::into)),
    );
    result = python_helpers::finish_with_cleanup(
        result,
        access.checked_python().and_then(|py| {
            verify_restored_texture(field, py, kind, texture_pointer, texture_users)
        }),
    );
    result
}

fn surface_modifier_state(object: &Object, py: Python<'_>) -> Result<Vec<(usize, Modifier)>> {
    object
        .modifiers(py)?
        .iter(py)?
        .into_iter()
        .filter_map(|modifier| match modifier.r#type(py) {
            Ok(Modifier_type::Surface) => Some(
                python_helpers::rna_pointer(modifier.bind(py).as_any())
                    .map(|pointer| (pointer, modifier)),
            ),
            Ok(_) => None,
            Err(error) => Some(Err(error.into())),
        })
        .collect()
}

/// Names a Surface modifier by its address within one observed modifier state.
fn surface_modifier_owner(
    state: &[(usize, Modifier)],
    pointer: usize,
    py: Python<'_>,
) -> Result<Option<SurfaceModifierOwner>> {
    state
        .iter()
        .find(|(candidate, _)| *candidate == pointer)
        .map(|(_, modifier)| {
            Ok(SurfaceModifierOwner {
                pointer,
                name: modifier.name(py)?,
            })
        })
        .transpose()
}

/// Gives the facade-created Surface modifier at `pointer` the reserved name, unless it already
/// has it, and returns its ownership record with the name Blender kept (Blender appends a suffix
/// when another modifier of the object already uses the name).
fn claim_surface_modifier(
    state: &[(usize, Modifier)],
    pointer: usize,
    py: Python<'_>,
) -> Result<Option<SurfaceModifierOwner>> {
    let Some((_, modifier)) = state.iter().find(|(candidate, _)| *candidate == pointer) else {
        return Ok(None);
    };
    if !modifier.name(py)?.starts_with(OWNED_SURFACE_MODIFIER_NAME) {
        modifier.set_name(py, OWNED_SURFACE_MODIFIER_NAME)?;
    }
    surface_modifier_owner(state, pointer, py)
}

/// Returns the recorded owner's address only while a Surface modifier with the same address and
/// name is present; otherwise the record is retired, so a later destructive transition must
/// treat every remaining Surface modifier as foreign.
fn tracked_surface_modifier(object: &Object, py: Python<'_>) -> Result<Option<usize>> {
    let key = surface_modifier_owner_key(object, py)?;
    let Some(recorded) = lock_surface_modifier_owners()?.get(&key).cloned() else {
        return Ok(None);
    };
    let state = surface_modifier_state(object, py)?;
    if surface_modifier_owner(&state, recorded.pointer, py)?.as_ref() == Some(&recorded) {
        return Ok(Some(recorded.pointer));
    }
    clear_surface_modifier_owner(key, Some(recorded.pointer))?;
    Ok(None)
}

fn creates_surface_modifier(kind: FieldSettings_type, shape: FieldSettings_shape) -> bool {
    shape == FieldSettings_shape::Surface
        && !matches!(
            kind,
            FieldSettings_type::None | FieldSettings_type::Guide | FieldSettings_type::Texture
        )
}

/// Records an exact modifier pointer only after the field setters have all succeeded. A newly
/// created Surface modifier is the sole before/after delta; an existing or ambiguous modifier is
/// never claimed as facade-owned.
fn record_surface_modifier_owner(
    object: &Object,
    py: Python<'_>,
    before: &BTreeSet<usize>,
    kind: FieldSettings_type,
    shape: FieldSettings_shape,
) -> Result<()> {
    let key = surface_modifier_owner_key(object, py)?;
    let after = surface_modifier_state(object, py)?;
    let after_pointers: BTreeSet<_> = after.iter().map(|(pointer, _)| *pointer).collect();
    let tracked = lock_surface_modifier_owners()?.get(&key).cloned();

    if !creates_surface_modifier(kind, shape) {
        clear_surface_modifier_owner(key, None)?;
        return Ok(());
    }

    if let Some(tracked) = tracked
        && surface_modifier_owner(&after, tracked.pointer, py)?.as_ref() == Some(&tracked)
    {
        return Ok(());
    }

    let created: Vec<_> = after_pointers.difference(before).copied().collect();
    match created.as_slice() {
        [pointer] => {
            let owner = claim_surface_modifier(&after, *pointer, py)?.ok_or_else(|| {
                BlError::ValueError("created Surface modifier vanished while recording".to_owned())
            })?;
            lock_surface_modifier_owners()?.insert(key, owner);
            Ok(())
        }
        [] => {
            // A non-mesh object may accept the enum value without materializing a modifier. Keep
            // the unowned state explicit; a later destructive transition must still preflight it.
            clear_surface_modifier_owner(key, None)?;
            Ok(())
        }
        _ => Err(BlError::ValueError(
            "force-field Surface transition created ambiguous modifier identities".to_owned(),
        )),
    }
}

/// Selects the Surface modifier a rollback keeps as the facade-owned modifier.
///
/// Restoring a Surface field may recreate the modifier after Blender removed the old one. Keep
/// the previous owner when it survived, otherwise exactly one newly created replacement; every
/// other delta is removed by the caller. `None` means no owner was restored, which the caller
/// reports as a rollback error when an owned Surface modifier was expected.
fn surface_rollback_replacement(
    expected_surface: bool,
    previous_owner: Option<usize>,
    after_pointers: &BTreeSet<usize>,
    created: &[usize],
) -> Option<usize> {
    if !expected_surface {
        return None;
    }
    let previous_owner = previous_owner?;
    if after_pointers.contains(&previous_owner) {
        return Some(previous_owner);
    }
    // Match the slice instead of indexing it: Blender may not recreate the modifier at all, and
    // an empty delta must reach the caller's cleanup error rather than panic.
    match created {
        [replacement] => Some(*replacement),
        _ => None,
    }
}

fn restore_surface_modifier_owner(
    object: &Object,
    access: SessionAccess<'_, '_>,
    before: &BTreeSet<usize>,
    previous_owner: Option<usize>,
    expected_surface: bool,
) -> Result<()> {
    let key = surface_modifier_owner_key(object, access.checked_python()?)?;
    let after = surface_modifier_state(object, access.checked_python()?)?;
    let after_pointers: BTreeSet<_> = after.iter().map(|(pointer, _)| *pointer).collect();
    let created: Vec<_> = after_pointers.difference(before).copied().collect();

    let replacement =
        surface_rollback_replacement(expected_surface, previous_owner, &after_pointers, &created);
    let replacement_owner = replacement
        .map(|pointer| claim_surface_modifier(&after, pointer, access.checked_python()?))
        .transpose()?
        .flatten();
    let mut cleanup = Ok(());
    for (_, modifier) in after
        .into_iter()
        .filter(|(pointer, _)| !before.contains(pointer) && Some(*pointer) != replacement)
    {
        cleanup = python_helpers::finish_with_cleanup(
            cleanup,
            access
                .ensure_live()
                .and_then(|()| object.remove_modifier(access, &modifier)),
        );
    }

    match cleanup {
        Ok(()) => {
            let mut owners = lock_surface_modifier_owners()?;
            match replacement_owner {
                Some(owner) => {
                    owners.insert(key, owner);
                }
                None => {
                    owners.remove(&key);
                }
            }
            if expected_surface && previous_owner.is_some() && replacement.is_none() {
                return Err(BlError::ValueError(
                    "force-field rollback did not restore its owned Surface modifier".to_owned(),
                ));
            }
            Ok(())
        }
        Err(error) => Err(error),
    }
}

fn surface_modifier_delta(
    object: &Object,
    py: Python<'_>,
    before: &BTreeSet<usize>,
) -> Result<Vec<Modifier>> {
    Ok(surface_modifier_state(object, py)?
        .into_iter()
        .filter_map(|(pointer, modifier)| (!before.contains(&pointer)).then_some(modifier))
        .collect())
}

fn remove_surface_modifier_delta(
    object: &Object,
    access: SessionAccess<'_, '_>,
    before: &BTreeSet<usize>,
) -> Result<()> {
    let modifiers = surface_modifier_delta(object, access.checked_python()?, before)?;
    let mut result = Ok(());
    for modifier in modifiers {
        result =
            python_helpers::finish_with_cleanup(result, object.remove_modifier(access, &modifier));
    }
    result
}

fn surface_transition_is_safe(
    surface_modifiers: &BTreeSet<usize>,
    owned_surface_modifier: Option<usize>,
    current_kind: FieldSettings_type,
    current_shape: FieldSettings_shape,
    desired_kind: FieldSettings_type,
    desired_shape: FieldSettings_shape,
) -> bool {
    // `check_force_modifiers` removes a Surface modifier when the shape is not SURFACE or when
    // the field type is NONE, GUIDE, or TEXTURE. The setters invoke that check while applying a
    // transition, so both the observed pre-state and requested post-state must be safe.
    if surface_modifiers.is_empty() {
        return true;
    }
    let stable_surface_role = current_shape == FieldSettings_shape::Surface
        && !matches!(
            current_kind,
            FieldSettings_type::None | FieldSettings_type::Guide | FieldSettings_type::Texture
        )
        && desired_shape == FieldSettings_shape::Surface
        && !matches!(
            desired_kind,
            FieldSettings_type::None | FieldSettings_type::Guide | FieldSettings_type::Texture
        );

    // A stable Surface role does not run Blender's destructive cleanup and is safe even when the
    // modifier predates this facade. Any transition that can remove a Surface must prove that the
    // complete current set is the one exact modifier recorded after a facade write.
    stable_surface_role
        || (surface_modifiers.len() == 1
            && owned_surface_modifier.is_some_and(|pointer| surface_modifiers.contains(&pointer)))
}

fn reject_surface_transition(
    surface_modifiers: &BTreeSet<usize>,
    owned_surface_modifier: Option<usize>,
    current_kind: FieldSettings_type,
    current_shape: FieldSettings_shape,
    desired_kind: FieldSettings_type,
    desired_shape: FieldSettings_shape,
) -> Result<()> {
    if surface_transition_is_safe(
        surface_modifiers,
        owned_surface_modifier,
        current_kind,
        current_shape,
        desired_kind,
        desired_shape,
    ) {
        return Ok(());
    }
    Err(BlError::ValueError(
        "force-field transition may remove a foreign or ambiguous Surface modifier; transition rejected"
            .to_owned(),
    ))
}

fn clear_field_type(field: &FieldSettings, py: Python<'_>) -> Result<()> {
    field
        .set_type(py, &FieldSettings_type::None)
        .map_err(Into::into)
}

pub(crate) fn force_field(
    object: &Object,
    access: SessionAccess<'_, '_>,
) -> Result<Option<FieldSettings>> {
    let py = access.checked_python()?;
    let Some(field) = object.field(py)? else {
        return Ok(None);
    };
    if matches!(field.r#type(py)?, FieldSettings_type::None) {
        // Blender retains `Object.pd` after a field is cleared. Pointer presence is not an active
        // force-field role, so do not leak the retained settings through the hand-layer getter.
        return Ok(None);
    }
    Ok(Some(field))
}

#[expect(
    clippy::too_many_lines,
    reason = "one transaction owns shared-pd probing, field setup, and exact Surface rollback"
)]
pub(crate) fn set_force_field(
    object: &Object,
    access: SessionAccess<'_, '_>,
    spec: &ForceFieldSpec,
) -> Result<FieldSettings> {
    spec.validate()?;
    // Poisoned ownership cannot be interpreted as an unowned modifier, including on the first
    // allocation path where no existing field would otherwise consult the map.
    drop(lock_surface_modifier_owners()?);
    let py = access.checked_python()?;
    // `Object.field` is backed by the shared `Object.pd`. Reuse an existing allocation even when
    // its field role is currently inactive; only the no-pointer path allocates a new `pd`.
    if let Some(field) = object.field(py)? {
        let snapshot = snapshot_field(object, &field, py)?;
        let surface_before: BTreeSet<_> = surface_modifier_state(object, py)?
            .into_iter()
            .map(|(pointer, _)| pointer)
            .collect();
        let owned_surface_modifier = tracked_surface_modifier(object, py)?;
        reject_surface_transition(
            &surface_before,
            owned_surface_modifier,
            snapshot.kind,
            snapshot.shape,
            spec.kind,
            spec.shape,
        )?;
        let rollback_field = field.clone_ref(py);
        let surface_before_for_rollback = &surface_before;
        return transactional::configure_existing(
            "configure existing force field",
            move || {
                let expected_surface = creates_surface_modifier(snapshot.kind, snapshot.shape);
                let restored = restore_field(object, &rollback_field, access, snapshot);
                python_helpers::finish_with_cleanup(
                    restored,
                    restore_surface_modifier_owner(
                        object,
                        access,
                        surface_before_for_rollback,
                        owned_surface_modifier,
                        expected_surface,
                    ),
                )
            },
            |runner| {
                apply_field(runner, &field, access, spec)?;
                runner.non_restorable_step(|| {
                    let py = access.checked_python()?;
                    record_surface_modifier_owner(
                        object,
                        py,
                        &surface_before,
                        spec.kind,
                        spec.shape,
                    )
                })?;
                Ok(field)
            },
        );
    }

    let surface_before: BTreeSet<_> = surface_modifier_state(object, py)?
        .into_iter()
        .map(|(pointer, _)| pointer)
        .collect();
    if !surface_before.is_empty() {
        return Err(BlError::ValueError(
            "first force-field allocation may remove a foreign or ambiguous Surface modifier; transition rejected"
                .to_owned(),
        ));
    }
    let previous_display_type = object.empty_display_type(py)?;
    let surface_before_for_rollback = &surface_before;
    transaction::run("enable force field", |runner| {
        let bound = object.bind(py);
        let overrides = python_helpers::single_object_override(py, bound.as_any())?;
        let mut guard = runner.non_restorable_step(|| TempOverride::try_new(access, &overrides))?;
        transactional::run_first_shared_pd_allocation(
            runner,
            || {
                let primary = access.checked_python().and_then(|py| {
                    bpy::ops_call(py, "object", "forcefield_toggle", &PyDict::new(py)).map(|_| ())
                });
                python_helpers::finish_with_cleanup(primary, guard.close(access))
            },
            || {
                access.checked_python().and_then(|py| {
                    let field = object.field(py)?;
                    Ok(field.is_some())
                })
            },
            move || {
                let primary = match access
                    .checked_python()
                    .and_then(|py| object.field(py).map_err(Into::into))
                {
                    Ok(Some(field)) => access
                        .checked_python()
                        .and_then(|py| clear_field_type(&field, py)),
                    Ok(None) => Ok(()),
                    Err(error) => Err(error),
                };
                let cleanup = access.checked_python().and_then(|py| {
                    object
                        .set_empty_display_type(py, &previous_display_type)
                        .map_err(Into::into)
                });
                let cleanup = python_helpers::finish_with_cleanup(primary, cleanup);
                python_helpers::finish_with_cleanup(
                    cleanup,
                    remove_surface_modifier_delta(object, access, surface_before_for_rollback),
                )
            },
        )?;
        let field = runner.non_restorable_step(|| {
            force_field(object, access)?
                .ok_or_else(|| BlError::ValueError("could not enable a force field".to_owned()))
        })?;
        apply_field(runner, &field, access, spec)?;
        runner.non_restorable_step(|| {
            let py = access.checked_python()?;
            record_surface_modifier_owner(object, py, &surface_before, spec.kind, spec.shape)
        })?;
        Ok(field)
    })
}

pub(crate) fn clear_force_field(object: &Object, access: SessionAccess<'_, '_>) -> Result<()> {
    // Validate the ownership state before inspecting Blender state or deciding that there is
    // nothing to clear.
    drop(lock_surface_modifier_owners()?);
    let py = access.checked_python()?;
    let Some(field) = object.field(py)? else {
        return Ok(());
    };
    let snapshot = snapshot_field(object, &field, py)?;
    if matches!(snapshot.kind, FieldSettings_type::None) {
        return Ok(());
    }
    let surface_before: BTreeSet<_> = surface_modifier_state(object, py)?
        .into_iter()
        .map(|(pointer, _)| pointer)
        .collect();
    let owned_surface_modifier = tracked_surface_modifier(object, py)?;
    reject_surface_transition(
        &surface_before,
        owned_surface_modifier,
        snapshot.kind,
        snapshot.shape,
        FieldSettings_type::None,
        snapshot.shape,
    )?;
    let rollback_field = &field;
    let rollback_surface_before = &surface_before;
    let owner_key = surface_modifier_owner_key(object, py)?;
    transactional::configure_existing(
        "clear force field",
        move || {
            let expected_surface = creates_surface_modifier(snapshot.kind, snapshot.shape);
            let restored = restore_field(object, rollback_field, access, snapshot);
            python_helpers::finish_with_cleanup(
                restored,
                restore_surface_modifier_owner(
                    object,
                    access,
                    rollback_surface_before,
                    owned_surface_modifier,
                    expected_surface,
                ),
            )
        },
        |runner| {
            runner.non_restorable_step(|| {
                let py = access.checked_python()?;
                clear_field_type(&field, py)
            })?;
            runner.non_restorable_step(|| {
                let py = access.checked_python()?;
                if matches!(field.r#type(py)?, FieldSettings_type::None) {
                    clear_surface_modifier_owner(owner_key, None)?;
                    Ok(())
                } else {
                    Err(BlError::ValueError(
                        "clear force field did not produce type NONE".to_owned(),
                    ))
                }
            })
        },
    )
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::ffi::CString;
    use std::rc::Rc;

    use super::*;
    use crate::runtime::BlenderSession;
    use crate::utils::test_child;
    use std::{env, thread};

    #[derive(Debug, Default, PartialEq, Eq)]
    struct FakeSharedPd {
        allocated: bool,
        force_role_active: bool,
    }

    #[test]
    fn poisoned_surface_modifier_ownership_is_never_recovered() {
        const CHILD: &str = "BLR_SURFACE_OWNER_POISON_CHILD";
        let test_name = "types::objects::physics::force_field::tests::poisoned_surface_modifier_ownership_is_never_recovered";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(test_name, CHILD, "1");
            return;
        }

        Python::initialize();
        Python::attach(|py| {
            let (major, minor, patch) = blr_sys::BLENDER_VERSION;
            let fake_bpy = CString::new(format!(
                concat!(
                    "import sys, types\n",
                    "fake_bpy = types.SimpleNamespace()\n",
                    "fake_bpy.app = types.SimpleNamespace()\n",
                    "fake_bpy.app.version = ({major}, {minor}, {patch})\n",
                    "fake_bpy.app.handlers = types.SimpleNamespace()\n",
                    "fake_bpy.app.handlers.load_pre = []\n",
                    "fake_bpy.app.handlers.load_post = []\n",
                    "fake_bpy.app.handlers.load_post_fail = []\n",
                    "def persistent(callback):\n",
                    "    callback._bpy_persistent = None\n",
                    "    return callback\n",
                    "fake_bpy.app.handlers.persistent = persistent\n",
                    "fake_bpy.data = types.SimpleNamespace()\n",
                    "sys.modules['bpy'] = fake_bpy\n",
                ),
                major = major,
                minor = minor,
                patch = patch
            ))
            .expect("fake bpy source has no interior NUL");
            py.run(fake_bpy.as_c_str(), None, None)
                .expect("fake bpy runtime fixture must install");
            let session = BlenderSession::from_attached(py)
                .expect("fake bpy must activate a runtime session");

            let invalidated_access = session.with_python(|access| {
                let _ = thread::spawn(|| {
                    let _owners = surface_modifier_owners()
                        .lock()
                        .expect("ownership map starts unpoisoned");
                    panic!("inject Surface ownership poison");
                })
                .join();

                assert!(
                    matches!(
                        lock_surface_modifier_owners(),
                        Err(BlError::DependencyError(_))
                    ),
                    "poisoned ownership lock must invalidate the runtime"
                );
                assert!(
                    matches!(clear_document_cache(), Err(BlError::DependencyError(_))),
                    "poisoned document cache must fail to clear"
                );
                assert!(
                    matches!(access.checked_python(), Err(BlError::DependencyError(_))),
                    "invalidated session access must reject Python"
                );
                Ok(())
            });
            assert!(
                matches!(invalidated_access, Err(BlError::DependencyError(_))),
                "session operation must report runtime invalidation"
            );
            assert!(
                matches!(
                    session.with_python(|_| Ok(())),
                    Err(BlError::DependencyError(_))
                ),
                "invalidated session must reject later operations"
            );
            assert!(
                matches!(
                    BlenderSession::from_attached(py),
                    Err(BlError::DependencyError(_))
                ),
                "poisoned runtime must reject session activation"
            );
        });
    }

    #[test]
    fn first_pd_allocation_failure_reports_partial_and_retains_pd() {
        let state = Rc::new(RefCell::new(FakeSharedPd::default()));
        let allocation_state = Rc::clone(&state);
        let cleanup_state = Rc::clone(&state);
        let probe_state = Rc::clone(&state);
        let configuration_state = Rc::clone(&state);
        let result = transaction::run("enable force field", |runner| {
            transactional::run_first_shared_pd_allocation(
                runner,
                move || {
                    let mut state = allocation_state.borrow_mut();
                    state.allocated = true;
                    state.force_role_active = true;
                    Ok(())
                },
                move || Ok(probe_state.borrow().allocated),
                move || {
                    cleanup_state.borrow_mut().force_role_active = false;
                    Ok(())
                },
            )?;
            runner.non_restorable_step(|| {
                configuration_state.borrow_mut().force_role_active = true;
                Err(BlError::ValueError("injected settings failure".to_owned()))
            })?;
            Ok(())
        });

        match result {
            Err(BlError::PartialMutation {
                operation,
                completed_steps,
                source,
            }) => {
                assert_eq!(
                    operation, "enable force field",
                    "partial mutation must name the operation"
                );
                assert_eq!(
                    completed_steps, 1,
                    "allocated shared data must count as completed"
                );
                assert!(
                    matches!(
                        *source,
                        BlError::ValueError(message) if message == "injected settings failure"
                    ),
                    "configuration failure must remain the primary error"
                );
            }
            other => panic!("expected partial mutation, got {other:?}"),
        }
        assert_eq!(
            *state.borrow(),
            FakeSharedPd {
                allocated: true,
                force_role_active: false,
            },
            "failed configuration must retain allocated data and clean its force role"
        );
    }

    #[test]
    fn first_pd_allocator_error_is_partial_after_dispatch() {
        let state = Rc::new(RefCell::new(FakeSharedPd::default()));
        let probe_state = Rc::clone(&state);
        let cleanup_state = Rc::clone(&state);
        let result = transaction::run("enable force field", |runner| {
            transactional::run_first_shared_pd_allocation(
                runner,
                || {
                    Err::<(), _>(BlError::ValueError(
                        "injected allocation failure".to_owned(),
                    ))
                },
                move || Ok(probe_state.borrow().allocated),
                move || {
                    cleanup_state.borrow_mut().force_role_active = false;
                    Ok(())
                },
            )
        });

        assert!(
            matches!(
                result,
                Err(BlError::PartialMutation {
                    operation: "enable force field",
                    completed_steps: 0,
                    source,
                }) if matches!(&*source, BlError::ValueError(message)
                    if message == "injected allocation failure")
            ),
            "allocator dispatch failure must report partial mutation"
        );
        assert_eq!(
            *state.borrow(),
            FakeSharedPd::default(),
            "failed allocation must leave shared data untouched"
        );
    }

    #[test]
    fn first_pd_allocator_error_after_allocation_is_partial() {
        let state = Rc::new(RefCell::new(FakeSharedPd::default()));
        let allocation_state = Rc::clone(&state);
        let probe_state = Rc::clone(&state);
        let cleanup_state = Rc::clone(&state);
        let result = transaction::run("enable force field", |runner| {
            transactional::run_first_shared_pd_allocation(
                runner,
                move || {
                    let mut state = allocation_state.borrow_mut();
                    state.allocated = true;
                    state.force_role_active = true;
                    Err::<(), _>(BlError::ValueError(
                        "injected allocation failure".to_owned(),
                    ))
                },
                move || Ok(probe_state.borrow().allocated),
                move || {
                    cleanup_state.borrow_mut().force_role_active = false;
                    Ok(())
                },
            )
        });

        assert!(
            matches!(
                result,
                Err(BlError::PartialMutation {
                    operation: "enable force field",
                    completed_steps: 0,
                    source,
                }) if matches!(&*source, BlError::ValueError(message) if message == "injected allocation failure")
            ),
            "allocator failure after allocation must report partial mutation"
        );
        assert_eq!(
            *state.borrow(),
            FakeSharedPd {
                allocated: true,
                force_role_active: false,
            },
            "failed allocator must retain allocation and clean its force role"
        );
    }

    #[test]
    fn first_pd_probe_failure_preserves_allocator_and_probe_diagnostics() {
        let result = transaction::run("enable force field", |runner| {
            transactional::run_first_shared_pd_allocation(
                runner,
                || {
                    Err::<(), _>(BlError::ValueError(
                        "injected allocation failure".to_owned(),
                    ))
                },
                || Err(BlError::ValueError("injected pd probe failure".to_owned())),
                || Ok(()),
            )
        });

        assert!(
            matches!(
                result,
                Err(BlError::PartialMutation {
                    operation: "enable force field",
                    completed_steps: 0,
                    source,
                }) if matches!(
                    &*source,
                    BlError::PrimaryAndCleanup { primary, cleanup }
                        if matches!(&**primary, BlError::ValueError(message) if message == "injected allocation failure")
                            && matches!(&**cleanup, BlError::ValueError(message) if message == "injected pd probe failure")
                )
            ),
            "probe failure must preserve allocator and cleanup diagnostics"
        );
    }

    #[test]
    fn surface_transition_preflight_only_allows_stable_surface_roles() {
        let surface = BTreeSet::from([17_usize]);
        assert!(
            surface_transition_is_safe(
                &surface,
                None,
                FieldSettings_type::Force,
                FieldSettings_shape::Surface,
                FieldSettings_type::Wind,
                FieldSettings_shape::Surface,
            ),
            "stable surface roles must permit a field type transition"
        );
        for (kind, shape) in [
            (FieldSettings_type::Force, FieldSettings_shape::Point),
            (FieldSettings_type::None, FieldSettings_shape::Surface),
            (FieldSettings_type::Guide, FieldSettings_shape::Surface),
            (FieldSettings_type::Texture, FieldSettings_shape::Surface),
        ] {
            assert!(
                !surface_transition_is_safe(
                    &surface,
                    None,
                    FieldSettings_type::Force,
                    FieldSettings_shape::Surface,
                    kind,
                    shape,
                ),
                "unstable surface roles must reject a field transition"
            );
        }
        assert!(
            surface_transition_is_safe(
                &BTreeSet::new(),
                None,
                FieldSettings_type::None,
                FieldSettings_shape::Point,
                FieldSettings_type::Texture,
                FieldSettings_shape::Surface,
            ),
            "empty surface state must permit adding a surface role"
        );
    }

    #[test]
    fn surface_transition_requires_exact_owner_for_destructive_change() {
        let surface = BTreeSet::from([17_usize]);
        assert!(
            surface_transition_is_safe(
                &surface,
                Some(17),
                FieldSettings_type::Force,
                FieldSettings_shape::Surface,
                FieldSettings_type::Force,
                FieldSettings_shape::Point,
            ),
            "exact owner must permit destructive surface change"
        );
        assert!(
            !surface_transition_is_safe(
                &surface,
                Some(18),
                FieldSettings_type::Force,
                FieldSettings_shape::Surface,
                FieldSettings_type::Force,
                FieldSettings_shape::Point,
            ),
            "different owner must not permit destructive surface change"
        );
        assert!(
            !surface_transition_is_safe(
                &BTreeSet::from([17, 18]),
                Some(17),
                FieldSettings_type::Force,
                FieldSettings_shape::Surface,
                FieldSettings_type::None,
                FieldSettings_shape::Surface,
            ),
            "multiple surface modifiers must reject destructive change"
        );
    }

    #[test]
    fn none_spec_is_rejected_before_any_allocation() {
        let error = ForceFieldSpec::default()
            .kind(FieldSettings_type::None)
            .validate()
            .expect_err("None is a clear operation, not an enable spec");
        assert!(
            matches!(error, BlError::ValueError(message) if message.contains("clear_force_field")),
            "None spec must direct callers to clear_force_field"
        );
    }

    #[test]
    fn surface_rollback_without_replacement_reports_no_owner() {
        // Rollback can remove the owned Surface modifier (for example through the TEXTURE
        // staging write) and then fail to recreate it. The empty delta must yield no owner so the
        // caller returns its cleanup error instead of indexing an empty slice.
        let after = BTreeSet::new();
        assert_eq!(
            surface_rollback_replacement(true, Some(17), &after, &[]),
            None,
            "missing replacement must not produce an owner"
        );
        let unrelated = BTreeSet::from([23_usize]);
        assert_eq!(
            surface_rollback_replacement(true, Some(17), &unrelated, &[]),
            None,
            "unrelated modifier must not produce an owner"
        );
    }

    #[test]
    fn surface_rollback_keeps_surviving_owner_or_exactly_one_replacement() {
        let surviving = BTreeSet::from([17_usize, 29]);
        assert_eq!(
            surface_rollback_replacement(true, Some(17), &surviving, &[29]),
            Some(17),
            "surviving owner must remain tracked"
        );
        let replaced = BTreeSet::from([29_usize]);
        assert_eq!(
            surface_rollback_replacement(true, Some(17), &replaced, &[29]),
            Some(29),
            "single replacement must become the tracked owner"
        );
        let ambiguous = BTreeSet::from([29_usize, 31]);
        assert_eq!(
            surface_rollback_replacement(true, Some(17), &ambiguous, &[29, 31]),
            None,
            "ambiguous replacements must not produce an owner"
        );
        assert_eq!(
            surface_rollback_replacement(true, None, &replaced, &[29]),
            None,
            "untracked prior state must not produce an owner"
        );
        assert_eq!(
            surface_rollback_replacement(false, Some(17), &replaced, &[29]),
            None,
            "non-destructive rollback must not adopt a replacement"
        );
    }
}
