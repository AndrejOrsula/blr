//! Modifier-stack mutation and evaluated-mesh ownership.

use super::DataLayers;
use std::panic::AssertUnwindSafe;

use blr_sys::bpy::types::{
    Depsgraph, IDMethods, Mesh, Modifier, Modifier_type, ModifierMethods, NodeTree,
    NodesModifierMethods, Object, ObjectMethods,
};
use blr_sys::{PyObjectBase, PyTypeMarker};
use pyo3::intern;
use pyo3::prelude::Python;
use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods};

use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::types::nodes::{GeometryNodeTree, NodesModifier};
use crate::types::objects::mesh_geometry::{EvaluatedMesh, EvaluatedMeshReservation};
use crate::types::objects::modifier::ModifierExt;
use crate::types::objects::{mesh_geometry, physics};
use crate::types::temp_override::TempOverride;
use crate::utils::{python_helpers, transaction};
use crate::{bpy, runtime};
use std::panic;

type ModifierPointers = Vec<usize>;

fn modifier_pointers(object: &Object, py: Python<'_>) -> Result<ModifierPointers> {
    object
        .modifiers(py)?
        .iter(py)?
        .into_iter()
        .map(|modifier| python_helpers::rna_pointer(modifier.bind(py).as_any()))
        .collect()
}

fn modifier_for_pointer(
    object: &Object,
    py: Python<'_>,
    pointer: usize,
) -> Result<Option<Modifier>> {
    for modifier in object.modifiers(py)?.iter(py)? {
        if python_helpers::rna_pointer(modifier.bind(py).as_any())? == pointer {
            return Ok(Some(modifier));
        }
    }
    Ok(None)
}

/// Returns the one pointer appended to `after` when it is exactly `before` followed by one new
/// identity.  Modifier addition is append-only; accepting an insertion elsewhere would hide a
/// stack reorder even when every pre-existing pointer remained present.
///
/// A set delta cannot detect a reorder or a replacement.  The ordered comparison is deliberately
/// strict, and a pointer already present in `before` is not accepted as the purported addition.
fn exact_modifier_addition(before: &[usize], after: &[usize]) -> Option<(usize, usize)> {
    if after.len() != before.len().checked_add(1)? || &after[..before.len()] != before {
        return None;
    }
    let pointer = *after.last()?;
    (!before.contains(&pointer)).then_some((before.len(), pointer))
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

fn validate_modifier_type(
    modifier: &Modifier,
    py: Python<'_>,
    expected: Modifier_type,
) -> Result<()> {
    let actual = modifier.r#type(py)?;
    if actual == expected {
        Ok(())
    } else {
        Err(BlError::ValueError(format!(
            "modifier_add returned unexpected RNA type: expected {}, got {}",
            expected.as_py_name(),
            actual.as_py_name()
        )))
    }
}

/// Combines an operation with its override exit while preserving the fact that a successful
/// mutation followed by a failing `__exit__` is structurally uncertain, not an ordinary cleanup
/// error.  `finish_with_cleanup` is intentionally used for non-mutating callers; these modifier
/// seams need the stronger post-mutation classification.
fn finish_with_mutation_cleanup<T>(
    operation: &'static str,
    completed_steps: usize,
    primary: Result<T>,
    cleanup: Result<()>,
) -> Result<T> {
    match primary {
        Ok(value) => match cleanup {
            Ok(()) => Ok(value),
            Err(cleanup) => Err(partial(operation, completed_steps, cleanup)),
        },
        Err(primary) => python_helpers::finish_with_cleanup(Err(primary), cleanup),
    }
}

fn validate_modifier_removal(
    before: &ModifierPointers,
    after: &ModifierPointers,
    expected: usize,
) -> Result<()> {
    if after.len().checked_add(1) != Some(before.len()) {
        return Err(BlError::ValueError(format!(
            "modifier removal changed an unexpected ordered RNA identity: expected pointer {expected} removed from {before:?}, got {after:?}"
        )));
    }
    let occurrences = before
        .iter()
        .filter(|pointer| **pointer == expected)
        .count();
    let index = before.iter().position(|pointer| *pointer == expected);
    if occurrences == 1
        && index.is_some_and(|index| {
            before[..index] == after[..index] && before[index + 1..] == after[index..]
        })
    {
        Ok(())
    } else {
        Err(BlError::ValueError(format!(
            "modifier removal changed an unexpected ordered RNA identity: expected pointer {expected} removed from {before:?}, got {after:?}"
        )))
    }
}

fn remove_modifier_exact(
    object: &Object,
    access: SessionAccess<'_, '_>,
    expected: usize,
) -> Result<()> {
    let py = access.checked_python()?;
    let Some(modifier) = modifier_for_pointer(object, py, expected)? else {
        // An uncertain operator may already have removed the exact value. Never resolve a name or
        // remove a different modifier while trying to clean up that outcome.
        return Ok(());
    };
    remove_modifier(object, access, &modifier)
}

fn has_partial_mutation(error: &BlError) -> bool {
    match error {
        BlError::PartialMutation { .. } => true,
        BlError::PrimaryAndCleanup { primary, cleanup } => {
            has_partial_mutation(primary) || has_partial_mutation(cleanup)
        }
        BlError::PrimaryAndValidation {
            primary,
            validation,
        } => has_partial_mutation(primary) || has_partial_mutation(validation),
        BlError::BuilderUninitializedFieldError(_)
        | BlError::DependencyError(_)
        | BlError::IoError(_)
        | BlError::PyError(_)
        | BlError::TypeError(_)
        | BlError::ResourceClosed { .. }
        | BlError::WrongOwner { .. }
        | BlError::StaleDocument { .. }
        | BlError::OperatorOutcome(_)
        | BlError::OperatorAdapter(_)
        | BlError::ValueError(_) => false,
    }
}

fn clear_modifier_sequence<I, F>(modifiers: I, mut remove: F) -> Result<()>
where
    I: IntoIterator,
    F: FnMut(I::Item) -> Result<()>,
{
    for (completed_steps, modifier) in modifiers.into_iter().enumerate() {
        if let Err(source) = remove(modifier) {
            return Err(if completed_steps > 0 || has_partial_mutation(&source) {
                partial("clear modifiers", completed_steps, source)
            } else {
                source
            });
        }
    }
    Ok(())
}

pub(super) fn add_modifier(
    object: &Object,
    access: SessionAccess<'_, '_>,
    modifier_type: Modifier_type,
) -> Result<Modifier> {
    let py = access.checked_python()?;
    let before = modifier_pointers(object, py)?;
    let bound = object.bind(py);
    let overrides = python_helpers::single_object_override(py, bound.as_any())?;
    let mut guard = TempOverride::try_new(access, &overrides)?;
    let primary = (|| {
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "type"), modifier_type.as_py_name())?;
        // A dispatched stack mutation can invalidate every evaluated temporary, even when the
        // operator reports an error before its exact post-state is observable.
        let operator = mesh_geometry::fenced_outcome(|| {
            bpy::ops_call(py, "object", "modifier_add", &kwargs).map(|_| ())
        });
        let operator = match operator {
            transaction::DispatchOutcome::Blocked(error) => return Err(error),
            transaction::DispatchOutcome::Attempted(result) => result,
        };
        if let Err(integrity) = access.ensure_live() {
            return Err(partial(
                "add modifier",
                0,
                match operator {
                    Ok(()) => integrity,
                    Err(source) => with_secondary(source, integrity),
                },
            ));
        }
        let after = match modifier_pointers(object, py) {
            Ok(after) => after,
            Err(probe) => {
                return Err(partial(
                    "add modifier",
                    0,
                    match operator {
                        Ok(()) => probe,
                        Err(source) => with_secondary(source, probe),
                    },
                ));
            }
        };
        let Some((_, pointer)) = exact_modifier_addition(&before, &after) else {
            let delta = BlError::ValueError(format!(
                "modifier_add did not preserve the ordered pre-call stack with one new modifier: before {before:?}, after {after:?}"
            ));
            return Err(partial(
                "add modifier",
                0,
                match operator {
                    Ok(()) => delta,
                    Err(source) => with_secondary(source, delta),
                },
            ));
        };

        // The exact ordered delta proves ownership of only this pointer. Register that inverse
        // before any candidate lookup or RNA readback, so every later uncertain path cleans this
        // exact identity and never resolves a potentially colliding name.
        transaction::run("add modifier", |runner| {
            runner.register_rollback(move || remove_modifier_exact(object, access, pointer));
            if let Err(source) = operator {
                return Err(partial("add modifier", 0, source));
            }
            let modifier = match modifier_for_pointer(object, py, pointer) {
                Ok(Some(modifier)) => modifier,
                Ok(None) => {
                    return Err(partial(
                        "add modifier",
                        0,
                        BlError::ValueError(
                            "modifier_add did not retain its new modifier".to_owned(),
                        ),
                    ));
                }
                Err(probe) => return Err(partial("add modifier", 0, probe)),
            };
            runner.non_restorable_step(|| validate_modifier_type(&modifier, py, modifier_type))?;
            Ok(modifier)
        })
    })();
    finish_with_mutation_cleanup("add modifier", 1, primary, guard.close(access))
}

pub(super) fn add_geometry_nodes(
    object: &Object,
    access: SessionAccess<'_, '_>,
    tree: &GeometryNodeTree,
) -> Result<NodesModifier> {
    let py = access.checked_python()?;
    let modifier = add_modifier(object, access, Modifier_type::Nodes)?;
    let modifier_pointer = match python_helpers::rna_pointer(modifier.bind(py).as_any()) {
        Ok(pointer) => pointer,
        Err(source) => return Err(partial("configure geometry-nodes modifier", 1, source)),
    };
    let modifier = match modifier.as_nodes(access) {
        Ok(modifier) => modifier,
        Err(source) => {
            let source = partial("configure geometry-nodes modifier", 1, source);
            return match remove_modifier_exact(object, access, modifier_pointer) {
                Ok(()) => Err(source),
                Err(cleanup) => Err(with_secondary(source, cleanup)),
            };
        }
    };
    let tree: &NodeTree = tree.as_ref();
    let expected_tree = match python_helpers::rna_pointer(tree.bind(py).as_any()) {
        Ok(pointer) => pointer,
        Err(source) => {
            let source = partial("configure geometry-nodes modifier", 1, source);
            return match remove_modifier_exact(object, access, modifier_pointer) {
                Ok(()) => Err(source),
                Err(cleanup) => Err(with_secondary(source, cleanup)),
            };
        }
    };
    let apply = (|| {
        modifier.set_node_group(py, Some(tree.clone_ref(py)))?;
        let actual = modifier.node_group(py)?.ok_or_else(|| {
            BlError::ValueError("nodes modifier lost its node group after assignment".to_owned())
        })?;
        let actual = python_helpers::rna_pointer(actual.bind(py).as_any())?;
        if actual != expected_tree {
            return Err(BlError::ValueError(format!(
                "nodes modifier assigned unexpected node group: expected {expected_tree}, got {actual}"
            )));
        }
        Ok(())
    })();
    match apply {
        Ok(()) => Ok(modifier),
        Err(source) => {
            let source = partial("configure geometry-nodes modifier", 1, source);
            match remove_modifier_exact(object, access, modifier_pointer) {
                Ok(()) => Err(source),
                Err(cleanup) => Err(with_secondary(source, cleanup)),
            }
        }
    }
}

pub(super) fn remove_modifier(
    object: &Object,
    access: SessionAccess<'_, '_>,
    modifier: &Modifier,
) -> Result<()> {
    let py = access.checked_python()?;
    let expected = python_helpers::rna_pointer(modifier.bind(py).as_any())?;
    let before = modifier_pointers(object, py)?;
    if !before.contains(&expected) {
        return Err(BlError::ValueError(
            "modifier does not belong to this object".to_owned(),
        ));
    }
    let document_epoch = runtime::current_document_epoch()?;
    let owner_session_uid = object.session_uid(py)?;
    let bound = object.bind(py);
    let overrides = python_helpers::single_object_override(py, bound.as_any())?;
    let mut guard = TempOverride::try_new(access, &overrides)?;
    let mut owner_present_after = None;
    let primary = (|| {
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "modifier"), modifier.name(py)?)?;
        let operator = mesh_geometry::fenced_outcome(|| {
            bpy::ops_call(py, "object", "modifier_remove", &kwargs).map(|_| ())
        });
        let operator = match operator {
            transaction::DispatchOutcome::Blocked(error) => {
                // The operator never ran, so the verified exact modifier identity remains live.
                owner_present_after = Some(true);
                return Err(error);
            }
            transaction::DispatchOutcome::Attempted(result) => result,
        };
        let after = match access.ensure_live() {
            Ok(()) => modifier_pointers(object, py),
            Err(integrity) => Err(integrity),
        };
        match (operator, after) {
            (Err(source), Err(probe)) => {
                Err(partial("remove modifier", 0, with_secondary(source, probe)))
            }
            (Err(source), Ok(after)) => {
                owner_present_after = Some(after.contains(&expected));
                // No inverse exists for a modifier removal. Even an unchanged pointer set is
                // reported structurally because Blender may have changed hidden modifier state.
                Err(partial("remove modifier", 0, source))
            }
            (Ok(()), Err(probe)) => Err(partial("remove modifier", 0, probe)),
            (Ok(()), Ok(after)) => {
                owner_present_after = Some(after.contains(&expected));
                validate_modifier_removal(&before, &after, expected)
                    .map_err(|error| partial("remove modifier", 0, error))
            }
        }
    })();
    let result = finish_with_mutation_cleanup("remove modifier", 1, primary, guard.close(access));
    let invalidation = if owner_present_after == Some(true) {
        Ok(())
    } else {
        // A failed probe or an absent exact pointer means the old identity can no longer be
        // trusted. Do not let a later pointer reuse turn an unrelated Surface into an owned one.
        physics::invalidate_surface_modifier_owner(document_epoch, owner_session_uid, expected)
    };
    finish_with_mutation_cleanup("remove modifier", 1, result, invalidation)
}

pub(super) fn clear_modifiers(object: &Object, access: SessionAccess<'_, '_>) -> Result<()> {
    let py = access.checked_python()?;
    let modifiers = object.modifiers(py)?.iter(py)?;
    clear_modifier_sequence(modifiers, |modifier| {
        remove_modifier(object, access, &modifier)
    })
}

/// Inputs staged before reserving and invoking `Object.to_mesh`.
struct PreparedEvaluatedMesh<'py> {
    /// Document epoch captured before calling `evaluated_get`.
    document_epoch: u64,
    /// Session UID of the owning source object.
    owner_session_uid: i64,
    /// Evaluated object returned by `evaluated_get`.
    evaluated: Object,
    /// Keyword dictionary passed to `evaluated.to_mesh`.
    kwargs: pyo3::Bound<'py, PyDict>,
}

/// Builds the keyword dictionary for `Object.to_mesh`.
fn evaluated_mesh_kwargs<'py>(
    py: Python<'py>,
    depsgraph: &pyo3::Bound<'py, pyo3::PyAny>,
    data_layers: DataLayers,
) -> Result<pyo3::Bound<'py, PyDict>> {
    let kwargs = PyDict::new(py);
    kwargs.set_item(
        intern!(py, "preserve_all_data_layers"),
        data_layers == DataLayers::PreserveAll,
    )?;
    kwargs.set_item(intern!(py, "depsgraph"), depsgraph)?;
    Ok(kwargs)
}

/// Evaluates `object` on `depsgraph` and builds the `to_mesh` keyword dict.
fn prepare_evaluated_mesh<'py>(
    py: Python<'py>,
    object: &Object,
    depsgraph: &Depsgraph,
    data_layers: DataLayers,
) -> Result<PreparedEvaluatedMesh<'py>> {
    let document_epoch = runtime::current_document_epoch()?;
    let owner_session_uid = object.session_uid(py)?;
    let evaluated = object
        .evaluated_get(py, depsgraph)?
        .downcast::<Object>(py)?;
    let kwargs = evaluated_mesh_kwargs(py, depsgraph.bind(py), data_layers)?;
    Ok(PreparedEvaluatedMesh {
        document_epoch,
        owner_session_uid,
        evaluated,
        kwargs,
    })
}

/// Verifies that the document epoch did not change while staging the evaluated object.
fn ensure_same_document_epoch(document_epoch: u64) -> Result<()> {
    let actual_epoch = runtime::current_document_epoch()?;
    if actual_epoch != document_epoch {
        return Err(BlError::StaleDocument {
            expected_epoch: document_epoch,
            actual_epoch: Some(actual_epoch),
        });
    }
    Ok(())
}

/// Invokes `evaluated.to_mesh` under an existing reservation and extracts the temporary `Mesh`.
fn acquire_evaluated_mesh(
    py: Python<'_>,
    access: SessionAccess<'_, '_>,
    evaluated: Object,
    reservation: EvaluatedMeshReservation,
    kwargs: &pyo3::Bound<'_, PyDict>,
) -> Result<EvaluatedMesh> {
    let temporary = match evaluated
        .bind(py)
        .call_method(intern!(py, "to_mesh"), (), Some(kwargs))
    {
        Ok(temporary) => temporary,
        Err(error) => {
            // `to_mesh` may have allocated Blender-owned temporary state before reporting a
            // Python error. Once the call starts, transfer the evaluated object into the same
            // exactly-once cleanup owner used by an extracted mesh and preserve both failures.
            let primary = Err(BlError::from(error));
            let mut cleanup_owner =
                EvaluatedMesh::from_evaluated_object(access, evaluated, reservation);
            return python_helpers::finish_with_cleanup(primary, cleanup_owner.close(access));
        }
    };
    let mesh: Mesh = match temporary.extract() {
        Ok(mesh) => mesh,
        Err(error) => {
            let primary =
                BlError::ValueError(format!("evaluated object data is not a mesh: {error}"));
            let mut cleanup_owner =
                EvaluatedMesh::from_evaluated_object(access, evaluated, reservation);
            return python_helpers::finish_with_cleanup(Err(primary), cleanup_owner.close(access));
        }
    };
    Ok(EvaluatedMesh::from_parts(
        access,
        evaluated,
        mesh,
        reservation,
    ))
}

fn make_evaluated_mesh(
    object: &Object,
    access: SessionAccess<'_, '_>,
    depsgraph: &Depsgraph,
    data_layers: DataLayers,
) -> Result<EvaluatedMesh> {
    let py = access.checked_python()?;
    let prepared = prepare_evaluated_mesh(py, object, depsgraph, data_layers)?;
    let evaluated_pointer = python_helpers::rna_pointer(prepared.evaluated.bind(py).as_any())?;
    ensure_same_document_epoch(prepared.document_epoch)?;
    let reservation = EvaluatedMeshReservation::reserve(
        prepared.document_epoch,
        prepared.owner_session_uid,
        evaluated_pointer,
    )?;
    acquire_evaluated_mesh(
        py,
        access,
        prepared.evaluated,
        reservation,
        &prepared.kwargs,
    )
}

pub(super) fn evaluated_mesh(
    object: &Object,
    access: SessionAccess<'_, '_>,
    depsgraph: &Depsgraph,
) -> Result<EvaluatedMesh> {
    make_evaluated_mesh(object, access, depsgraph, DataLayers::Minimal)
}

pub(super) fn with_evaluated_mesh<R>(
    object: &Object,
    access: SessionAccess<'_, '_>,
    depsgraph: &Depsgraph,
    data_layers: DataLayers,
    f: impl FnOnce(SessionAccess<'_, '_>, &EvaluatedMesh) -> Result<R>,
) -> Result<R> {
    let mut evaluated = make_evaluated_mesh(object, access, depsgraph, data_layers)?;
    let callback = panic::catch_unwind(AssertUnwindSafe(|| f(access, &evaluated)));
    // A retained user callback may replace the document or invalidate safe access. Recheck
    // before close so no Blender call follows a failed integrity check; drop abandons the
    // temporary and poisons its reservation in that case.
    let cleanup = match access.checked_python() {
        Ok(_) => evaluated.close(access),
        Err(integrity) => Err(integrity),
    };

    match callback {
        Ok(primary) => python_helpers::finish_with_cleanup(primary, cleanup),
        Err(payload) => {
            if let Err(error) = cleanup {
                log_evaluated_mesh_cleanup_after_callback_panic(&error);
            }
            panic::resume_unwind(payload);
        }
    }
}

fn log_evaluated_mesh_cleanup_after_callback_panic(error: &BlError) {
    tracing::warn!(
        resource = "evaluated_mesh",
        operation = "close",
        category = error.tracing_category(),
        "evaluated mesh cleanup failed after callback panic"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use pyo3::Bound;

    #[test]
    fn evaluated_mesh_kwargs_pass_the_requested_data_layers_and_depsgraph() -> Result<()> {
        Python::initialize();
        Python::attach(|py| {
            let fake = py.eval(c"object()", None, None)?;
            for (data_layers, preserve_all) in [
                (DataLayers::Minimal, false),
                (DataLayers::PreserveAll, true),
            ] {
                let kwargs = evaluated_mesh_kwargs(py, &fake, data_layers)?;
                assert_eq!(kwargs.len(), 2, "to_mesh receives exactly two keywords");
                let flag = kwargs
                    .get_item("preserve_all_data_layers")?
                    .expect("the data-layer keyword is always passed")
                    .extract::<bool>()?;
                assert_eq!(flag, preserve_all, "keyword for {data_layers:?}");
                let passed = kwargs
                    .get_item("depsgraph")?
                    .expect("the depsgraph keyword is always passed");
                assert!(passed.is(&fake), "to_mesh receives the caller's depsgraph");
            }
            Ok(())
        })
    }

    #[test]
    fn clear_modifier_sequence_counts_success_and_stops_at_failure() {
        let mut attempted = Vec::new();
        let error = clear_modifier_sequence(["first", "second", "third"], |modifier| {
            attempted.push(modifier);
            if modifier == "second" {
                Err(BlError::ValueError("second removal preflight".to_owned()))
            } else {
                Ok(())
            }
        })
        .expect_err("the second removal should stop the sequence");

        assert_eq!(attempted, ["first", "second"]);
        assert!(
            matches!(
                error,
                BlError::PartialMutation {
                    operation: "clear modifiers",
                    completed_steps: 1,
                    source,
                } if matches!(
                    &*source,
                    BlError::ValueError(message) if message == "second removal preflight"
                )
            ),
            "clear must report one completed removal and the second removal's preflight error",
        );
    }

    #[test]
    fn clear_modifier_sequence_preserves_first_preflight_error() {
        let mut attempted = Vec::new();
        let error = clear_modifier_sequence(["first", "second"], |modifier| {
            attempted.push(modifier);
            Err(BlError::ValueError("modifier is not a member".to_owned()))
        })
        .expect_err("the first removal should fail preflight");

        assert_eq!(attempted, ["first"]);
        assert!(
            matches!(
                error,
                BlError::ValueError(message) if message == "modifier is not a member"
            ),
            "a first removal rejected for nonmembership must return the original value error",
        );
    }

    #[test]
    fn clear_modifier_sequence_retains_zero_step_dispatched_failure() {
        let mut attempted = Vec::new();
        let error = clear_modifier_sequence(["first", "second"], |modifier| {
            attempted.push(modifier);
            Err(partial(
                "remove modifier",
                0,
                BlError::ValueError("dispatched removal failed".to_owned()),
            ))
        })
        .expect_err("a dispatched first removal remains uncertain");

        assert_eq!(attempted, ["first"]);
        assert!(
            matches!(
                error,
                BlError::PartialMutation {
                    operation: "clear modifiers",
                    completed_steps: 0,
                    source,
                } if matches!(&*source, BlError::PartialMutation {
                    operation: "remove modifier",
                    completed_steps: 0,
                    source,
                } if matches!(
                    &**source,
                    BlError::ValueError(message) if message == "dispatched removal failed"
                ))
            ),
            "clear must retain the dispatched first removal's uncertainty with zero completions",
        );
    }

    #[test]
    fn evaluated_mesh_callback_cleanup_trace_omits_path() {
        let secret_path = "/private/users/alice/evaluated.blend";
        let error = BlError::ValueError(format!("cleanup failed at {secret_path}"));
        let ((), capture) = test_tracing::with_capture(|| {
            log_evaluated_mesh_cleanup_after_callback_panic(&error);
        });
        let event = capture.events_named("evaluated mesh cleanup failed after callback panic")[0];
        assert_eq!(event.field("category"), Some("value"));
        assert!(
            !format!("{event:?}").contains(secret_path),
            "cleanup tracing after a callback panic must omit the file path",
        );
        assert!(
            error.to_string().contains(secret_path),
            "the evaluated mesh cleanup error must retain its file path, got {error:?}",
        );
    }
    use crate::runtime::BlenderSession;
    use crate::types::collection::CollectionExt;
    use crate::types::objects::mesh_geometry::MeshGeometryExt;
    use crate::types::objects::object::ObjectExt;
    use crate::utils::{test_child, test_tracing};
    use blr_sys::bpy::types::Collection;
    use std::ffi::CString;
    use std::{env, thread};

    #[test]
    fn modifier_addition_requires_exact_ordered_before_sequence() {
        let before = [11, 22];
        assert_eq!(
            exact_modifier_addition(&before, &[11, 22, 33]),
            Some((2, 33))
        );
        assert!(
            exact_modifier_addition(&before, &[11, 33, 22]).is_none(),
            "an insertion before an existing modifier changes the stack order"
        );
        assert!(
            exact_modifier_addition(&before, &[22, 11, 33]).is_none(),
            "reordered pre-existing modifiers are not an owned addition"
        );
        assert!(
            exact_modifier_addition(&[11], &[22]).is_none(),
            "a replacement/mixed delta is not an owned addition"
        );
        assert!(
            exact_modifier_addition(&before, &[11, 22, 11]).is_none(),
            "a reused pre-existing pointer is not a new identity"
        );
    }

    fn install_fake_bpy(py: Python<'_>) -> Result<Bound<'_, PyDict>> {
        let globals = PyDict::new(py);
        // Blender's native Object.to_mesh_clear() is void and does not expose a configurable
        // failure result. This fake-only switch models a Python exception so host tests can pin
        // exactly-once best-effort cleanup and the poisoned-slot retry contract; live tests cover
        // the real unsupported-object to_mesh failure path.
        let code = CString::new(concat!(
            "import sys, types\n",
            "stats = {'to_mesh': 0, 'to_mesh_clear': 0, 'to_mesh_error': False, 'to_mesh_clear_error': False, 'non_mesh': False, 'slot': None, 'slots': {}, 'replaced': 0, 'mesh_reads': 0, 'deleted': 0, 'unlinks': 0}\n",
            "class ID:\n",
            "    next_uid = 0\n",
            "    def __init__(self):\n",
            "        ID.next_uid += 1\n",
            "        self.session_uid = ID.next_uid\n",
            "class Mesh(ID):\n",
            "    def __getattribute__(self, name):\n",
            "        if name == 'vertices':\n",
            "            stats['mesh_reads'] += 1\n",
            "        return object.__getattribute__(self, name)\n",
            "class Depsgraph(ID): pass\n",
            "class Object(ID):\n",
            "    def __init__(self):\n",
            "        super().__init__()\n",
            "        self._pointer = id(self)\n",
            "    def as_pointer(self):\n",
            "        return self._pointer\n",
            "    def evaluated_get(self, _depsgraph):\n",
            "        return self\n",
            "    def to_mesh(self, **_kwargs):\n",
            "        stats['to_mesh'] += 1\n",
            "        pointer = self.as_pointer()\n",
            "        if stats['to_mesh_error']:\n",
            "            stats['slots'][pointer] = Mesh()\n",
            "            stats['slot'] = stats['slots'][pointer]\n",
            "            raise RuntimeError('to_mesh failure')\n",
            "        if stats['slots'].get(pointer) is not None:\n",
            "            stats['replaced'] += 1\n",
            "        stats['slots'][pointer] = Object() if stats['non_mesh'] else Mesh()\n",
            "        stats['slot'] = stats['slots'][pointer]\n",
            "        return stats['slots'][pointer]\n",
            "    def to_mesh_clear(self):\n",
            "        stats['to_mesh_clear'] += 1\n",
            "        if stats['to_mesh_clear_error']:\n",
            "            raise RuntimeError('to_mesh_clear failure')\n",
            "        stats['slots'].pop(self.as_pointer(), None)\n",
            "        stats['slot'] = None\n",
            "class Objects:\n",
            "    def __init__(self):\n",
            "        self.items = []\n",
            "    def __iter__(self):\n",
            "        return iter(self.items)\n",
            "    def add(self, object):\n",
            "        self.items.append(object)\n",
            "    def remove(self, object, **_kwargs):\n",
            "        stats['deleted'] += 1\n",
            "        self.items = [item for item in self.items if item is not object]\n",
            "class BlendData(ID):\n",
            "    def __init__(self):\n",
            "        super().__init__()\n",
            "        self.objects = Objects()\n",
            "class CollectionObjects:\n",
            "    def __init__(self):\n",
            "        self.items = []\n",
            "    def __iter__(self):\n",
            "        return iter(self.items)\n",
            "    def link(self, object):\n",
            "        self.items.append(object)\n",
            "    def unlink(self, object):\n",
            "        stats['unlinks'] += 1\n",
            "        self.items = [item for item in self.items if item is not object]\n",
            "class Collection(ID):\n",
            "    def __init__(self):\n",
            "        super().__init__()\n",
            "        self.objects = CollectionObjects()\n",
            "class Handlers:\n",
            "    def __init__(self):\n",
            "        self.load_pre = []\n",
            "        self.load_post = []\n",
            "        self.load_post_fail = []\n",
            "    def persistent(self, callback):\n",
            "        callback._bpy_persistent = None\n",
            "        return callback\n",
            "fake_types = types.ModuleType('bpy.types')\n",
            "fake_types.ID = ID\n",
            "fake_types.Mesh = Mesh\n",
            "fake_types.Depsgraph = Depsgraph\n",
            "fake_types.Object = Object\n",
            "fake_types.BlendData = BlendData\n",
            "fake_types.Collection = Collection\n",
            "fake_bpy = types.ModuleType('bpy')\n",
            "fake_bpy.app = types.SimpleNamespace(version=(5, 3, 0), handlers=Handlers())\n",
            "fake_bpy.data = BlendData()\n",
            "fake_bpy.types = fake_types\n",
            "sys.modules['bpy'] = fake_bpy\n",
            "sys.modules['bpy.types'] = fake_types\n",
        ))
        .expect("fake bpy source has no interior NUL");
        py.run(code.as_c_str(), Some(&globals), None)?;
        Ok(globals
            .get_item("stats")?
            .ok_or_else(|| BlError::ValueError("fake bpy stats were not created".to_owned()))?
            .cast::<PyDict>()
            .map_err(|error| BlError::TypeError(error.to_string()))?
            .clone())
    }

    fn stat(stats: &Bound<'_, PyDict>, key: &str) -> Result<usize> {
        Ok(stats
            .get_item(key)?
            .ok_or_else(|| BlError::ValueError(format!("missing fake bpy stat {key}")))?
            .extract()?)
    }

    fn slot_is_none(stats: &Bound<'_, PyDict>) -> Result<bool> {
        Ok(stats
            .get_item("slot")?
            .ok_or_else(|| BlError::ValueError("missing fake bpy slot".to_owned()))?
            .is_none())
    }

    fn clear_fake_slots(stats: &Bound<'_, PyDict>) -> Result<()> {
        stats
            .get_item("slots")?
            .ok_or_else(|| BlError::ValueError("missing fake bpy slots".to_owned()))?
            .call_method0("clear")?;
        stats.set_item("slot", stats.py().None())?;
        Ok(())
    }

    fn fake_handles(py: Python<'_>) -> Result<(Object, Depsgraph)> {
        let bpy = py.import("bpy")?;
        let object: Object = bpy
            .getattr("types")?
            .getattr("Object")?
            .call0()?
            .extract()?;
        let depsgraph = bpy
            .getattr("types")?
            .getattr("Depsgraph")?
            .call0()?
            .extract()?;
        bpy.getattr("data")?
            .getattr("objects")?
            .call_method1("add", (object.bind(py),))?;
        Ok((object, depsgraph))
    }

    fn fake_collection(py: Python<'_>, object: &Object) -> Result<Collection> {
        let collection: Collection = py
            .import("bpy")?
            .getattr("types")?
            .getattr("Collection")?
            .call0()?
            .extract()?;
        collection
            .bind(py)
            .getattr("objects")?
            .call_method1("link", (object.bind(py),))?;
        Ok(collection)
    }

    #[test]
    fn to_mesh_failure_attempts_exactly_one_cleanup() {
        const CHILD: &str = "BLR_EVALUATED_MESH_TO_MESH_FAILURE_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::objects::object::modifiers::tests::to_mesh_failure_attempts_exactly_one_cleanup",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let stats = install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            session.with_python(|access| {
                let (object, depsgraph) = fake_handles(py)?;
                stats.set_item("to_mesh_error", true)?;

                let result = object.evaluated_mesh(access, &depsgraph);
                assert!(
                    matches!(result, Err(BlError::PyError(_))),
                    "acquisition must surface the to_mesh exception, got {result:?}",
                );
                assert_eq!(stat(&stats, "to_mesh")?, 1);
                assert_eq!(
                    stat(&stats, "to_mesh_clear")?,
                    1,
                    "a failed to_mesh call still owns one best-effort clear"
                );
                assert!(
                    slot_is_none(&stats)?,
                    "cleanup after to_mesh raises must empty the slot"
                );

                stats.set_item("to_mesh_error", false)?;
                let mut recovered = object.evaluated_mesh(access, &depsgraph)?;
                assert_eq!(stat(&stats, "to_mesh")?, 2);
                recovered.close(access)?;
                assert_eq!(stat(&stats, "to_mesh_clear")?, 2);
                assert!(
                    slot_is_none(&stats)?,
                    "closing the mesh acquired after the to_mesh exception must empty its slot",
                );
                Ok(())
            })
        })
        .expect("evaluated-mesh failure child must complete");
    }

    #[test]
    fn extraction_failure_attempts_cleanup_and_releases_slot() {
        const CHILD: &str = "BLR_EVALUATED_MESH_EXTRACTION_FAILURE_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::objects::object::modifiers::tests::extraction_failure_attempts_cleanup_and_releases_slot",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let stats = install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            session.with_python(|access| {
                let (object, depsgraph) = fake_handles(py)?;
                stats.set_item("non_mesh", true)?;

                let result = object.evaluated_mesh(access, &depsgraph);
                assert!(
                    matches!(
                        result,
                        Err(BlError::ValueError(message)) if message.contains("not a mesh")
                    ),
                    "acquisition must report that to_mesh returned a non-mesh object",
                );
                assert_eq!(stat(&stats, "to_mesh")?, 1);
                assert_eq!(stat(&stats, "to_mesh_clear")?, 1);
                assert!(
                    slot_is_none(&stats)?,
                    "cleanup must empty the slot holding the invalid non-mesh return",
                );

                stats.set_item("non_mesh", false)?;
                let mut recovered = object.evaluated_mesh(access, &depsgraph)?;
                assert_eq!(stat(&stats, "to_mesh")?, 2);
                recovered.close(access)?;
                assert_eq!(stat(&stats, "to_mesh_clear")?, 2);
                assert!(
                    slot_is_none(&stats)?,
                    "closing the valid mesh after extraction recovers must empty its slot",
                );
                Ok(())
            })
        })
        .expect("evaluated-mesh extraction-failure child must complete");
    }

    #[test]
    fn drop_success_clears_exactly_once_and_releases_slot() {
        const CHILD: &str = "BLR_EVALUATED_MESH_DROP_SUCCESS_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::objects::object::modifiers::tests::drop_success_clears_exactly_once_and_releases_slot",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let stats = install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            session.with_python(|access| {
                let (object, depsgraph) = fake_handles(py)?;
                let evaluated = object.evaluated_mesh(access, &depsgraph)?;
                drop(evaluated);
                assert_eq!(stat(&stats, "to_mesh_clear")?, 1);
                assert!(
                    slot_is_none(&stats)?,
                    "drop must empty the unclosed mesh slot"
                );

                let mut recovered = object.evaluated_mesh(access, &depsgraph)?;
                recovered.close(access)?;
                assert_eq!(stat(&stats, "to_mesh")?, 2);
                assert_eq!(stat(&stats, "to_mesh_clear")?, 2);
                assert!(
                    slot_is_none(&stats)?,
                    "explicit close after a drop and reacquire must empty the slot again",
                );
                Ok(())
            })
        })
        .expect("evaluated-mesh Drop-success child must complete");
    }

    #[test]
    fn to_mesh_and_cleanup_failures_preserve_both_errors() {
        const CHILD: &str = "BLR_EVALUATED_MESH_DUAL_FAILURE_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::objects::object::modifiers::tests::to_mesh_and_cleanup_failures_preserve_both_errors",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let stats = install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            let (object, depsgraph) = fake_handles(py)?;
            session.with_python(|access| {
                stats.set_item("to_mesh_error", true)?;
                stats.set_item("to_mesh_clear_error", true)?;

                let result = object.evaluated_mesh(access, &depsgraph);
                match result {
                    Err(BlError::PrimaryAndCleanup { primary, cleanup }) => {
                        assert!(
                            primary.to_string().contains("to_mesh failure"),
                            "the to_mesh exception must stay primary, got {primary:?}",
                        );
                        assert!(
                            cleanup.to_string().contains("to_mesh_clear failure"),
                            "clear failure must accompany the to_mesh error, got {cleanup:?}",
                        );
                    }
                    _ => panic!("expected both evaluated-mesh failures"),
                }
                assert_eq!(stat(&stats, "to_mesh")?, 1);
                assert_eq!(stat(&stats, "to_mesh_clear")?, 1);
                assert!(
                    !slot_is_none(&stats)?,
                    "the temporary allocated by the failed to_mesh must survive a failed clear",
                );

                let retry = object.evaluated_mesh(access, &depsgraph);
                assert!(
                    matches!(
                        retry,
                        Err(BlError::ValueError(message)) if message.contains("uncertain")
                    ),
                    "reacquisition must reject the uncertain slot left by the to_mesh exception",
                );
                assert_eq!(stat(&stats, "to_mesh")?, 1);
                Ok(())
            })?;

            clear_fake_slots(&stats)?;
            let handlers = py.import("bpy")?.getattr("app")?.getattr("handlers")?;
            handlers.getattr("load_pre")?.get_item(0)?.call0()?;
            handlers.getattr("load_post")?.get_item(0)?.call0()?;
            stats.set_item("to_mesh_error", false)?;
            stats.set_item("to_mesh_clear_error", false)?;
            session.with_python(|fresh_access| {
                let mut recovered = object.evaluated_mesh(fresh_access, &depsgraph)?;
                assert_eq!(stat(&stats, "to_mesh")?, 2);
                recovered.close(fresh_access)?;
                assert_eq!(stat(&stats, "to_mesh_clear")?, 2);
                assert!(
                    slot_is_none(&stats)?,
                    "after a document reload, explicit close must empty the recovered slot",
                );
                Ok(())
            })?;
            Ok(())
        })
        .expect("evaluated-mesh dual-failure child must complete");
    }

    #[test]
    fn explicit_clear_failure_is_not_retried_by_drop() {
        const CHILD: &str = "BLR_EVALUATED_MESH_CLOSE_FAILURE_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::objects::object::modifiers::tests::explicit_clear_failure_is_not_retried_by_drop",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let stats = install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            session.with_python(|access| {
                let (object, depsgraph) = fake_handles(py)?;
                stats.set_item("to_mesh_clear_error", true)?;

                let dropped = object.evaluated_mesh(access, &depsgraph)?;
                drop(dropped);
                assert_eq!(
                    stat(&stats, "to_mesh_clear")?,
                    1,
                    "Drop must attempt cleanup once for an unclosed evaluated mesh"
                );

                let (explicit_object, _) = fake_handles(py)?;
                let mut evaluated = explicit_object.evaluated_mesh(access, &depsgraph)?;

                assert!(
                    evaluated.close(access).is_err(),
                    "the first explicit close must report the injected clear failure",
                );
                assert_eq!(stat(&stats, "to_mesh_clear")?, 2);
                assert!(
                    !slot_is_none(&stats)?,
                    "the temporary must remain in Blender's slot after explicit clear fails",
                );
                assert!(
                    evaluated.close(access).is_ok(),
                    "closing the consumed guard again must be a successful no-op",
                );
                drop(evaluated);
                assert_eq!(
                    stat(&stats, "to_mesh_clear")?,
                    2,
                    "Drop must not retry a failed explicit cleanup"
                );
                Ok(())
            })
        })
        .expect("evaluated-mesh close-failure child must complete");
    }

    #[test]
    fn nested_acquisition_is_rejected_before_slot_replacement() {
        const CHILD: &str = "BLR_EVALUATED_MESH_NESTED_ACQUISITION_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::objects::object::modifiers::tests::nested_acquisition_is_rejected_before_slot_replacement",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let stats = install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            session.with_python(|access| {
                let (object, depsgraph) = fake_handles(py)?;
                let mut outer = object.evaluated_mesh(access, &depsgraph)?;

                let nested = object.evaluated_mesh(access, &depsgraph);
                assert!(
                    matches!(
                        nested,
                        Err(BlError::ValueError(message))
                            if message.contains("already has an outstanding")
                    ),
                    "nested acquisition must report the outstanding mesh reservation",
                );
                assert_eq!(stat(&stats, "to_mesh")?, 1);
                assert_eq!(stat(&stats, "replaced")?, 0);
                assert_eq!(stat(&stats, "to_mesh_clear")?, 0);
                assert!(
                    !slot_is_none(&stats)?,
                    "nested acquisition must preserve the outer slot"
                );

                outer.close(access)?;
                assert_eq!(stat(&stats, "to_mesh_clear")?, 1);
                assert!(
                    slot_is_none(&stats)?,
                    "the original guard must still clear its slot after nested acquisition fails",
                );
                Ok(())
            })
        })
        .expect("nested evaluated-mesh child must complete");
    }

    #[test]
    fn unrelated_collection_unlink_invalidates_evaluated_reservation() {
        const CHILD: &str = "BLR_EVALUATED_MESH_UNRELATED_UNLINK_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::objects::object::modifiers::tests::unrelated_collection_unlink_invalidates_evaluated_reservation",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let stats = install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            session.with_python(|access| {
                let (object, depsgraph) = fake_handles(py)?;
                let mut outer = object.evaluated_mesh(access, &depsgraph)?;
                let (unrelated, _) = fake_handles(py)?;
                let collection = fake_collection(py, &unrelated)?;

                collection.unlink_object(access, &unrelated)?;
                assert_eq!(stat(&stats, "unlinks")?, 1);
                let nested = object.evaluated_mesh(access, &depsgraph);
                assert!(
                    matches!(
                        nested,
                        Err(BlError::ValueError(message))
                            if message.contains("invalidated by a dependency-graph change")
                    ),
                    "unlinking an unrelated object must invalidate the mesh reservation",
                );
                assert_eq!(stat(&stats, "to_mesh")?, 1);
                assert_eq!(stat(&stats, "replaced")?, 0);
                assert_eq!(stat(&stats, "to_mesh_clear")?, 0);

                let close_error = outer
                    .close(access)
                    .expect_err("a graph mutation invalidates every evaluated reservation");
                assert!(
                    matches!(
                        close_error,
                        BlError::ValueError(message) if message.contains("owner was invalidated")
                    ),
                    "close after an unrelated unlink must report invalidated ownership",
                );
                assert_eq!(stat(&stats, "to_mesh_clear")?, 0);
                assert!(
                    !slot_is_none(&stats)?,
                    "the invalidated guard must preserve the temporary after an unrelated unlink",
                );
                Ok(())
            })
        })
        .expect("unrelated collection-unlink child must complete");
    }

    #[test]
    fn rejected_collection_unlink_preserves_evaluated_reservation() {
        const CHILD: &str = "BLR_EVALUATED_MESH_REJECTED_UNLINK_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::objects::object::modifiers::tests::rejected_collection_unlink_preserves_evaluated_reservation",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let stats = install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            session.with_python(|access| {
                let (object, depsgraph) = fake_handles(py)?;
                let mut outer = object.evaluated_mesh(access, &depsgraph)?;
                let wrong: Collection = py
                    .import("bpy")?
                    .getattr("types")?
                    .getattr("Collection")?
                    .call0()?
                    .extract()?;

                let rejection = wrong
                    .unlink_object(access, &object)
                    .expect_err("wrong-collection unlink must fail before dispatch");
                assert!(
                    matches!(
                        rejection,
                        BlError::ValueError(message) if message.contains("not a member")
                    ),
                    "unlink preflight must report that the object is absent from the collection",
                );

                let Err(nested) = object.evaluated_mesh(access, &depsgraph) else {
                    panic!(
                        "a proven preflight rejection must preserve the outstanding reservation"
                    );
                };
                assert!(
                    matches!(
                        nested,
                        BlError::ValueError(message)
                            if message.contains("already has an outstanding")
                    ),
                    "rejected unlink must leave the original mesh reserved against reacquisition",
                );
                assert_eq!(stat(&stats, "unlinks")?, 0);
                assert_eq!(stat(&stats, "to_mesh")?, 1);
                outer.close(access)?;
                assert_eq!(stat(&stats, "to_mesh_clear")?, 1);
                assert!(
                    slot_is_none(&stats)?,
                    "after unlink preflight rejects, the original owner must still clear its slot",
                );
                Ok(())
            })
        })
        .expect("rejected unlink child must complete");
    }

    #[test]
    fn rejected_delete_preserves_evaluated_reservation() {
        const CHILD: &str = "BLR_EVALUATED_MESH_REJECTED_DELETE_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::objects::object::modifiers::tests::rejected_delete_preserves_evaluated_reservation",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let stats = install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            session.with_python(|access| {
                let (object, depsgraph) = fake_handles(py)?;
                let mut outer = object.evaluated_mesh(access, &depsgraph)?;
                let unregistered: Object = py
                    .import("bpy")?
                    .getattr("types")?
                    .getattr("Object")?
                    .call0()?
                    .extract()?;

                let rejection = unregistered
                    .delete(access)
                    .expect_err("delete must fail before dispatch for an unregistered object");
                assert!(
                    matches!(
                        rejection,
                        BlError::ValueError(message) if message.contains("not present")
                    ),
                    "delete preflight must report that the target is absent from blend data",
                );

                let Err(nested) = object.evaluated_mesh(access, &depsgraph) else {
                    panic!("a proven delete preflight rejection must preserve the outstanding reservation");
                };
                assert!(
                    matches!(
                        nested,
                        BlError::ValueError(message)
                            if message.contains("already has an outstanding")
                    ),
                    "rejected deletion must keep the reservation blocking a second acquisition",
                );
                assert_eq!(stat(&stats, "deleted")?, 0);
                assert_eq!(stat(&stats, "to_mesh")?, 1);
                outer.close(access)?;
                assert_eq!(stat(&stats, "to_mesh_clear")?, 1);
                assert!(
                    slot_is_none(&stats)?,
                    "the original guard must still clear the temporary after delete is rejected",
                );
                Ok(())
            })
        })
        .expect("rejected delete child must complete");
    }

    #[test]
    fn collection_unlink_poison_owner_evaluated_reservation() {
        const CHILD: &str = "BLR_EVALUATED_MESH_OWNER_UNLINK_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::objects::object::modifiers::tests::collection_unlink_poison_owner_evaluated_reservation",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let stats = install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            session.with_python(|access| {
                let (object, depsgraph) = fake_handles(py)?;
                let mut outer = object.evaluated_mesh(access, &depsgraph)?;
                let collection = fake_collection(py, &object)?;

                collection.unlink_object(access, &object)?;
                assert_eq!(stat(&stats, "unlinks")?, 1);
                let nested = object.evaluated_mesh(access, &depsgraph);
                assert!(
                    matches!(
                        nested,
                        Err(BlError::ValueError(message))
                            if message.contains("invalidated by a dependency-graph change")
                    ),
                    "unlinking the owner must block reacquisition through its invalidated slot",
                );
                assert_eq!(stat(&stats, "to_mesh")?, 1);
                assert_eq!(stat(&stats, "replaced")?, 0);
                assert_eq!(stat(&stats, "to_mesh_clear")?, 0);

                let close_error = outer
                    .close(access)
                    .expect_err("an owner invalidated by unlink cannot safely clear the temporary");
                assert!(
                    matches!(
                        close_error,
                        BlError::ValueError(message)
                            if message.contains("owner was invalidated")
                    ),
                    "the guard must report invalidated ownership when its object is unlinked",
                );
                assert_eq!(stat(&stats, "to_mesh_clear")?, 0);
                assert!(
                    !slot_is_none(&stats)?,
                    "closing the unlinked owner's guard must leave the temporary in place",
                );
                Ok(())
            })
        })
        .expect("owner collection-unlink child must complete");
    }

    #[test]
    fn concurrent_slot_reservations_are_exclusive() {
        use std::sync::{Arc, Barrier};

        const CHILD: &str = "BLR_EVALUATED_MESH_CONCURRENT_RESERVATION_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::objects::object::modifiers::tests::concurrent_slot_reservations_are_exclusive",
                CHILD,
                "1",
            );
            return;
        }

        // SessionAccess is deliberately thread-affine, so concurrent Python calls cannot be
        // issued safely. Exercise the thread-safe scalar reservation seam directly instead. The
        // child process isolates this assertion from other parallel tests that deliberately call
        // the process-global evaluated-mesh invalidator.
        let epoch = 0x5e09_0000_0000_0001;
        let evaluated_object = usize::MAX - 0x5e09;
        let barrier = Arc::new(Barrier::new(3));
        let workers = (0..2)
            .map(|_| {
                let barrier = Arc::clone(&barrier);
                thread::spawn(move || {
                    barrier.wait();
                    EvaluatedMeshReservation::reserve(epoch, 0x5e09, evaluated_object)
                })
            })
            .collect::<Vec<_>>();

        barrier.wait();
        let mut results = workers
            .into_iter()
            .map(|worker| worker.join().expect("reservation worker must complete"));
        let first = results.next().expect("first reservation result");
        let second = results.next().expect("second reservation result");
        let (winner, loser) = match (first, second) {
            (Ok(winner), Err(loser)) | (Err(loser), Ok(winner)) => (winner, loser),
            (Ok(_), Ok(_)) => panic!("concurrent reservations both succeeded"),
            (Err(first), Err(second)) => {
                panic!("concurrent reservations both failed: {first}; {second}")
            }
        };
        assert!(
            matches!(
                loser,
                BlError::ValueError(message) if message.contains("already has an outstanding")
            ),
            "the losing worker must report the winning worker's outstanding reservation",
        );
        drop(winner);
    }

    #[test]
    fn non_mesh_and_cleanup_failures_poison_slot_without_retry() {
        const CHILD: &str = "BLR_EVALUATED_MESH_NON_MESH_DUAL_FAILURE_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::objects::object::modifiers::tests::non_mesh_and_cleanup_failures_poison_slot_without_retry",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let stats = install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            session.with_python(|access| {
                let (object, depsgraph) = fake_handles(py)?;
                stats.set_item("non_mesh", true)?;
                stats.set_item("to_mesh_clear_error", true)?;

                let result = object.evaluated_mesh(access, &depsgraph);
                match result {
                    Err(BlError::PrimaryAndCleanup { primary, cleanup }) => {
                        assert!(
                            primary.to_string().contains("not a mesh"),
                            "the primary error must identify the non-mesh return, got {primary:?}",
                        );
                        assert!(
                            cleanup.to_string().contains("to_mesh_clear failure"),
                            "the clear error must accompany the extraction error, got {cleanup:?}",
                        );
                    }
                    _ => panic!("expected non-mesh and cleanup failures"),
                }
                assert_eq!(stat(&stats, "to_mesh")?, 1);
                assert_eq!(stat(&stats, "to_mesh_clear")?, 1);
                assert!(
                    !slot_is_none(&stats)?,
                    "failed extraction and cleanup must leave the non-mesh return in the slot",
                );

                let retry = object.evaluated_mesh(access, &depsgraph);
                assert!(
                    matches!(
                        retry,
                        Err(BlError::ValueError(message)) if message.contains("uncertain")
                    ),
                    "reacquisition must reject the uncertain slot left after extraction fails",
                );
                assert_eq!(stat(&stats, "to_mesh")?, 1);
                assert_eq!(stat(&stats, "replaced")?, 0);
                Ok(())
            })
        })
        .expect("non-mesh evaluated-mesh child must complete");
    }

    #[test]
    fn callback_and_cleanup_failures_preserve_both_errors_and_poison_slot() {
        const CHILD: &str = "BLR_EVALUATED_MESH_CALLBACK_DUAL_FAILURE_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::objects::object::modifiers::tests::callback_and_cleanup_failures_preserve_both_errors_and_poison_slot",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let stats = install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            session.with_python(|access| {
                let (object, depsgraph) = fake_handles(py)?;
                stats.set_item("to_mesh_clear_error", true)?;

                let result: Result<()> = object.with_evaluated_mesh(
                    access,
                    &depsgraph,
                    DataLayers::Minimal,
                    |_access, _evaluated| Err(BlError::ValueError("callback failure".to_owned())),
                );
                match result {
                    Err(BlError::PrimaryAndCleanup { primary, cleanup }) => {
                        assert!(
                            primary.to_string().contains("callback failure"),
                            "the user callback error must stay primary, got {primary:?}",
                        );
                        assert!(
                            cleanup.to_string().contains("to_mesh_clear failure"),
                            "the clear error must accompany the callback error, got {cleanup:?}",
                        );
                    }
                    _ => panic!("expected callback and cleanup failures"),
                }
                assert_eq!(stat(&stats, "to_mesh")?, 1);
                assert_eq!(stat(&stats, "to_mesh_clear")?, 1);
                assert!(
                    !slot_is_none(&stats)?,
                    "a failed clear after the callback error must leave the temporary in its slot",
                );

                let retry = object.evaluated_mesh(access, &depsgraph);
                assert!(
                    matches!(
                        retry,
                        Err(BlError::ValueError(message)) if message.contains("uncertain")
                    ),
                    "reacquisition must reject the uncertain slot left by failed callback cleanup",
                );
                assert_eq!(stat(&stats, "to_mesh")?, 1);
                assert_eq!(stat(&stats, "replaced")?, 0);
                Ok(())
            })
        })
        .expect("callback evaluated-mesh child must complete");
    }

    #[test]
    fn document_epoch_blocks_pointer_reuse_from_clearing_new_slot() {
        const CHILD: &str = "BLR_EVALUATED_MESH_EPOCH_POINTER_REUSE_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::objects::object::modifiers::tests::document_epoch_blocks_pointer_reuse_from_clearing_new_slot",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let stats = install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            let (object, depsgraph) = fake_handles(py)?;
            let mut old =
                session.with_python(|access| object.evaluated_mesh(access, &depsgraph))?;

            clear_fake_slots(&stats)?;
            let handlers = py.import("bpy")?.getattr("app")?.getattr("handlers")?;
            handlers.getattr("load_pre")?.get_item(0)?.call0()?;
            handlers.getattr("load_post")?.get_item(0)?.call0()?;

            session.with_python(|fresh_access| {
                let mut current = object.evaluated_mesh(fresh_access, &depsgraph)?;
                assert_eq!(stat(&stats, "to_mesh")?, 2);
                assert_eq!(stat(&stats, "to_mesh_clear")?, 0);

                let stale_read = old.positions(fresh_access);
                assert!(
                    matches!(
                        stale_read,
                        Err(BlError::StaleDocument {
                            actual_epoch: Some(_),
                            ..
                        })
                    ),
                    "old mesh reads must report the newer document epoch, got {stale_read:?}",
                );
                assert_eq!(
                    stat(&stats, "mesh_reads")?,
                    0,
                    "stale geometry reads must be rejected before Python collection access"
                );

                assert!(
                    matches!(
                        old.close(fresh_access),
                        Err(BlError::StaleDocument {
                            actual_epoch: Some(_),
                            ..
                        })
                    ),
                    "closing the old mesh must report that it belongs to a superseded epoch",
                );
                assert!(
                    matches!(
                        old.positions(fresh_access),
                        Err(BlError::ResourceClosed {
                            resource: "EvaluatedMesh"
                        })
                    ),
                    "the rejected stale close must still consume the old mesh guard",
                );
                assert_eq!(stat(&stats, "to_mesh_clear")?, 0);
                assert!(
                    !slot_is_none(&stats)?,
                    "the stale guard must leave the new document's mesh in the reused slot",
                );

                current.close(fresh_access)?;
                assert_eq!(stat(&stats, "to_mesh_clear")?, 1);
                assert!(
                    slot_is_none(&stats)?,
                    "the new document's guard must be able to clear the reused slot",
                );
                Ok(())
            })?;
            Ok(())
        })
        .expect("document epoch evaluated-mesh child must complete");
    }

    #[test]
    fn deleted_owner_poison_prevents_same_epoch_pointer_reuse() {
        const CHILD: &str = "BLR_EVALUATED_MESH_DELETED_OWNER_REUSE_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::objects::object::modifiers::tests::deleted_owner_poison_prevents_same_epoch_pointer_reuse",
                CHILD,
                "1",
            );
            return;
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let stats = install_fake_bpy(py)?;
            let session = BlenderSession::from_attached(py)?;
            session.with_python(|access| {
                let (object, depsgraph) = fake_handles(py)?;
                let old_pointer: usize = object.bind(py).call_method0("as_pointer")?.extract()?;
                let mut old = object.evaluated_mesh(access, &depsgraph)?;

                object.delete(access)?;
                assert_eq!(stat(&stats, "deleted")?, 1);

                let (replacement, replacement_depsgraph) = fake_handles(py)?;
                replacement.bind(py).setattr("_pointer", old_pointer)?;
                let mut current = replacement.evaluated_mesh(access, &replacement_depsgraph)?;
                assert_eq!(stat(&stats, "to_mesh")?, 2);
                assert_eq!(stat(&stats, "replaced")?, 1);
                assert_eq!(stat(&stats, "to_mesh_clear")?, 0);

                let old_close = old.close(access);
                assert!(
                    matches!(
                        old_close,
                        Err(BlError::ValueError(message))
                            if message.contains("owner was invalidated")
                    ),
                    "closing the deleted owner's mesh must report invalidation at {old_pointer:#x}",
                );
                assert_eq!(stat(&stats, "to_mesh_clear")?, 0);
                assert!(
                    !slot_is_none(&stats)?,
                    "the deleted owner's guard must leave the replacement mesh in its slot",
                );

                current.close(access)?;
                assert_eq!(stat(&stats, "to_mesh_clear")?, 1);
                assert!(
                    slot_is_none(&stats)?,
                    "the replacement owner must clear its own mesh after same-epoch pointer reuse",
                );
                Ok(())
            })
        })
        .expect("deleted-owner pointer-reuse child must complete");
    }
}
