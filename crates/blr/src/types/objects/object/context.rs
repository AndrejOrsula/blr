//! Receiver-scoped Blender context and mode operations.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

use blr_sys::PyObjectBase;
use blr_sys::bpy::types::{
    IDMethods, Object, Object_mode, ObjectMethods, ViewLayer, ViewLayerMethods,
};
use pyo3::intern;
use pyo3::prelude::*;
use pyo3::types::PyDict;

use crate::enums::{OriginCenter, OriginType};
use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::runtime::invalidation::{self, DocumentCache};
use crate::types::temp_override::TempOverride;
use crate::utils::{python_helpers, transaction};
use crate::{bpy, error, runtime};
use std::sync::MutexGuard;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) struct ObjectToken {
    pub(super) document_epoch: u64,
    pub(super) session_uid: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ObjectContextSnapshot {
    selected: Vec<ObjectToken>,
    active: Option<ObjectToken>,
}

/// Original selections held while one receiver remains in a non-Object mode. Blender cannot
/// reselect other objects without adding them to multi-object Edit Mode, so restoration is
/// deferred until that receiver returns to Object mode.
static MODE_CONTEXT_SNAPSHOTS: OnceLock<Mutex<HashMap<ObjectToken, ObjectContextSnapshot>>> =
    OnceLock::new();

fn mode_context_snapshots() -> &'static Mutex<HashMap<ObjectToken, ObjectContextSnapshot>> {
    MODE_CONTEXT_SNAPSHOTS.get_or_init(|| {
        invalidation::register_document_cache(DocumentCache::Objects, super::clear_mode_contexts);
        Mutex::new(HashMap::new())
    })
}

fn lock_mode_context_snapshots()
-> Result<MutexGuard<'static, HashMap<ObjectToken, ObjectContextSnapshot>>> {
    match mode_context_snapshots().lock() {
        Ok(snapshots) => Ok(snapshots),
        Err(poisoned) => {
            runtime::mark_runtime_poisoned();
            drop(poisoned);
            Err(BlError::DependencyError(
                "deferred object mode context is poisoned; runtime invalidated".to_owned(),
            ))
        }
    }
}

fn set_selected(
    py: Python<'_>,
    object: &Object,
    selected: bool,
    view_layer: &ViewLayer,
) -> Result<()> {
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "state"), selected)?;
    kwargs.set_item(intern!(py, "view_layer"), view_layer.bind(py))?;
    object
        .bind(py)
        .call_method(intern!(py, "select_set"), (), Some(&kwargs))?;
    // Blender 5.2 exposes `view_layer` as a keyword-only argument on `select_get`; use the
    // dynamic call seam rather than the generated positional helper. The readback is part of the
    // setter postcondition, so a call-shape/runtime failure is returned to the caller.
    let readback_kwargs = PyDict::new(py);
    readback_kwargs.set_item(intern!(py, "view_layer"), view_layer.bind(py))?;
    let actual: bool = object
        .bind(py)
        .call_method(intern!(py, "select_get"), (), Some(&readback_kwargs))?
        .extract()?;
    if actual != selected {
        return Err(BlError::ValueError(format!(
            "selection setter reported success but read back {actual}; expected {selected}"
        )));
    }
    Ok(())
}

fn token_for_object(object: &Object, py: Python<'_>, document_epoch: u64) -> Result<ObjectToken> {
    Ok(ObjectToken {
        document_epoch,
        session_uid: object.session_uid(py)?,
    })
}

pub(super) fn token_for_access(
    object: &Object,
    access: SessionAccess<'_, '_>,
) -> Result<ObjectToken> {
    let document_epoch = runtime::current_document_epoch()?;
    token_for_object(object, access.checked_python()?, document_epoch)
}

fn ensure_token_epoch(token: ObjectToken, actual_epoch: u64) -> Result<()> {
    if token.document_epoch != actual_epoch {
        return Err(BlError::StaleDocument {
            expected_epoch: token.document_epoch,
            actual_epoch: Some(actual_epoch),
        });
    }
    Ok(())
}

fn object_from_view_layer(
    py: Python<'_>,
    view_layer: &ViewLayer,
    token: ObjectToken,
    document_epoch: u64,
) -> Result<Object> {
    // Check the epoch before touching the current view layer. A UID is only meaningful inside
    // the document generation that issued it.
    ensure_token_epoch(token, document_epoch)?;
    let object_type = py
        .import(intern!(py, "bpy.types"))?
        .getattr(intern!(py, "Object"))?;
    // Blender can briefly retain a non-Object tombstone in a view-layer collection after a
    // datablock removal while another object is in Edit Mode. Iterate the collection dynamically
    // so that the tombstone does not fail the generated `Object` conversion before the requested
    // live receiver can be reacquired.
    for candidate in view_layer.objects(py)?.bind(py).try_iter()? {
        let candidate = candidate?;
        if !candidate.is_instance(&object_type)? {
            continue;
        }
        let object: Object = candidate.extract()?;
        if object.session_uid(py)? == token.session_uid {
            return Ok(object);
        }
    }
    Err(BlError::ValueError(format!(
        "object with session_uid {} is not a member of the current view layer",
        token.session_uid
    )))
}

/// Indexes the current view layer by `session_uid` in one pass.
///
/// Restoration resolves every saved token, and resolving them one at a time re-iterated the whole
/// layer per token — quadratic in the selection size, with a Python `session_uid` read per
/// candidate. Measured on 2026-09-03 before this change: restoring 1,024 selected objects took
/// 707 ms. Selection writes do not change layer membership, and the caller still reads the whole
/// selection back afterwards, so one index per restoration is equivalent.
///
/// Non-`Object` tombstones are skipped exactly as the single-token resolver skips them.
fn view_layer_objects_by_uid(
    py: Python<'_>,
    view_layer: &ViewLayer,
) -> Result<HashMap<i64, Object>> {
    let object_type = py
        .import(intern!(py, "bpy.types"))?
        .getattr(intern!(py, "Object"))?;
    let mut by_uid = HashMap::new();
    for candidate in view_layer.objects(py)?.bind(py).try_iter()? {
        let candidate = candidate?;
        if !candidate.is_instance(&object_type)? {
            continue;
        }
        let object: Object = candidate.extract()?;
        by_uid.insert(object.session_uid(py)?, object);
    }
    Ok(by_uid)
}

fn selected_tokens(py: Python<'_>, document_epoch: u64) -> Result<Vec<ObjectToken>> {
    bpy::context_manifest::selected_objects(py)?
        .iter()
        .map(|object| token_for_object(object, py, document_epoch))
        .collect()
}

/// Measurement seam for `BLR-PERF-04`.
///
/// Compiled only under `--cfg blr_perf_probe`. Isolation and restoration are measured as the pair
/// a receiver operator actually performs, without a Blender operator body in the timed region.
/// Returns the number of objects that were selected before isolation.
///
/// # Errors
///
/// Returns the error from isolating the receiver's selection or from restoring the prior object
/// context.
#[cfg(blr_perf_probe)]
pub fn isolate_and_restore(object: &Object, access: SessionAccess<'_, '_>) -> Result<usize> {
    let ReceiverIsolationOutcome {
        view_layer,
        snapshot,
        receiver_token: _token,
        prior_mode: _mode,
        receiver: _receiver,
    } = isolate_receiver_selection(object, access, "perf_probe")?;
    let restored = snapshot.selected.len();
    restore_object_context(access, &view_layer, &snapshot)?;
    Ok(restored)
}

fn restore_selection(
    access: SessionAccess<'_, '_>,
    view_layer: &ViewLayer,
    selected_before: &[ObjectToken],
) -> Result<()> {
    let py = access.checked_python()?;
    let document_epoch = runtime::current_document_epoch()?;
    for token in selected_before {
        ensure_token_epoch(*token, document_epoch)?;
    }
    let selected_before_ids = selected_before.iter().copied().collect::<HashSet<_>>();
    let mut result = Ok(());

    access.ensure_live()?;
    match bpy::context_manifest::selected_objects(py) {
        Ok(current) => {
            for object in current {
                let step = (|| {
                    access.ensure_live()?;
                    let token = token_for_object(&object, py, document_epoch)?;
                    if selected_before_ids.contains(&token) {
                        Ok(())
                    } else {
                        set_selected(py, &object, false, view_layer)
                    }
                })();
                result = python_helpers::finish_with_cleanup(result, step);
            }
        }
        Err(error) => result = Err(error),
    }

    let by_uid = match access.ensure_live() {
        Ok(()) => view_layer_objects_by_uid(py, view_layer),
        Err(error) => Err(error),
    };
    match by_uid {
        Ok(by_uid) => {
            for token in selected_before {
                if let Err(error) = access.ensure_live() {
                    result = python_helpers::finish_with_cleanup(result, Err(error));
                    break;
                }
                let step = by_uid
                    .get(&token.session_uid)
                    .ok_or_else(|| {
                        BlError::ValueError(format!(
                            "object with session_uid {} is not a member of the current view layer",
                            token.session_uid
                        ))
                    })
                    .and_then(|object| set_selected(py, object, true, view_layer));
                result = python_helpers::finish_with_cleanup(result, step);
            }
        }
        Err(error) => result = python_helpers::finish_with_cleanup(result, Err(error)),
    }

    // Blender may accept an individual selection write while still leaving a different final
    // set (for example after an edit-mode resync). Read the whole set back and report the exact
    // mismatch instead of claiming context restoration succeeded.
    let readback = (|| {
        access.ensure_live()?;
        let actual = selected_tokens(py, document_epoch)?;
        let actual_set = actual.iter().copied().collect::<HashSet<_>>();
        if actual.len() != selected_before.len() || actual_set != selected_before_ids {
            return Err(BlError::ValueError(format!(
                "selection restoration mismatch: expected {selected_before_ids:?}, got {actual_set:?}"
            )));
        }
        Ok(())
    })();
    result = python_helpers::finish_with_cleanup(result, readback);
    result
}

fn set_active_object(
    py: Python<'_>,
    view_layer: &ViewLayer,
    active: Option<&Object>,
) -> Result<()> {
    let objects = view_layer.objects(py)?;
    match active {
        Some(active) => objects
            .bind(py)
            .setattr(intern!(py, "active"), active.bind(py))?,
        None => objects.bind(py).setattr(intern!(py, "active"), py.None())?,
    }
    let actual = objects.bind(py).getattr(intern!(py, "active"))?;
    let matches = match active {
        Some(expected) if !actual.is_none() => {
            python_helpers::rna_pointer(&actual)?
                == python_helpers::rna_pointer(expected.bind(py).as_any())?
        }
        None => actual.is_none(),
        Some(_) => false,
    };
    if !matches {
        return Err(BlError::ValueError(
            "active-object setter reported success but readback did not match".to_owned(),
        ));
    }
    Ok(())
}

fn restore_object_context(
    access: SessionAccess<'_, '_>,
    view_layer: &ViewLayer,
    snapshot: &ObjectContextSnapshot,
) -> Result<()> {
    let py = access.checked_python()?;
    let selection = restore_selection(access, view_layer, &snapshot.selected);
    let active = access
        .ensure_live()
        .and_then(|()| restore_active(access, py, view_layer, snapshot.active));
    python_helpers::finish_with_cleanup(selection, active)
}

fn restore_active(
    access: SessionAccess<'_, '_>,
    py: Python<'_>,
    view_layer: &ViewLayer,
    active_before: Option<ObjectToken>,
) -> Result<()> {
    access.ensure_live()?;
    let document_epoch = runtime::current_document_epoch()?;
    let mut result = Ok(());
    let active = match active_before {
        Some(token) => match access
            .ensure_live()
            .and_then(|()| object_from_view_layer(py, view_layer, token, document_epoch))
        {
            Ok(object) => Some(object),
            Err(error) => {
                result = python_helpers::finish_with_cleanup(result, Err(error));
                None
            }
        },
        None => None,
    };
    // Do not replace the active object with an unresolved stale/missing token. Still attempt the
    // `None` case, then always read the result back below so setter and readback failures remain
    // separately visible.
    if active_before.is_none() || active.is_some() {
        let write = access
            .ensure_live()
            .and_then(|()| set_active_object(py, view_layer, active.as_ref()));
        result = python_helpers::finish_with_cleanup(result, write);
    }

    let readback = (|| {
        access.ensure_live()?;
        let actual = bpy::context_manifest::active_object(py)?;
        let actual_token = actual
            .as_ref()
            .map(|object| token_for_object(object, py, document_epoch))
            .transpose()?;
        if actual_token != active_before {
            return Err(BlError::ValueError(format!(
                "active-object restoration mismatch: expected {active_before:?}, got {actual_token:?}"
            )));
        }
        Ok(())
    })();
    python_helpers::finish_with_cleanup(result, readback)
}

fn contains_partial_mutation(error: &BlError) -> bool {
    match error {
        BlError::PartialMutation { .. } => true,
        BlError::PrimaryAndCleanup { primary, cleanup } => {
            contains_partial_mutation(primary) || contains_partial_mutation(cleanup)
        }
        _ => false,
    }
}

fn partial_context_cleanup(operation: &'static str, cleanup: BlError) -> BlError {
    if contains_partial_mutation(&cleanup) {
        cleanup
    } else {
        BlError::PartialMutation {
            operation,
            completed_steps: 0,
            source: Box::new(cleanup),
        }
    }
}

/// Combines a failed context-isolation operation with its restore attempt. If restoration fails,
/// the caller cannot claim the pre-operation selection/active state survived, so the cleanup
/// diagnostic is structural `PartialMutation` while the primary failure remains separately
/// visible in `PrimaryAndCleanup`.
fn finish_isolation_failure<T>(
    operation: &'static str,
    primary: Result<T>,
    restore: Result<()>,
) -> Result<T> {
    match (primary, restore) {
        (primary, Ok(())) => primary,
        (Err(primary), Err(restore)) => python_helpers::finish_with_cleanup(
            Err(primary),
            Err(partial_context_cleanup(operation, restore)),
        ),
        (Ok(_value), Err(restore)) => Err(partial_context_cleanup(operation, restore)),
    }
}

struct ReceiverIsolationOutcome {
    view_layer: ViewLayer,
    snapshot: ObjectContextSnapshot,
    receiver_token: ObjectToken,
    prior_mode: Object_mode,
    receiver: Object,
}

fn isolate_receiver_selection(
    object: &Object,
    access: SessionAccess<'_, '_>,
    operation: &'static str,
) -> Result<ReceiverIsolationOutcome> {
    let py = access.checked_python()?;
    let document_epoch = runtime::current_document_epoch()?;
    let view_layer = bpy::context::view_layer(py)?
        .ok_or_else(|| BlError::ValueError("There is no active view layer".to_owned()))?;
    // Resolve the receiver through the current view layer before any selection or active-object
    // writes. A datablock can exist in `bpy.data.objects` while remaining absent from this layer;
    // isolating first would deselect unrelated objects before reporting that invalid receiver.
    let receiver_token = token_for_object(object, py, document_epoch)?;
    let receiver = object_from_view_layer(py, &view_layer, receiver_token, document_epoch)?;
    let mode_before = receiver.mode(py)?;
    let selected = bpy::context_manifest::selected_objects(py)?;
    let active = bpy::context_manifest::active_object(py)?;
    let selected_tokens = selected
        .iter()
        .map(|selected| token_for_object(selected, py, document_epoch))
        .collect::<Result<Vec<_>>>()?;
    let active_token = active
        .as_ref()
        .map(|active| token_for_object(active, py, document_epoch))
        .transpose()?;
    let snapshot = ObjectContextSnapshot {
        selected: selected_tokens,
        active: active_token,
    };

    let mut setup = Ok(());
    let receiver_selected = snapshot.selected.contains(&receiver_token);
    for (selected, selected_token) in selected.iter().zip(snapshot.selected.iter()) {
        if *selected_token != receiver_token {
            setup = python_helpers::finish_with_cleanup(
                setup,
                set_selected(py, selected, false, &view_layer),
            );
        }
    }
    if !receiver_selected {
        setup = python_helpers::finish_with_cleanup(
            setup,
            set_selected(py, &receiver, true, &view_layer),
        );
    }
    setup = python_helpers::finish_with_cleanup(
        setup,
        set_active_object(py, &view_layer, Some(&receiver)),
    );
    if let Err(error) = setup {
        return finish_isolation_failure(
            operation,
            Err(error),
            restore_object_context(access, &view_layer, &snapshot),
        );
    }

    let postcondition = (|| {
        let isolated = bpy::context_manifest::selected_objects(py)?;
        let isolated_ids = isolated
            .iter()
            .map(|selected| token_for_object(selected, py, document_epoch))
            .collect::<Result<Vec<_>>>()?;
        if isolated_ids.len() != 1 || isolated_ids[0] != receiver_token {
            return Err(BlError::ValueError(
                "failed to isolate the receiver as the sole selected object".to_owned(),
            ));
        }

        let isolated_active = bpy::context_manifest::active_object(py)?
            .ok_or_else(|| BlError::ValueError("isolated receiver is not active".to_owned()))?;
        if token_for_object(&isolated_active, py, document_epoch)? != receiver_token {
            return Err(BlError::ValueError(
                "failed to isolate the receiver as the active object".to_owned(),
            ));
        }
        Ok(())
    })();
    if let Err(error) = postcondition {
        return finish_isolation_failure(
            operation,
            Err(error),
            restore_object_context(access, &view_layer, &snapshot),
        );
    }

    Ok(ReceiverIsolationOutcome {
        view_layer,
        snapshot,
        receiver_token,
        prior_mode: mode_before,
        receiver,
    })
}

fn run_receiver_override_parts<'py, R>(
    object: &Object,
    access: SessionAccess<'_, 'py>,
    operation: impl FnOnce(Python<'py>) -> Result<R>,
) -> Result<(Result<R>, Result<()>)> {
    let py = access.checked_python()?;
    let overrides = python_helpers::single_object_override(py, object.bind(py).as_any())?;
    let mut guard = TempOverride::new(access, &overrides)?;
    let primary = operation(py);
    let cleanup = guard.close(access);
    Ok((primary, cleanup))
}

fn with_receiver_operator<'py, R>(
    object: &Object,
    access: SessionAccess<'_, 'py>,
    operation: impl FnOnce(Python<'py>) -> Result<R>,
) -> Result<R> {
    // A deferred snapshot represents an outstanding context transition. Reject a different
    // receiver before isolating selection or entering a temporary override; both can mutate the
    // process-wide Blender context while the first receiver owns restoration.
    let receiver_token = token_for_access(object, access)?;
    ensure_deferred_mode_receiver(receiver_token)?;
    let ReceiverIsolationOutcome {
        view_layer,
        snapshot,
        receiver_token: _,
        prior_mode: _,
        receiver,
    } = isolate_receiver_selection(object, access, "object.origin_set")?;
    let (primary, override_cleanup) =
        match run_receiver_override_parts(&receiver, access, operation) {
            Ok(parts) => parts,
            Err(error) => {
                return match access.checked_python() {
                    Ok(_) => finish_isolation_failure(
                        "object.origin_set",
                        Err(error),
                        restore_object_context(access, &view_layer, &snapshot),
                    ),
                    Err(integrity) => python_helpers::finish_with_cleanup(
                        Err(error),
                        Err(partial_context_cleanup("object.origin_set", integrity)),
                    ),
                };
            }
        };
    // The operator callback and override exit are retained calls. Either can invalidate safe
    // access, so recheck before restoring process-wide Blender context.
    if let Err(integrity) = access.checked_python() {
        let cleanup = python_helpers::finish_with_cleanup(override_cleanup, Err(integrity))
            .expect_err("a failed integrity check cannot produce successful cleanup");
        let primary =
            primary.map_err(|error| uncertain_mutation_failure("object.origin_set", error));
        return match primary {
            Ok(_) => Err(successful_mutation_cleanup("object.origin_set", cleanup)),
            Err(primary) => python_helpers::finish_with_cleanup(
                Err(primary),
                Err(partial_context_cleanup("object.origin_set", cleanup)),
            ),
        };
    }
    let cleanup = python_helpers::finish_with_cleanup(
        override_cleanup,
        restore_object_context(access, &view_layer, &snapshot),
    );
    let primary = primary.map_err(|error| uncertain_mutation_failure("object.origin_set", error));
    match (primary, cleanup) {
        (Ok(value), Ok(())) => Ok(value),
        (Ok(_value), Err(cleanup)) => {
            Err(successful_mutation_cleanup("object.origin_set", cleanup))
        }
        (Err(primary), Ok(())) => Err(primary),
        (Err(primary), Err(cleanup)) => python_helpers::finish_with_cleanup(
            Err(primary),
            Err(partial_context_cleanup("object.origin_set", cleanup)),
        ),
    }
}

#[cfg(test)]
fn has_mode_context(receiver: ObjectToken) -> Result<bool> {
    Ok(lock_mode_context_snapshots()?.contains_key(&receiver))
}

fn ensure_deferred_mode_receiver(receiver: ObjectToken) -> Result<()> {
    let snapshots = lock_mode_context_snapshots()?;
    let other = snapshots
        .keys()
        .filter(|token| **token != receiver)
        .copied()
        .min_by_key(|token| (token.document_epoch, token.session_uid));
    if let Some(other) = other {
        return Err(BlError::ValueError(format!(
            "cannot change mode for object session_uid {} while object session_uid {} has a deferred context",
            receiver.session_uid, other.session_uid
        )));
    }
    Ok(())
}

fn save_mode_context(receiver: ObjectToken, snapshot: ObjectContextSnapshot) -> Result<()> {
    lock_mode_context_snapshots()?
        .entry(receiver)
        .or_insert(snapshot);
    Ok(())
}

/// Defers `snapshot` to the receiver's eventual Object-mode transition, but only while the document
/// that issued `receiver` is still current. A failed `TempOverride::close` terminally invalidates
/// the runtime and clears every document cache, these snapshots included, before `set_mode` reads
/// the mode back; saving afterwards would resurrect a snapshot for a document that no safe call can
/// reach again. The check is Python-free and runs on the owner thread, so no document transition
/// can interleave between it and the save.
fn defer_mode_context(receiver: ObjectToken, snapshot: ObjectContextSnapshot) -> Result<()> {
    if runtime::current_document_epoch().ok() == Some(receiver.document_epoch) {
        save_mode_context(receiver, snapshot)?;
    }
    Ok(())
}

fn take_mode_context(receiver: ObjectToken) -> Result<Option<ObjectContextSnapshot>> {
    Ok(lock_mode_context_snapshots()?.remove(&receiver))
}

/// Drops every deferred snapshot that either belongs to `receiver` or names it in its saved
/// selection/active context.  The latter matters when Blender removes an object selected by a
/// different receiver: retaining that receiver's snapshot would later try to restore a dead (or
/// pointer-reused) ID.  Compare the epoch-qualified RNA session UID, never the Python wrapper.
pub(super) fn clear_mode_context_for_object(receiver: ObjectToken) -> Result<()> {
    lock_mode_context_snapshots()?.retain(|owner, snapshot| {
        *owner != receiver
            && !snapshot.selected.contains(&receiver)
            && snapshot.active != Some(receiver)
    });
    Ok(())
}

/// Clears every deferred mode snapshot without touching Python. Runtime document transitions and
/// safe collection membership invalidation call this mode-only hook before old Blender IDs can be
/// replaced or leave the current view layer.
pub(super) fn clear_mode_contexts() -> Result<()> {
    lock_mode_context_snapshots()?.clear();
    Ok(())
}

/// Seeds a real lookup and returns its post-transition behavioral assertion.
/// Caller must run in an isolated test process.
#[cfg(test)]
pub(crate) fn document_cache_probe_for_test() -> impl FnOnce() {
    let receiver = ObjectToken {
        document_epoch: 1,
        session_uid: 34,
    };
    let other = ObjectToken {
        session_uid: 35,
        ..receiver
    };
    save_mode_context(
        receiver,
        ObjectContextSnapshot {
            selected: vec![receiver],
            active: Some(receiver),
        },
    )
    .expect("snapshot lock");
    assert!(
        ensure_deferred_mode_receiver(other).is_err(),
        "other receiver is blocked while a mode snapshot is deferred"
    );
    move || {
        assert!(
            take_mode_context(receiver)
                .expect("snapshot lock")
                .is_none(),
            "consuming the receiver snapshot removes its deferred ownership"
        );
        assert!(
            ensure_deferred_mode_receiver(other).is_ok(),
            "another receiver is allowed after snapshot consumption"
        );
    }
}

const MODE_SET_OPERATION: &str = "object.mode_set";

fn uncertain_mutation_failure(operation: &'static str, source: BlError) -> BlError {
    if contains_partial_mutation(&source) {
        source
    } else {
        BlError::PartialMutation {
            operation,
            // The mutating call itself is the uncertain step. No preceding mutation is claimed
            // complete when Blender reports an error or an unverifiable postcondition.
            completed_steps: 0,
            source: Box::new(source),
        }
    }
}

fn partial_mode_failure(source: BlError, completed_steps: usize) -> BlError {
    if contains_partial_mutation(&source) {
        source
    } else {
        BlError::PartialMutation {
            operation: MODE_SET_OPERATION,
            completed_steps,
            source: Box::new(source),
        }
    }
}

fn successful_mutation_cleanup(operation: &'static str, cleanup: BlError) -> BlError {
    // The caller has already run `python_helpers::finish_with_cleanup` over all cleanup steps, preserving its
    // warning and nested diagnostics. Classify the resulting cleanup failure as partial because
    // the mutating operator has already reported success.
    if contains_partial_mutation(&cleanup) {
        cleanup
    } else {
        BlError::PartialMutation {
            operation,
            completed_steps: 1,
            source: Box::new(cleanup),
        }
    }
}

fn finish_mode_set(mode_result: Result<()>, cleanup: Result<()>) -> Result<()> {
    match (mode_result, cleanup) {
        (Ok(()), Ok(())) => Ok(()),
        (Ok(()), Err(cleanup)) => Err(successful_mutation_cleanup(MODE_SET_OPERATION, cleanup)),
        (Err(primary), Ok(())) => Err(primary),
        (Err(primary), Err(cleanup)) => python_helpers::finish_with_cleanup(
            Err(primary),
            Err(partial_context_cleanup(MODE_SET_OPERATION, cleanup)),
        ),
    }
}

fn reconcile_mode_result(
    mode_before: Object_mode,
    requested: Object_mode,
    primary: Result<()>,
    actual: Result<Object_mode>,
) -> (Result<()>, Option<Object_mode>) {
    match actual {
        Ok(actual) => {
            let result = match primary {
                Ok(()) if actual == requested => Ok(()),
                Ok(()) => Err(partial_mode_failure(
                    BlError::ValueError(format!(
                        "object.mode_set reported success but read back mode {actual:?}; requested {requested:?}"
                    )),
                    1,
                )),
                // The operator has already been dispatched after receiver isolation. An error
                // with an unchanged mode is still an uncertain post-dispatch mutation boundary;
                // do not report it as an ordinary preflight failure.
                Err(error) if actual == mode_before => Err(partial_mode_failure(error, 0)),
                Err(error) => Err(partial_mode_failure(error, 0)),
            };
            (result, Some(actual))
        }
        Err(readback) => {
            let (source, completed_steps) = match primary {
                Ok(()) => (readback, 1),
                Err(primary) => (
                    match python_helpers::finish_with_cleanup::<()>(Err(primary), Err(readback)) {
                        Err(error) => error,
                        Ok(()) => unreachable!("two errors cannot combine into success"),
                    },
                    0,
                ),
            };
            (Err(partial_mode_failure(source, completed_steps)), None)
        }
    }
}

pub(super) fn set_active(object: &Object, access: SessionAccess<'_, '_>) -> Result<()> {
    // Active-object assignment mutates the same process-wide context as mode/origin operations.
    // Refuse a different receiver before even resolving the view layer, while another receiver's
    // deferred non-Object snapshot owns restoration.
    let token = token_for_access(object, access)?;
    ensure_deferred_mode_receiver(token)?;
    let py = access.checked_python()?;
    let document_epoch = runtime::current_document_epoch()?;
    let view_layer = bpy::context::view_layer(py)?.ok_or_else(|| {
        BlError::ValueError("There is no view layer in the current context".to_owned())
    })?;
    let token = token_for_object(object, py, document_epoch)?;
    let receiver = object_from_view_layer(py, &view_layer, token, document_epoch)?;
    // `view_layer.objects.active = ...` is a Blender write. A Python exception can be raised
    // after the active object changed, so classify the setter and its exact readback as one
    // irreversible operation. Preflight above proves the receiver is in this view layer before
    // any context mutation.
    transaction::run("object.set_active", |runner| {
        runner.irreversible_step(|| set_active_object(py, &view_layer, Some(&receiver)))?;
        let actual = bpy::context_manifest::active_object(py)?;
        let actual_token = actual
            .as_ref()
            .map(|active| token_for_object(active, py, document_epoch))
            .transpose()?;
        if actual_token != Some(token) {
            return Err(BlError::ValueError(format!(
                "active-object setter reported success but read back {actual_token:?}; expected {token:?}"
            )));
        }
        Ok(())
    })
}

pub(super) fn set_mode(
    object: &Object,
    access: SessionAccess<'_, '_>,
    mode: Object_mode,
) -> Result<()> {
    let receiver_token = token_for_access(object, access)?;
    // A deferred snapshot represents an outstanding context transition. Refuse a different
    // receiver before isolation writes, because Blender's multi-object edit state has no safe
    // LIFO restoration semantics for two independent receivers.
    ensure_deferred_mode_receiver(receiver_token)?;
    let py = access.checked_python()?;
    let ReceiverIsolationOutcome {
        view_layer,
        snapshot: context_before,
        receiver_token: isolated_receiver_token,
        prior_mode: mode_before,
        receiver,
    } = isolate_receiver_selection(object, access, MODE_SET_OPERATION)?;
    let operation = run_receiver_override_parts(&receiver, access, |py| {
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "mode"), mode.as_py_name())?;
        kwargs.set_item(intern!(py, "toggle"), false)?;
        bpy::ops_call_neutral(py, "object", "mode_set", &kwargs)
            .map(|_| ())
            .map_err(|error| error::operator_execution_error(MODE_SET_OPERATION, error))
    });

    match operation {
        Err(error) => match access.checked_python() {
            Ok(_) => finish_isolation_failure(
                MODE_SET_OPERATION,
                Err(error),
                restore_object_context(access, &view_layer, &context_before),
            ),
            Err(integrity) => python_helpers::finish_with_cleanup(
                Err(error),
                Err(partial_context_cleanup(MODE_SET_OPERATION, integrity)),
            ),
        },
        Ok((Err(primary), override_cleanup)) => {
            // `TempOverride::close` may invalidate the session. A checked borrow after the
            // retained operator callback is the last safe point before mode readback and context
            // restoration; never touch Blender after it fails.
            if let Err(integrity) = access.checked_python() {
                let cleanup = python_helpers::finish_with_cleanup(override_cleanup, Err(integrity))
                    .expect_err("a failed integrity check cannot produce successful cleanup");
                let primary = python_helpers::finish_with_cleanup::<()>(Err(primary), Err(cleanup))
                    .expect_err("a failed mode operator or integrity check cannot succeed");
                return finish_mode_set(Err(partial_mode_failure(primary, 0)), Ok(()));
            }
            let (mode_result, actual_mode) = reconcile_mode_result(
                mode_before,
                mode,
                Err(primary),
                receiver.mode(py).map_err(Into::into),
            );
            let context_cleanup = restore_mode_context_after_transition(
                access,
                &view_layer,
                isolated_receiver_token,
                context_before,
                actual_mode,
            );
            let cleanup = python_helpers::finish_with_cleanup(override_cleanup, context_cleanup);
            finish_mode_set(mode_result, cleanup)
        }
        Ok((Ok(()), override_cleanup)) => {
            // The override exit callback can poison the runtime after the operator returns.
            // Do not continue with mode readback or context restoration in that state.
            if let Err(integrity) = access.checked_python() {
                let cleanup = python_helpers::finish_with_cleanup(override_cleanup, Err(integrity))
                    .expect_err("a failed integrity check cannot produce successful cleanup");
                return finish_mode_set(
                    Err(successful_mutation_cleanup(MODE_SET_OPERATION, cleanup)),
                    Ok(()),
                );
            }
            let (mode_result, actual_mode) = reconcile_mode_result(
                mode_before,
                mode,
                Ok(()),
                receiver.mode(py).map_err(Into::into),
            );
            let context_cleanup = restore_mode_context_after_transition(
                access,
                &view_layer,
                isolated_receiver_token,
                context_before,
                actual_mode,
            );
            let cleanup = python_helpers::finish_with_cleanup(override_cleanup, context_cleanup);
            finish_mode_set(mode_result, cleanup)
        }
    }
}

fn restore_mode_context_after_transition(
    access: SessionAccess<'_, '_>,
    view_layer: &ViewLayer,
    receiver_token: ObjectToken,
    context_before: ObjectContextSnapshot,
    actual_mode: Option<Object_mode>,
) -> Result<()> {
    match actual_mode {
        Some(Object_mode::Object) | None => {
            // Consume deferred state before restoring; failed cleanup must not leave it reusable.
            take_mode_context(receiver_token).and_then(|snapshot| {
                restore_object_context(access, view_layer, &snapshot.unwrap_or(context_before))
            })
        }
        // Preserve the original context until this receiver returns to Object mode.
        Some(_) => defer_mode_context(receiver_token, context_before),
    }
}

pub(super) fn set_origin(
    object: &Object,
    access: SessionAccess<'_, '_>,
    r#type: OriginType,
    center: OriginCenter,
) -> Result<()> {
    with_receiver_operator(object, access, |py| {
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "type"), r#type)?;
        kwargs.set_item(intern!(py, "center"), center)?;
        bpy::ops_call_neutral(py, "object", "origin_set", &kwargs)
            .map(|_| ())
            .map_err(|error| error::operator_execution_error("object.origin_set", error))
    })
}

pub(super) fn force_object_mode(access: SessionAccess<'_, '_>) -> Result<()> {
    if let Some(object) = bpy::context_manifest::active_object(access.checked_python()?)? {
        set_mode(&object, access, Object_mode::Object)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::BlenderSession;
    use crate::utils::{test_child, test_tracing};
    use blr_sys::PyTypeMarker;
    use std::ffi::CString;
    use std::{env, result, thread};

    fn test_guard() -> MutexGuard<'static, ()> {
        static TEST_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        TEST_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .expect("context tests lock must not be poisoned")
    }

    #[test]
    fn mode_snapshot_is_keyed_by_document_epoch_and_session_uid() {
        let _guard = test_guard();
        let token = ObjectToken {
            document_epoch: 4,
            session_uid: 12,
        };
        let same_uid_new_epoch = ObjectToken {
            document_epoch: 5,
            session_uid: 12,
        };

        save_mode_context(
            token,
            ObjectContextSnapshot {
                selected: vec![token],
                active: Some(token),
            },
        )
        .expect("snapshot lock");
        assert!(
            take_mode_context(token).expect("snapshot lock").is_some(),
            "snapshot lookup uses the complete object token"
        );
        assert!(
            take_mode_context(same_uid_new_epoch)
                .expect("snapshot lock")
                .is_none(),
            "same session UID in another document epoch must not match the snapshot"
        );
    }

    #[test]
    fn mode_snapshot_is_consumed_before_restore_attempt() {
        let _guard = test_guard();
        let token = ObjectToken {
            document_epoch: 8,
            session_uid: 21,
        };
        save_mode_context(
            token,
            ObjectContextSnapshot {
                selected: vec![],
                active: None,
            },
        )
        .expect("snapshot lock");

        let consumed = take_mode_context(token)
            .expect("snapshot lock")
            .expect("snapshot must be present");
        assert_eq!(
            consumed.selected,
            [] as [ObjectToken; 0],
            "the consumed snapshot retains its empty selection"
        );
        assert!(
            take_mode_context(token).expect("snapshot lock").is_none(),
            "snapshot is consumed before restoration starts"
        );
    }

    #[test]
    fn deleting_a_token_drops_only_its_snapshot() {
        let _guard = test_guard();
        let deleted = ObjectToken {
            document_epoch: 10,
            session_uid: 41,
        };
        let retained = ObjectToken {
            document_epoch: 10,
            session_uid: 42,
        };
        save_mode_context(
            deleted,
            ObjectContextSnapshot {
                selected: vec![],
                active: None,
            },
        )
        .expect("snapshot lock");
        save_mode_context(
            retained,
            ObjectContextSnapshot {
                selected: vec![],
                active: None,
            },
        )
        .expect("snapshot lock");

        clear_mode_context_for_object(deleted).expect("snapshot lock");
        assert!(
            take_mode_context(deleted).expect("snapshot lock").is_none(),
            "deleting an object drops its own deferred snapshot"
        );
        assert!(
            take_mode_context(retained)
                .expect("snapshot lock")
                .is_some(),
            "deleting one object preserves snapshots for unrelated objects"
        );
    }

    #[test]
    fn removing_a_token_drops_snapshots_that_reference_it() {
        let _guard = test_guard();
        clear_mode_contexts().expect("snapshot lock");
        let removed = ObjectToken {
            document_epoch: 10,
            session_uid: 43,
        };
        let selected_reference = ObjectToken {
            document_epoch: 10,
            session_uid: 44,
        };
        let active_reference = ObjectToken {
            document_epoch: 10,
            session_uid: 45,
        };
        let unrelated = ObjectToken {
            document_epoch: 10,
            session_uid: 46,
        };

        save_mode_context(
            selected_reference,
            ObjectContextSnapshot {
                selected: vec![selected_reference, removed],
                active: Some(selected_reference),
            },
        )
        .expect("snapshot lock");
        save_mode_context(
            active_reference,
            ObjectContextSnapshot {
                selected: vec![active_reference],
                active: Some(removed),
            },
        )
        .expect("snapshot lock");
        save_mode_context(
            unrelated,
            ObjectContextSnapshot {
                selected: vec![unrelated],
                active: Some(unrelated),
            },
        )
        .expect("snapshot lock");

        clear_mode_context_for_object(removed).expect("snapshot lock");
        assert!(
            take_mode_context(selected_reference)
                .expect("snapshot lock")
                .is_none(),
            "removed object reference invalidates snapshots that selected it"
        );
        assert!(
            take_mode_context(active_reference)
                .expect("snapshot lock")
                .is_none(),
            "removed object reference invalidates snapshots where it was active"
        );
        assert!(
            take_mode_context(unrelated)
                .expect("snapshot lock")
                .is_some(),
            "removing one object preserves snapshots that do not reference it"
        );
        clear_mode_contexts().expect("snapshot lock");
    }

    #[test]
    fn clearing_mode_context_discards_every_snapshot_idempotently() {
        let _guard = test_guard();
        let first = ObjectToken {
            document_epoch: 9,
            session_uid: 31,
        };
        let second = ObjectToken {
            document_epoch: 9,
            session_uid: 32,
        };
        save_mode_context(
            first,
            ObjectContextSnapshot {
                selected: vec![],
                active: None,
            },
        )
        .expect("snapshot lock");
        save_mode_context(
            second,
            ObjectContextSnapshot {
                selected: vec![],
                active: None,
            },
        )
        .expect("snapshot lock");

        clear_mode_contexts().expect("snapshot lock");
        clear_mode_contexts().expect("snapshot lock");
        assert!(
            take_mode_context(first).expect("snapshot lock").is_none(),
            "clearing mode contexts removes the first snapshot"
        );
        assert!(
            take_mode_context(second).expect("snapshot lock").is_none(),
            "clearing mode contexts removes the second snapshot"
        );
    }

    #[test]
    fn deferred_mode_context_rejects_a_second_receiver_before_isolation() {
        let _guard = test_guard();
        clear_mode_contexts().expect("snapshot lock");
        let first = ObjectToken {
            document_epoch: 11,
            session_uid: 51,
        };
        let second = ObjectToken {
            document_epoch: 11,
            session_uid: 52,
        };
        save_mode_context(
            first,
            ObjectContextSnapshot {
                selected: vec![],
                active: None,
            },
        )
        .expect("snapshot lock");

        let error = ensure_deferred_mode_receiver(second)
            .expect_err("a second receiver cannot nest a deferred mode context");
        assert!(
            matches!(error, BlError::ValueError(message) if message.contains("session_uid 51")),
            "second receiver error identifies the existing deferred owner"
        );
        assert!(
            has_mode_context(first).expect("snapshot lock"),
            "rejected nesting preserves the original deferred snapshot"
        );
        clear_mode_contexts().expect("snapshot lock");
    }

    #[test]
    fn poisoned_mode_snapshot_fails_preflight_before_context_mutation() {
        const CHILD: &str = "BLR_MODE_SNAPSHOT_POISON_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::objects::object::context::tests::poisoned_mode_snapshot_fails_preflight_before_context_mutation",
                CHILD,
                "1",
            );
            return;
        }

        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_receiver_context_fake(py)?;
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let bpy = py.import(intern!(py, "bpy"))?;
            let context = bpy.getattr(intern!(py, "context"))?;
            let receiver = Object::__from_obj(bpy.getattr(intern!(py, "receiver"))?.unbind());

            context.call_method1(intern!(py, "reset"), ("both",))?;
            let poisoner = thread::spawn(|| {
                let _snapshots = mode_context_snapshots().lock().expect("initial lock");
                panic!("poison deferred mode snapshots");
            });
            assert!(poisoner.join().is_err(), "poisoning thread must panic");

            let error = set_origin(
                &receiver,
                access,
                OriginType::OriginGeometry,
                OriginCenter::Median,
            )
            .expect_err("poisoned deferred state must reject context work");
            assert!(
                matches!(error, BlError::DependencyError(_)),
                "poisoned snapshot lock is reported as a dependency failure"
            );
            assert!(
                access.ensure_live().is_err(),
                "poison must invalidate runtime"
            );
            assert_eq!(
                context
                    .getattr(intern!(py, "select_set_calls"))?
                    .extract::<usize>()?,
                0,
                "poisoned preflight must not change object selection"
            );
            assert_eq!(
                context
                    .getattr(intern!(py, "active_set_calls"))?
                    .extract::<usize>()?,
                0,
                "poisoned preflight must not change active object"
            );
            Ok(())
        })
        .expect("poisoned mode snapshot regression must complete");
    }

    #[test]
    fn isolation_restore_failure_is_partial_and_preserves_both_errors() {
        let error = finish_isolation_failure(
            MODE_SET_OPERATION,
            Err::<(), _>(BlError::ValueError("isolation setup failed".to_owned())),
            Err(BlError::ValueError("context restore failed".to_owned())),
        )
        .expect_err("a failed restore must not look like an ordinary error");

        match error {
            BlError::PrimaryAndCleanup { primary, cleanup } => {
                assert!(
                    matches!(
                        *primary,
                        BlError::ValueError(message) if message == "isolation setup failed"
                    ),
                    "isolation failure preserves the primary error"
                );
                assert!(
                    matches!(
                        *cleanup,
                        BlError::PartialMutation {
                            operation: MODE_SET_OPERATION,
                            completed_steps: 0,
                            source,
                        } if matches!(&*source, BlError::ValueError(message) if message == "context restore failed")
                    ),
                    "isolation failure wraps restoration error as a partial mutation"
                );
            }
            other => panic!("expected dual diagnostics with partial cleanup, got {other:?}"),
        }
    }

    #[test]
    fn mode_failure_with_context_cleanup_failure_is_partial_and_preserves_both_errors() {
        let error = finish_mode_set(
            Err(BlError::ValueError("mode operator rejected".to_owned())),
            Err(BlError::ValueError("context restore failed".to_owned())),
        )
        .expect_err("context cleanup failure after isolation must be structural");

        match error {
            BlError::PrimaryAndCleanup { primary, cleanup } => {
                assert!(
                    matches!(
                        *primary,
                        BlError::ValueError(message) if message == "mode operator rejected"
                    ),
                    "mode failure preserves the operator error"
                );
                assert!(
                    matches!(
                        *cleanup,
                        BlError::PartialMutation {
                            operation: MODE_SET_OPERATION,
                            completed_steps: 0,
                            source,
                        } if matches!(&*source, BlError::ValueError(message) if message == "context restore failed")
                    ),
                    "mode failure wraps context cleanup error as a partial mutation"
                );
            }
            other => panic!("expected dual diagnostics with partial cleanup, got {other:?}"),
        }
    }

    #[test]
    fn existing_partial_cleanup_is_not_wrapped_again() {
        let existing = BlError::PartialMutation {
            operation: "context restore",
            completed_steps: 0,
            source: Box::new(BlError::ValueError("restore mismatch".to_owned())),
        };
        let error = finish_mode_set(
            Err(BlError::ValueError("mode operator rejected".to_owned())),
            Err(existing),
        )
        .expect_err("existing partial cleanup must still fail");

        assert!(
            matches!(
                error,
                BlError::PrimaryAndCleanup { cleanup, .. }
                    if matches!(*cleanup, BlError::PartialMutation {
                        operation: "context restore",
                        completed_steps: 0,
                        ..
                    })
            ),
            "an existing partial cleanup remains the cleanup error"
        );
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one table of mode-reconciliation outcomes reads clearest as a single sequence"
    )]
    fn mode_reconciliation_marks_changed_error_as_partial_and_accepts_exact_success() {
        let exact = reconcile_mode_result(
            Object_mode::Object,
            Object_mode::Edit,
            Ok(()),
            Ok(Object_mode::Edit),
        );
        assert!(
            matches!(exact, (Ok(()), Some(Object_mode::Edit))),
            "successful mode operation confirms the requested mode"
        );

        let changed_error = reconcile_mode_result(
            Object_mode::Object,
            Object_mode::Edit,
            Err(BlError::ValueError("operator status rejected".to_owned())),
            Ok(Object_mode::Edit),
        );
        assert!(
            matches!(
                changed_error,
                (
                    Err(BlError::PartialMutation {
                        operation: "object.mode_set",
                        completed_steps: 0,
                        ..
                    }),
                    Some(Object_mode::Edit)
                )
            ),
            "changed mode plus operator error is reported as an uncertain mutation"
        );

        let unchanged_error = reconcile_mode_result(
            Object_mode::Object,
            Object_mode::Edit,
            Err(BlError::ValueError("operator status rejected".to_owned())),
            Ok(Object_mode::Object),
        );
        assert!(
            matches!(
                unchanged_error,
                (
                    Err(BlError::PartialMutation {
                        operation: "object.mode_set",
                        completed_steps: 0,
                        source,
                    }),
                    Some(Object_mode::Object)
                ) if matches!(&*source, BlError::ValueError(message) if message == "operator status rejected")
            ),
            "unchanged mode preserves the operator error as an uncertain mutation"
        );

        let successful_readback_failure = reconcile_mode_result(
            Object_mode::Object,
            Object_mode::Edit,
            Ok(()),
            Err(BlError::ValueError("mode readback failed".to_owned())),
        );
        assert!(
            matches!(
                successful_readback_failure,
                (
                    Err(BlError::PartialMutation {
                        operation: "object.mode_set",
                        completed_steps: 1,
                        ..
                    }),
                    None
                )
            ),
            "mode readback failure after operator success reports a completed mutation"
        );

        let cleanup_after_success = finish_mode_set(
            Ok(()),
            Err(BlError::ValueError("override exit failed".to_owned())),
        )
        .expect_err("successful mode mutation with failed cleanup is partial");
        assert!(
            matches!(
                cleanup_after_success,
                BlError::PartialMutation {
                    operation: "object.mode_set",
                    completed_steps: 1,
                    ..
                }
            ),
            "failed override cleanup after mode change reports partial mutation"
        );

        let origin_cleanup = successful_mutation_cleanup(
            "object.origin_set",
            BlError::ValueError("context restore failed".to_owned()),
        );
        assert!(
            matches!(
                origin_cleanup,
                BlError::PartialMutation {
                    operation: "object.origin_set",
                    completed_steps: 1,
                    ..
                }
            ),
            "failed origin context cleanup reports partial mutation after origin change"
        );
        let existing_partial = BlError::PartialMutation {
            operation: "existing.operation",
            completed_steps: 7,
            source: Box::new(BlError::ValueError("already partial".to_owned())),
        };
        let preserved_partial = successful_mutation_cleanup("object.origin_set", existing_partial);
        assert!(
            matches!(
                preserved_partial,
                BlError::PartialMutation {
                    operation: "existing.operation",
                    completed_steps: 7,
                    ..
                }
            ),
            "existing partial mutation details survive cleanup handling"
        );
        let origin_failure = uncertain_mutation_failure(
            "object.origin_set",
            BlError::ValueError("operator status rejected".to_owned()),
        );
        assert!(
            matches!(
                origin_failure,
                BlError::PartialMutation {
                    operation: "object.origin_set",
                    completed_steps: 0,
                    ..
                }
            ),
            "origin operator failure is reported as an uncertain mutation"
        );
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one fake context fixture exercises every selection and active setter failure"
    )]
    fn selection_and_active_setters_report_failures_after_mutating_fake_context() -> Result<()> {
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let source = CString::new(
                r"class FakeObject:
    def __init__(self):
        self.selected = False
        self.fail_select = False
        self.fail_select_readback = False
        self.pointer = 101

    def as_pointer(self):
        return self.pointer

    def select_set(self, *, state, view_layer):
        self.selected = state
        if self.fail_select:
            raise RuntimeError('injected select_set failure after write')

    def select_get(self, *, view_layer):
        if self.fail_select_readback:
            return not self.selected
        return self.selected

class FakeObjects:
    def __init__(self):
        self._active = None
        self.fail_active = False
        self.forced_readback = None

    @property
    def active(self):
        if self.forced_readback is not None:
            return self.forced_readback
        return self._active

    @active.setter
    def active(self, value):
        self._active = value
        if self.fail_active:
            raise RuntimeError('injected active setter failure after write')

class FakeViewLayer:
    def __init__(self):
        self.objects = FakeObjects()
",
            )
            .expect("fake context source has no interior NUL");
            let module = PyModule::from_code(
                py,
                source.as_c_str(),
                c"context_setter_failures.py",
                c"context_setter_failures",
            )?;
            let object_py = module.getattr(intern!(py, "FakeObject"))?.call0()?;
            let view_layer_py = module.getattr(intern!(py, "FakeViewLayer"))?.call0()?;
            let object = Object::__from_obj(object_py.unbind());
            let view_layer = ViewLayer::__from_obj(view_layer_py.unbind());

            object.bind(py).setattr(intern!(py, "fail_select"), true)?;
            let selection_error = set_selected(py, &object, true, &view_layer)
                .expect_err("a select_set failure after mutation must be visible");
            assert!(
                matches!(selection_error, BlError::PyError(_)),
                "selection write failure remains visible after mutation"
            );
            assert!(
                object
                    .bind(py)
                    .getattr(intern!(py, "selected"))?
                    .extract::<bool>()?,
                "failed selection write may already have changed the object's selected state"
            );

            object.bind(py).setattr(intern!(py, "fail_select"), false)?;
            set_selected(py, &object, false, &view_layer)?;
            assert!(
                !object
                    .bind(py)
                    .getattr(intern!(py, "selected"))?
                    .extract::<bool>()?,
                "successful deselection updates the object's selected state"
            );

            object
                .bind(py)
                .setattr(intern!(py, "fail_select_readback"), true)?;
            let selection_readback_error = set_selected(py, &object, true, &view_layer)
                .expect_err("a selection readback mismatch must be visible");
            assert!(
                matches!(
                    selection_readback_error,
                    BlError::ValueError(message) if message.contains("selection setter")
                ),
                "selection readback mismatch is returned as a value error"
            );
            object
                .bind(py)
                .setattr(intern!(py, "fail_select_readback"), false)?;

            let objects = view_layer.objects(py)?;
            objects.bind(py).setattr(intern!(py, "fail_active"), true)?;
            let active_error = transaction::run("object.set_active", |runner| {
                runner.irreversible_step(|| set_active_object(py, &view_layer, Some(&object)))?;
                Ok(())
            })
            .expect_err("an active setter failure after mutation must be visible");
            assert!(
                matches!(
                    active_error,
                    BlError::PartialMutation {
                        operation: "object.set_active",
                        completed_steps: 0,
                        source,
                    } if matches!(&*source, BlError::PyError(_))
                ),
                "active write failure is reported as a partial mutation"
            );
            let active = objects.bind(py).getattr(intern!(py, "active"))?;
            assert_eq!(python_helpers::rna_pointer(&active)?, 101);

            objects
                .bind(py)
                .setattr(intern!(py, "fail_active"), false)?;
            let other_py = module.getattr(intern!(py, "FakeObject"))?.call0()?;
            other_py.setattr(intern!(py, "pointer"), 202)?;
            objects
                .bind(py)
                .setattr(intern!(py, "forced_readback"), &other_py)?;
            let active_readback_error = set_active_object(py, &view_layer, Some(&object))
                .expect_err("an active readback mismatch must be visible");
            assert!(
                matches!(
                    active_readback_error,
                    BlError::ValueError(message) if message.contains("active-object setter")
                ),
                "active readback mismatch is returned as a value error"
            );
            objects
                .bind(py)
                .setattr(intern!(py, "forced_readback"), py.None())?;
            set_active_object(py, &view_layer, Some(&object))?;
            let active = objects.bind(py).getattr(intern!(py, "active"))?;
            assert_eq!(python_helpers::rna_pointer(&active)?, 101);
            set_active_object(py, &view_layer, None)?;
            assert!(
                objects.bind(py).getattr(intern!(py, "active"))?.is_none(),
                "clearing active object reads back as no active object"
            );
            Ok(())
        })
    }

    /// Installs a complete context/override/operator fake so production receiver isolation is
    /// exercised without depending on Blender. Each fault is one-shot: restoration can run after
    /// the injected failure and must leave the original selected set and active object intact.
    #[expect(
        clippy::too_many_lines,
        reason = "the embedded Python fake is one self-contained source literal"
    )]
    fn install_receiver_context_fake(py: Python<'_>) -> Result<()> {
        let source = CString::new(
            r"import sys, types

fake_bpy = types.ModuleType('bpy')
fake_bpy.__path__ = []
fake_bpy.app = types.SimpleNamespace()
fake_bpy.app.version = (5, 2, 2)
fake_bpy.app.handlers = types.SimpleNamespace()
fake_bpy.app.handlers.load_pre = []
fake_bpy.app.handlers.load_post = []
fake_bpy.app.handlers.load_post_fail = []
def persistent(callback):
    callback._bpy_persistent = None
    return callback
fake_bpy.app.handlers.persistent = persistent

class FakeObject:
    def __init__(self, session_uid, pointer):
        self.session_uid = session_uid
        self.pointer = pointer
        self._mode = 'OBJECT'
        self.mode_reads = 0
        self.selected = False

    @property
    def mode(self):
        self.mode_reads += 1
        return self._mode

    def as_pointer(self):
        return self.pointer

    def select_set(self, *, state, view_layer):
        fake_bpy.context.select_set_calls += 1
        self.selected = state
        context = fake_bpy.context
        if (not state and context.fail_select_false) or (state and context.fail_select_true):
            if not state:
                context.fail_select_false = False
            else:
                context.fail_select_true = False
            raise RuntimeError('injected selection setter failure after write')

    def select_get(self, *, view_layer):
        context = fake_bpy.context
        if self.selected and context.fail_select_true_readback:
            context.fail_select_true_readback = False
            return False
        if not self.selected and context.fail_select_false_readback:
            context.fail_select_false_readback = False
            return True
        return self.selected

class FakeObjects:
    def __init__(self, context):
        self.context = context
        self.items = []
        self._active = None

    def __iter__(self):
        return iter(self.items)

    @property
    def active(self):
        if self.context.fail_active_readback and self._active is self.context.receiver:
            self.context.fail_active_readback = False
            return self.context.other
        return self._active

    @active.setter
    def active(self, value):
        self.context.active_set_calls += 1
        self._active = value
        if value is self.context.receiver and self.context.fail_postcondition:
            self.context.fail_postcondition = False
            self.context.postcondition_pending = True
        if self.context.fail_active_write:
            self.context.fail_active_write = False
            raise RuntimeError('injected active setter failure after write')
        if value is self.context.other and self.context.fail_restore_active:
            self.context.fail_restore_active = False
            raise RuntimeError('injected active restoration failure after write')

class FakeViewLayer:
    def __init__(self, context):
        self.objects = FakeObjects(context)

class FakeOverride:
    def __init__(self, context):
        self.context = context

    def __enter__(self):
        self.context.enter_calls += 1
        if self.context.fail_enter:
            self.context.fail_enter = False
            raise RuntimeError('injected override enter failure')
        return self

    def __exit__(self, exc_type, exc_value, traceback):
        self.context.exit_calls += 1
        if self.context.fail_exit:
            self.context.fail_exit = False
            raise RuntimeError('injected override exit failure')

class FakeContext:
    def __init__(self):
        self.receiver = FakeObject(101, 1001)
        self.other = FakeObject(202, 2002)
        self.extra = FakeObject(303, 3003)
        self.view_layer = FakeViewLayer(self)
        self.view_layer.objects.items = [self.receiver, self.other, self.extra]
        self.reset('both')

    @property
    def selected_objects(self):
        selected = [object for object in self.view_layer.objects.items if object.selected]
        if self.postcondition_pending:
            self.postcondition_pending = False
            return selected + [self.extra]
        return selected

    @property
    def active_object(self):
        return self.view_layer.objects.active

    def temp_override(self, **kwargs):
        return FakeOverride(self)

    def reset(self, selection):
        self.fail_select_false = False
        self.fail_select_true = False
        self.fail_select_false_readback = False
        self.fail_select_true_readback = False
        self.fail_active_write = False
        self.fail_active_readback = False
        self.fail_restore_active = False
        self.fail_postcondition = False
        self.fail_enter = False
        self.fail_exit = False
        self.fail_operator = False
        self.fail_mode = False
        self.postcondition_pending = False
        self.enter_calls = 0
        self.exit_calls = 0
        self.operator_calls = 0
        self.mode_calls = 0
        self.active_set_calls = 0
        self.select_set_calls = 0
        self.receiver.mode_reads = 0
        self.receiver._mode = 'OBJECT'
        self.other.mode_reads = 0
        self.other._mode = 'OBJECT'
        self.extra.mode_reads = 0
        self.extra._mode = 'OBJECT'
        self.receiver.selected = selection in ('receiver', 'both')
        self.other.selected = selection in ('other', 'both')
        self.extra.selected = False
        self.view_layer.objects._active = self.other

class FakeObjectOps:
    def mode_set(self, **kwargs):
        fake_bpy.context.mode_calls += 1
        requested = kwargs['mode']
        if fake_bpy.context.fail_mode:
            fake_bpy.context.fail_mode = False
            raise RuntimeError('injected unchanged mode operator failure')
        fake_bpy.context.receiver._mode = requested
        return {'FINISHED'}

    def origin_set(self, **kwargs):
        fake_bpy.context.operator_calls += 1
        if fake_bpy.context.fail_operator:
            fake_bpy.context.fail_operator = False
            raise RuntimeError('injected origin operator failure')
        return {'FINISHED'}

fake_bpy.context = FakeContext()
fake_bpy.ops = types.SimpleNamespace(object=FakeObjectOps())
fake_bpy.receiver = fake_bpy.context.receiver
fake_bpy.other = fake_bpy.context.other
fake_bpy.extra = fake_bpy.context.extra
fake_types = types.ModuleType('bpy.types')
fake_types.Context = FakeContext
fake_types.ViewLayer = FakeViewLayer
fake_types.Object = FakeObject
fake_bpy.types = fake_types
sys.modules['bpy'] = fake_bpy
sys.modules['bpy.types'] = fake_types
",
        )
        .expect("receiver context fake source has no interior NUL");
        py.run(source.as_c_str(), None, None)?;
        Ok(())
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "the receiver fault matrix runs each injected fault against one shared fake"
    )]
    fn production_receiver_context_faults_restore_exactly_and_retain_dual_errors() {
        const CHILD: &str = "BLR_CONTEXT_FAULT_MATRIX_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::objects::object::context::tests::production_receiver_context_faults_restore_exactly_and_retain_dual_errors",
                CHILD,
                "1",
            );
            return;
        }

        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_receiver_context_fake(py)?;
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let bpy = py.import(intern!(py, "bpy"))?;
            let context = bpy.getattr(intern!(py, "context"))?;
            let receiver = Object::__from_obj(bpy.getattr(intern!(py, "receiver"))?.unbind());
            let other = Object::__from_obj(bpy.getattr(intern!(py, "other"))?.unbind());

            let reset = |selection: &str| -> Result<()> {
                context.call_method1(intern!(py, "reset"), (selection,))?;
                Ok(())
            };
            let set_flag = |name: &str| -> Result<()> {
                context.setattr(name, true)?;
                Ok(())
            };
            let assert_context = |selected_uids: &[i64], active_uid: i64| -> Result<()> {
                let selected = bpy::context_manifest::selected_objects(py)?;
                let actual_selected = selected
                    .iter()
                    .map(|object| object.session_uid(py))
                    .collect::<result::Result<Vec<_>, _>>()?;
                assert_eq!(actual_selected, selected_uids);
                let active = bpy::context_manifest::active_object(py)?
                    .ok_or_else(|| BlError::ValueError("fake context lost active object".to_owned()))?;
                assert_eq!(active.session_uid(py)?, active_uid);
                Ok(())
            };
            let invoke_origin = || {
                set_origin(
                    &receiver,
                    access,
                    OriginType::OriginGeometry,
                    OriginCenter::Median,
                )
            };

            // The production entry points must reject a second receiver before any context write.
            reset("both")?;
            let owner = token_for_access(&other, access)?;
            save_mode_context(
                owner,
                ObjectContextSnapshot {
                    selected: vec![],
                    active: None,
                },
            )
            .expect("deferred mode snapshot lock must be available");
            let origin_error = invoke_origin().expect_err("deferred owner must block origin_set");
            assert!(matches!(origin_error, BlError::ValueError(message) if message.contains("deferred context")), "origin operation rejects a receiver owned by another deferred context");
            assert_context(&[101, 202], 202)?;
            let active_error = set_active(&receiver, access)
                .expect_err("deferred owner must block active assignment");
            assert!(matches!(active_error, BlError::ValueError(message) if message.contains("deferred context")), "active assignment rejects a receiver owned by another deferred context");
            assert_context(&[101, 202], 202)?;
            assert_eq!(context.getattr(intern!(py, "operator_calls"))?.extract::<usize>()?, 0);
            clear_mode_contexts()?;

            // A dispatched mode operator which reports an error without changing the mode is
            // still an uncertain mutation boundary, even though the mode readback is unchanged.
            reset("both")?;
            set_flag("fail_mode")?;
            let unchanged_mode_error = set_mode(&receiver, access, Object_mode::Edit)
                .expect_err("unchanged mode operator failure must fail");
            assert!(unchanged_mode_error
                .to_string()
                .contains("injected unchanged mode operator failure"), "unchanged mode operator fault remains in the returned error");
            assert!(matches!(
                &unchanged_mode_error,
                BlError::PartialMutation {
                    operation: "object.mode_set",
                    completed_steps: 0,
                    source,
                } if matches!(&**source, BlError::PyError(_))
            ), "unchanged mode operator fault is preserved as an uncertain mutation: {unchanged_mode_error:?}");
            assert_context(&[101, 202], 202)?;

            // Every selection setter direction and readback path runs through production
            // isolation; the one-shot fault leaves restoration available for the cleanup pass.
            for (selection, flag, expected) in [
                ("both", "fail_select_false", &[101, 202][..]),
                ("other", "fail_select_true", &[202][..]),
                ("both", "fail_select_false_readback", &[101, 202][..]),
                ("other", "fail_select_true_readback", &[202][..]),
            ] {
                reset(selection)?;
                set_flag(flag)?;
                drop(invoke_origin().expect_err("selection fault must fail origin_set"));
                assert_context(expected, 202)?;
            }

            // Active writes and readbacks are likewise exercised by real receiver isolation.
            for flag in ["fail_active_write", "fail_active_readback"] {
                reset("both")?;
                set_flag(flag)?;
                let active_error = set_active(&receiver, access)
                    .expect_err("production active setter fault must fail");
                assert!(matches!(
                    active_error,
                    BlError::PartialMutation {
                        operation: "object.set_active",
                        completed_steps: 0,
                        ..
                    }
                ), "production active setter failure reports an uncertain mutation");
                assert_context(&[101, 202], 101)?;

                reset("both")?;
                set_flag(flag)?;
                assert!(context.getattr(flag)?.extract::<bool>()?, "active fault injection is armed before origin operation");
                drop(invoke_origin().expect_err("active fault must fail origin_set"));
                assert_context(&[101, 202], 202)?;
            }

            // A failed isolation postcondition is detected and restored before returning.
            reset("both")?;
            set_flag("fail_postcondition")?;
            let postcondition_error = invoke_origin().expect_err("postcondition fault must fail");
            assert!(matches!(postcondition_error, BlError::ValueError(_)), "failed isolation postcondition is returned as a value error");
            assert_context(&[101, 202], 202)?;

            // Preserve both a dispatched operator failure and a context-cleanup failure.
            reset("both")?;
            set_flag("fail_operator")?;
            set_flag("fail_restore_active")?;
            let dual_error = invoke_origin().expect_err("operator and restore faults must fail");
            assert!(matches!(dual_error, BlError::PrimaryAndCleanup { .. }), "operator and context restoration failures retain both errors");
            assert!(dual_error.to_string().contains("injected origin operator failure"), "primary origin operator failure remains visible");
            assert!(dual_error
                .to_string()
                .contains("injected active restoration failure after write"), "active restoration failure remains visible alongside the operator error");
            assert_context(&[101, 202], 202)?;

            // Override enter failure is joined with its one best-effort exit attempt; context
            // restoration still runs through the production path and the runtime remains usable.
            reset("both")?;
            set_flag("fail_enter")?;
            let enter_error = invoke_origin().expect_err("override enter fault must fail");
            assert!(enter_error.to_string().contains("injected override enter failure"), "override enter failure is returned to the caller");
            assert_eq!(context.getattr(intern!(py, "exit_calls"))?.extract::<usize>()?, 1);
            assert_context(&[101, 202], 202)?;
            Ok(())
        })
        .expect("production receiver context fault matrix must complete");
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one case matrix reads clearest in sequence; each case carries its own context string"
    )]
    fn production_receiver_context_enter_and_exit_fault_fails_closed() {
        const CHILD: &str = "BLR_CONTEXT_ENTER_EXIT_FAULT_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::objects::object::context::tests::production_receiver_context_enter_and_exit_fault_fails_closed",
                CHILD,
                "1",
            );
            return;
        }

        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_receiver_context_fake(py)?;
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let bpy = py.import(intern!(py, "bpy"))?;
            let context = bpy.getattr(intern!(py, "context"))?;
            let receiver = Object::__from_obj(bpy.getattr(intern!(py, "receiver"))?.unbind());

            let assert_context = |selected_uids: &[i64], active_uid: i64| -> Result<()> {
                let selected = bpy::context_manifest::selected_objects(py)?;
                let actual_selected = selected
                    .iter()
                    .map(|object| object.session_uid(py))
                    .collect::<result::Result<Vec<_>, _>>()?;
                assert_eq!(actual_selected, selected_uids);
                let active = bpy::context_manifest::active_object(py)?.ok_or_else(|| {
                    BlError::ValueError("fake context lost active object".to_owned())
                })?;
                assert_eq!(active.session_uid(py)?, active_uid);
                Ok(())
            };

            context.call_method1(intern!(py, "reset"), ("both",))?;
            context.setattr(intern!(py, "fail_enter"), true)?;
            context.setattr(intern!(py, "fail_exit"), true)?;
            let error = set_origin(
                &receiver,
                access,
                OriginType::OriginGeometry,
                OriginCenter::Median,
            )
            .expect_err("enter and exit faults must fail");
            assert!(
                matches!(error, BlError::PrimaryAndCleanup { .. }),
                "override enter and exit faults preserve both errors"
            );
            assert!(
                error
                    .to_string()
                    .contains("injected override enter failure"),
                "override enter failure remains visible in the combined error"
            );
            assert!(
                error.to_string().contains("injected override exit failure"),
                "override exit failure remains visible in the combined error"
            );
            assert_eq!(
                context
                    .getattr(intern!(py, "enter_calls"))?
                    .extract::<usize>()?,
                1
            );
            assert_eq!(
                context
                    .getattr(intern!(py, "exit_calls"))?
                    .extract::<usize>()?,
                1
            );
            assert_context(&[101], 101)?;
            assert_eq!(
                context
                    .getattr(intern!(py, "select_set_calls"))?
                    .extract::<usize>()?,
                1,
                "poisoned access must prevent origin context selection restoration"
            );
            assert_eq!(
                context
                    .getattr(intern!(py, "active_set_calls"))?
                    .extract::<usize>()?,
                1,
                "poisoned access must prevent origin active-object restoration"
            );
            assert!(
                matches!(
                    session.access(py),
                    Err(BlError::DependencyError(message)) if message.contains("invalidated")
                ),
                "override failure invalidates the runtime session"
            );

            let active_writes = context
                .getattr(intern!(py, "active_set_calls"))?
                .extract::<usize>()?;
            let later_error = set_active(&receiver, access)
                .expect_err("terminal runtime must reject later context writes");
            assert!(
                matches!(later_error, BlError::StaleDocument { .. }),
                "invalidated runtime rejects subsequent active-object writes"
            );
            assert_eq!(
                context
                    .getattr(intern!(py, "active_set_calls"))?
                    .extract::<usize>()?,
                active_writes
            );
            assert_context(&[101], 101)?;
            Ok(())
        })
        .expect("production enter-exit fault child must complete");
    }

    #[test]
    fn production_receiver_context_exit_fault_fails_closed() {
        const CHILD: &str = "BLR_CONTEXT_EXIT_FAULT_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::objects::object::context::tests::production_receiver_context_exit_fault_fails_closed",
                CHILD,
                "1",
            );
            return;
        }

        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_receiver_context_fake(py)?;
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let bpy = py.import(intern!(py, "bpy"))?;
            let context = bpy.getattr(intern!(py, "context"))?;
            let receiver = Object::__from_obj(bpy.getattr(intern!(py, "receiver"))?.unbind());

            let assert_context = |selected_uids: &[i64], active_uid: i64| -> Result<()> {
                let selected = bpy::context_manifest::selected_objects(py)?;
                let actual_selected = selected
                    .iter()
                    .map(|object| object.session_uid(py))
                    .collect::<result::Result<Vec<_>, _>>()?;
                assert_eq!(actual_selected, selected_uids);
                let active = bpy::context_manifest::active_object(py)?.ok_or_else(|| {
                    BlError::ValueError("fake context lost active object".to_owned())
                })?;
                assert_eq!(active.session_uid(py)?, active_uid);
                Ok(())
            };

            context.call_method1(intern!(py, "reset"), ("both",))?;
            context.setattr(intern!(py, "fail_exit"), true)?;
            let error = set_origin(
                &receiver,
                access,
                OriginType::OriginGeometry,
                OriginCenter::Median,
            )
            .expect_err("exit fault must fail");
            assert!(
                matches!(
                    error,
                    BlError::PartialMutation {
                        operation: "object.origin_set",
                        completed_steps: 1,
                        ..
                    }
                ),
                "override exit failure after origin mutation reports partial mutation"
            );
            assert!(
                error.to_string().contains("injected override exit failure"),
                "override exit failure remains visible to caller"
            );
            assert_eq!(
                context
                    .getattr(intern!(py, "enter_calls"))?
                    .extract::<usize>()?,
                1,
                "receiver override enter runs once before exit failure"
            );
            assert_eq!(
                context
                    .getattr(intern!(py, "exit_calls"))?
                    .extract::<usize>()?,
                1,
                "receiver override exit is attempted once"
            );
            assert_context(&[101], 101)?;
            assert!(
                matches!(
                    session.access(py),
                    Err(BlError::DependencyError(message)) if message.contains("invalidated")
                ),
                "override exit failure invalidates the runtime session"
            );

            let active_writes = context
                .getattr(intern!(py, "active_set_calls"))?
                .extract::<usize>()?;
            let later_error = set_active(&receiver, access)
                .expect_err("terminal runtime must reject later context writes");
            assert!(
                matches!(later_error, BlError::StaleDocument { .. }),
                "invalidated runtime rejects subsequent active-object writes"
            );
            assert_eq!(
                context
                    .getattr(intern!(py, "active_set_calls"))?
                    .extract::<usize>()?,
                active_writes
            );
            assert_context(&[101], 101)?;
            Ok(())
        })
        .expect("production exit fault child must complete");
    }

    #[test]
    fn deferred_mode_context_requires_the_issuing_document() {
        let _guard = test_guard();
        // No runtime document has this epoch, whether or not this process owns a runtime.
        let token = ObjectToken {
            document_epoch: u64::MAX,
            session_uid: 61,
        };
        defer_mode_context(
            token,
            ObjectContextSnapshot {
                selected: vec![token],
                active: Some(token),
            },
        )
        .expect("missing current document leaves snapshots untouched");
        assert!(
            !has_mode_context(token).expect("snapshot lock"),
            "snapshot for a missing document is not retained"
        );
    }

    #[test]
    fn production_mode_exit_fault_does_not_resave_deferred_snapshot() {
        const CHILD: &str = "BLR_CONTEXT_MODE_EXIT_FAULT_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::objects::object::context::tests::production_mode_exit_fault_does_not_resave_deferred_snapshot",
                CHILD,
                "1",
            );
            return;
        }

        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_receiver_context_fake(py)?;
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let bpy = py.import(intern!(py, "bpy"))?;
            let context = bpy.getattr(intern!(py, "context"))?;
            let receiver = Object::__from_obj(bpy.getattr(intern!(py, "receiver"))?.unbind());
            let token = token_for_access(&receiver, access)?;

            // The mode operator succeeds and leaves Edit Mode, then the override exit fails.
            // That failure invalidates the runtime and clears every document cache before
            // `set_mode` reads the mode back, so no deferred snapshot may be saved afterwards.
            context.call_method1(intern!(py, "reset"), ("both",))?;
            context.setattr(intern!(py, "fail_exit"), true)?;
            let error = set_mode(&receiver, access, Object_mode::Edit)
                .expect_err("an override exit fault must fail set_mode");
            assert!(
                matches!(
                    error,
                    BlError::PartialMutation {
                        operation: "object.mode_set",
                        completed_steps: 1,
                        ..
                    }
                ),
                "{error:?}"
            );
            assert!(
                error.to_string().contains("injected override exit failure"),
                "mode operation returns the injected override exit failure"
            );
            assert_eq!(
                receiver
                    .bind(py)
                    .getattr(intern!(py, "_mode"))?
                    .extract::<String>()?,
                "EDIT"
            );
            assert_eq!(
                receiver
                    .bind(py)
                    .getattr(intern!(py, "mode_reads"))?
                    .extract::<usize>()?,
                1,
                "poisoned access must prevent the post-operator mode readback"
            );
            assert_eq!(
                context
                    .getattr(intern!(py, "select_set_calls"))?
                    .extract::<usize>()?,
                1,
                "poisoned access must prevent selection restoration"
            );
            assert_eq!(
                context
                    .getattr(intern!(py, "active_set_calls"))?
                    .extract::<usize>()?,
                1,
                "poisoned access must prevent active-object restoration"
            );
            assert!(
                matches!(
                    session.access(py),
                    Err(BlError::DependencyError(message)) if message.contains("invalidated")
                ),
                "override exit fault invalidates the runtime before later operations"
            );
            assert!(
                !has_mode_context(token).expect("snapshot lock"),
                "an invalidated runtime must not retain a deferred mode snapshot"
            );
            Ok(())
        })
        .expect("production mode exit fault child must complete");
    }

    /// The wrapper is installed on `bpy.types.Context.temp_override`, the attribute
    /// `TempOverride::new` resolves.
    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one process per test) inside the bpy container"]
    fn live_mode_exit_fault_does_not_resave_deferred_snapshot() -> Result<()> {
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let session = BlenderSession::from_attached(py)?;
            let _project = crate::BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let ops = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "ops"))?
                .getattr(intern!(py, "mesh"))?;
            ops.call_method0(intern!(py, "primitive_cube_add"))?;
            let receiver = bpy::context_manifest::active_object(py)?
                .ok_or_else(|| BlError::ValueError("cube add left no active object".to_owned()))?;
            assert_eq!(receiver.mode(py)?, Object_mode::Object);
            let token = token_for_access(&receiver, access)?;

            let injection = PyModule::from_code(
                py,
                c"import bpy
real = bpy.types.Context.temp_override
exits = []

class FailingExit:
    def __init__(self, inner):
        self.inner = inner

    def __enter__(self):
        return self.inner.__enter__()

    def __exit__(self, exc_type, exc_value, traceback):
        exits.append(self.inner.__exit__(exc_type, exc_value, traceback))
        raise RuntimeError('injected temp_override exit failure')

def patched(self, **kwargs):
    return FailingExit(real(self, **kwargs))

def install():
    bpy.types.Context.temp_override = patched

def restore():
    bpy.types.Context.temp_override = real
",
                c"blr_live_mode_exit_fault.py",
                c"blr_live_mode_exit_fault",
            )?;
            injection.getattr(intern!(py, "install"))?.call0()?;
            let result = set_mode(&receiver, access, Object_mode::Edit);
            injection.getattr(intern!(py, "restore"))?.call0()?;

            let error = result.expect_err("an override exit fault must fail set_mode");
            assert!(
                matches!(
                    error,
                    BlError::PartialMutation {
                        operation: "object.mode_set",
                        completed_steps: 1,
                        ..
                    }
                ),
                "{error:?}"
            );
            assert!(
                error
                    .to_string()
                    .contains("injected temp_override exit failure"),
                "{error}"
            );
            assert_eq!(
                injection.getattr(intern!(py, "exits"))?.len()?,
                1,
                "failing override exit is invoked exactly once"
            );
            assert_eq!(
                receiver.mode(py)?,
                Object_mode::Edit,
                "mode mutation remains applied despite override exit failure"
            );
            assert!(
                matches!(
                    session.access(py),
                    Err(BlError::DependencyError(message)) if message.contains("invalidated")
                ),
                "live override exit fault invalidates the runtime session"
            );
            assert!(
                !has_mode_context(token).expect("snapshot lock"),
                "an invalidated runtime must not retain a deferred mode snapshot"
            );
            Ok(())
        })
    }
}
