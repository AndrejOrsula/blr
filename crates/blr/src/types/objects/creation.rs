//! Private object-creation policy shared by operator-backed constructors.

use pyo3::intern;
use pyo3::prelude::{Bound, Py, PyAny, PyAnyMethods, Python};
use pyo3::types::PyDict;

use crate::bpy;
use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::types::objects::mesh_geometry;
use crate::utils::transaction::RollbackRunner;
use crate::utils::{python_helpers, transaction};
use blr_sys::PyObjectBase;
use blr_sys::bpy::types::{Armature, Collection, Object};
use pyo3::PyResult;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct DatablockIdentity {
    pointer: usize,
    session_uid: i64,
}

/// Captures the two stable identity witnesses available on Blender ID values before a typed
/// generated wrapper is extracted.  The raw Python value is the ownership witness; these fields
/// let rollback re-find only that exact ID if Blender has refreshed the collection wrapper.
fn datablock_identity(value: &Bound<'_, PyAny>) -> Result<DatablockIdentity> {
    Ok(DatablockIdentity {
        pointer: python_helpers::rna_pointer(value)?,
        session_uid: value
            .getattr(intern!(value.py(), "session_uid"))?
            .extract()?,
    })
}

/// Runs one fenced dispatch, then checks that the plan's document survived it.
fn checked_dispatch<T>(
    access: SessionAccess<'_, '_>,
    document_epoch: u64,
    dispatch: impl FnOnce() -> PyResult<T>,
) -> Result<T> {
    let primary = mesh_geometry::fenced(dispatch);
    python_helpers::finish_with_cleanup(primary, access.ensure_document_epoch(document_epoch))
}

fn find_datablock(
    collection: &Bound<'_, PyAny>,
    expected: DatablockIdentity,
) -> Result<Option<Py<PyAny>>> {
    for item in collection.try_iter()? {
        let item = item?;
        if datablock_identity(&item)? == expected {
            return Ok(Some(item.unbind()));
        }
    }
    Ok(None)
}

fn datablock_identities(collection: &Bound<'_, PyAny>) -> Result<Vec<DatablockIdentity>> {
    let mut identities = Vec::new();
    for item in collection.try_iter()? {
        identities.push(datablock_identity(&item?)?);
    }
    Ok(identities)
}

/// Removes only the ID represented by the exact raw handle returned by this constructor.
///
/// Identity is proven at cleanup time, immediately before the collection lookup. An owned ID that
/// is already absent from the collection counts as cleaned and returns `Ok(())` without a remove
/// call. An unreadable owned identity, an ID that disappears between the identity scan and its
/// lookup, or a failed readback is returned as a cleanup error; no name-based or wrapper-identity
/// fallback is safe after an uncertain mutation. When the ID is present, the remove dispatch
/// invalidates evaluated reservations before the absence readback; an unrelated or pointer-reused
/// ID is never passed to Blender. Readback requires the complete collection identity sequence to
/// equal its pre-removal sequence with exactly this ID removed.
pub(crate) fn remove_owned_datablock(
    py: Python<'_>,
    collection: &Bound<'_, PyAny>,
    owned: &Py<PyAny>,
) -> Result<()> {
    remove_owned_datablock_with_check(py, collection, owned, || Ok(()))
}

fn remove_owned_datablock_with_check(
    py: Python<'_>,
    collection: &Bound<'_, PyAny>,
    owned: &Py<PyAny>,
    check: impl Fn() -> Result<()>,
) -> Result<()> {
    use pyo3::types::PyDictMethods;

    check()?;
    let expected = datablock_identity(owned.bind(py))?;
    let before = datablock_identities(collection)?;
    let Some(index) = before.iter().position(|identity| *identity == expected) else {
        return Ok(());
    };
    let Some(value) = find_datablock(collection, expected)? else {
        return Err(BlError::ValueError(format!(
            "owned datablock identity {expected:?} disappeared during rollback lookup"
        )));
    };
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "do_unlink"), true)?;
    mesh_geometry::fenced(|| {
        collection.call_method(intern!(py, "remove"), (value.bind(py),), Some(&kwargs))
    })?;
    check()?;
    let after = datablock_identities(collection)?;
    let mut expected_after = before;
    expected_after.remove(index);
    if after != expected_after {
        return Err(BlError::ValueError(format!(
            "owned datablock rollback changed unexpected identities: expected {expected_after:?}, got {after:?}"
        )));
    }
    Ok(())
}

pub(crate) fn remove_owned_datablock_for_access(
    access: SessionAccess<'_, '_>,
    document_epoch: u64,
    py: Python<'_>,
    collection: &Bound<'_, PyAny>,
    owned: &Py<PyAny>,
) -> Result<()> {
    remove_owned_datablock_with_check(py, collection, owned, || {
        access.ensure_document_epoch(document_epoch)
    })
}

/// Registers exact raw-ID cleanup before any identity proof or generated-wrapper extraction.
///
/// The proof remains a non-restorable step so an unavailable pointer/UID becomes an explicit
/// partial mutation while the already-registered cleanup still gets one attempt.
pub(crate) fn register_datablock_rollback<'a, 'py>(
    runner: &mut RollbackRunner<'a>,
    py: Python<'py>,
    collection: &Bound<'py, PyAny>,
    raw: &Bound<'py, PyAny>,
) -> Result<()>
where
    'py: 'a,
{
    let rollback_collection = collection.clone();
    let rollback_value = raw.clone().unbind();
    runner.register_rollback(move || {
        remove_owned_datablock(py, &rollback_collection, &rollback_value)
    });
    runner.non_restorable_step(|| datablock_identity(raw))?;
    Ok(())
}

fn register_datablock_rollback_for_access<'a, 'py>(
    runner: &mut RollbackRunner<'a>,
    access: SessionAccess<'a, 'py>,
    document_epoch: u64,
    py: Python<'py>,
    collection: &Bound<'py, PyAny>,
    raw: &Bound<'py, PyAny>,
) -> Result<()>
where
    'py: 'a,
{
    let rollback_collection = collection.clone();
    let rollback_value = raw.clone().unbind();
    runner.register_rollback(move || {
        remove_owned_datablock_for_access(
            access,
            document_epoch,
            py,
            &rollback_collection,
            &rollback_value,
        )
    });
    runner.non_restorable_step(|| datablock_identity(raw))?;
    Ok(())
}

fn run_irreversible_creation<T>(
    operation: &'static str,
    create: impl FnOnce() -> Result<()>,
    resolve: impl FnOnce() -> Result<T>,
) -> Result<T> {
    // The adapter classifies pre-dispatch failures as proven preflight errors and invocation or
    // status failures as possibly mutated. Preserve that distinction instead of putting every
    // create error through the transaction's irreversible wrapper.
    create()?;
    transaction::run(operation, |runner| {
        // The successful dispatch has no safe inverse. Count it before resolution so any
        // resolution/readback failure is reported as a partial mutation.
        runner.irreversible_step(|| Ok(()))?;
        resolve()
    })
}

fn snapshot_object_session_uids(py: Python<'_>) -> Result<BTreeSet<i64>> {
    use blr_sys::bpy::types::{BlendDataMethods, IDMethods};

    let mut session_uids = BTreeSet::new();
    for object in bpy::data(py)?.objects(py)?.iter(py)? {
        session_uids.insert(object.session_uid(py).map_err(BlError::from)?);
    }
    Ok(session_uids)
}

fn resolve_new_active_object<T>(
    preexisting_object_uids: &BTreeSet<i64>,
    resolve_active: impl FnOnce() -> Result<Option<T>>,
    session_uid: impl FnOnce(&T) -> Result<i64>,
) -> Result<T> {
    let active = resolve_active()?.ok_or_else(|| {
        BlError::ValueError(
            "Blender creation operator returned without an active object".to_owned(),
        )
    })?;
    let active_uid = session_uid(&active)?;
    if preexisting_object_uids.contains(&active_uid) {
        return Err(BlError::ValueError(format!(
            "Blender creation operator did not produce a new active object: session_uid {active_uid} was already present in pre-operation bpy.data.objects"
        )));
    }
    Ok(active)
}

fn validate_data_transform(operation: &str, location: [f64; 3], rotation: [f64; 3]) -> Result<()> {
    for (parameter, values) in [("location", location), ("rotation", rotation)] {
        for value in values {
            if !value.is_finite() || value.abs() > f64::from(f32::MAX) {
                return Err(BlError::ValueError(format!(
                    "{operation} parameter '{parameter}' must contain only finite values representable as Blender f32 (got {value})"
                )));
            }
        }
    }
    Ok(())
}

/// Runs one Blender add operator and resolves the new active object.
///
/// Every pre-operation object's stable `session_uid` is captured before invoking Blender;
/// returning any of those UIDs does not prove that a new object was created and is reported as a
/// partial mutation. The operator has no usable inverse until Blender hands back the object, so a
/// failed operator or active-object resolution is explicitly reported as a partial mutation.
pub(crate) fn operator_created_object(
    access: SessionAccess<'_, '_>,
    module: &'static str,
    operator: &'static str,
    kwargs: &Bound<'_, PyDict>,
) -> Result<Object> {
    use blr_sys::bpy::types::IDMethods;

    let py = access.checked_python()?;
    let document_epoch = access.temp_override_epoch()?;
    let preexisting_object_uids = snapshot_object_session_uids(py)?;
    run_irreversible_creation(
        "create object through Blender operator",
        || bpy::ops_call(py, module, operator, kwargs).map(|_| ()),
        || {
            access.ensure_document_epoch(document_epoch)?;
            resolve_new_active_object(
                &preexisting_object_uids,
                || bpy::context_manifest::active_object(py),
                |object| object.session_uid(py).map_err(BlError::from),
            )
        },
    )
}

pub(crate) fn collection_instance(
    access: SessionAccess<'_, '_>,
    collection: &Collection,
    location: [f64; 3],
) -> Result<Object> {
    use blr_sys::bpy::types::ViewLayerMethods;

    validate_data_transform("collection instance", location, [0.0; 3])?;
    let py = access.checked_python()?;
    let document_epoch = access.temp_override_epoch()?;
    let objects = py
        .import(intern!(py, "bpy"))?
        .getattr(intern!(py, "data"))?
        .getattr(intern!(py, "objects"))?;
    let scene_objects =
        python_helpers::scene_master_collection(py)?.getattr(intern!(py, "objects"))?;
    let view_layer = bpy::context::view_layer(py)?.ok_or_else(|| {
        BlError::ValueError(
            "Blender context has no view layer to synchronize a new collection instance".to_owned(),
        )
    })?;
    transaction::run("create collection instance", |runner| {
        let raw_object = runner.non_restorable_step(|| {
            checked_dispatch(access, document_epoch, || {
                objects.call_method1(intern!(py, "new"), ("Collection Instance", py.None()))
            })
        })?;
        // Register the exact raw ID before any fallible identity proof or generated-wrapper
        // extraction. Those failures must still attempt cleanup of this constructor's object.
        register_datablock_rollback_for_access(
            runner,
            access,
            document_epoch,
            py,
            &objects,
            &raw_object,
        )?;
        let object: Object = runner.non_restorable_step(|| Ok(raw_object.extract()?))?;
        let bound = object.bind(py);
        runner.non_restorable_step(|| {
            checked_dispatch(access, document_epoch, || {
                bound.setattr(intern!(py, "instance_type"), "COLLECTION")
            })
        })?;
        runner.non_restorable_step(|| {
            checked_dispatch(access, document_epoch, || {
                bound.setattr(intern!(py, "instance_collection"), collection.bind(py))
            })
        })?;
        runner.non_restorable_step(|| {
            checked_dispatch(access, document_epoch, || {
                bound.setattr(intern!(py, "location"), location)
            })
        })?;
        runner.non_restorable_step(|| {
            checked_dispatch(access, document_epoch, || {
                scene_objects.call_method1(intern!(py, "link"), (bound,))
            })
        })?;
        runner.irreversible_step(|| {
            checked_dispatch(access, document_epoch, || view_layer.update(py))
        })?;
        Ok(object)
    })
}

pub(crate) fn armature_object(
    access: SessionAccess<'_, '_>,
    location: [f64; 3],
    rotation: [f64; 3],
) -> Result<Object> {
    use blr_sys::bpy::types::ViewLayerMethods;

    validate_data_transform("armature object", location, rotation)?;
    let py = access.checked_python()?;
    let document_epoch = access.temp_override_epoch()?;
    let data = py
        .import(intern!(py, "bpy"))?
        .getattr(intern!(py, "data"))?;
    let armatures = data.getattr(intern!(py, "armatures"))?;
    let objects = data.getattr(intern!(py, "objects"))?;
    let scene_objects =
        python_helpers::scene_master_collection(py)?.getattr(intern!(py, "objects"))?;
    let view_layer = bpy::context::view_layer(py)?.ok_or_else(|| {
        BlError::ValueError(
            "Blender context has no view layer to synchronize a new armature object".to_owned(),
        )
    })?;
    transaction::run("create armature object", |runner| {
        let raw_armature = runner.non_restorable_step(|| {
            checked_dispatch(access, document_epoch, || {
                armatures.call_method1(intern!(py, "new"), ("Armature",))
            })
        })?;
        // Keep the raw returned ID as the rollback witness before identity proof or extraction can
        // fail.
        register_datablock_rollback_for_access(
            runner,
            access,
            document_epoch,
            py,
            &armatures,
            &raw_armature,
        )?;
        let armature: Armature = runner.non_restorable_step(|| Ok(raw_armature.extract()?))?;

        let raw_object = runner.non_restorable_step(|| {
            checked_dispatch(access, document_epoch, || {
                objects.call_method1(intern!(py, "new"), ("Armature", armature.bind(py)))
            })
        })?;
        register_datablock_rollback_for_access(
            runner,
            access,
            document_epoch,
            py,
            &objects,
            &raw_object,
        )?;
        let object: Object = runner.non_restorable_step(|| Ok(raw_object.extract()?))?;
        let bound = object.bind(py);
        runner.non_restorable_step(|| {
            checked_dispatch(access, document_epoch, || {
                bound.setattr(intern!(py, "location"), location)
            })
        })?;
        runner.non_restorable_step(|| {
            checked_dispatch(access, document_epoch, || {
                bound.setattr(intern!(py, "rotation_euler"), rotation)
            })
        })?;
        runner.non_restorable_step(|| {
            checked_dispatch(access, document_epoch, || {
                scene_objects.call_method1(intern!(py, "link"), (bound,))
            })
        })?;
        // A direct collection link leaves the active view layer's object collection stale until
        // explicitly synchronized. Context-scoped mode operations resolve receivers there.
        runner.irreversible_step(|| {
            checked_dispatch(access, document_epoch, || view_layer.update(py))
        })?;
        Ok(object)
    })
}

#[cfg(test)]
mod tests {
    use pyo3::types::PyDictMethods;

    use super::*;
    use crate::utils::test_tracing;

    #[derive(Debug)]
    struct FakeObject {
        session_uid: i64,
    }

    #[test]
    fn operator_creation_preserves_preflight_failure() {
        let operator_error = run_irreversible_creation(
            "record creation",
            || Err(BlError::ValueError("operator failed".to_owned())),
            || Ok(1),
        )
        .expect_err("operator failure must fail");
        assert!(
            matches!(
                operator_error,
                BlError::ValueError(message) if message == "operator failed"
            ),
            "operator failure should remain unchanged before dispatch"
        );

        let resolution_error = run_irreversible_creation(
            "record creation",
            || Ok(()),
            || Err::<i32, _>(BlError::ValueError("resolution failed".to_owned())),
        )
        .expect_err("resolution failure must fail");
        assert!(
            matches!(
                resolution_error,
                BlError::PartialMutation {
                    operation: "record creation",
                    completed_steps: 1,
                    ..
                }
            ),
            "resolution failure after dispatch should report one completed step"
        );
    }

    #[test]
    fn unprovable_datablock_identity_is_partial_with_cleanup_diagnostic() {
        use std::ffi::CString;

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let globals = PyDict::new(py);
            let code = CString::new(
                "class BadId:\n    def as_pointer(self):\n        raise RuntimeError('pointer unavailable')\nbad = BadId()\ncollection = []\n",
            )
            .expect("fake identity source has no interior NUL");
            py.run(code.as_c_str(), Some(&globals), None)?;
            let bad = globals
                .get_item("bad")?
                .ok_or_else(|| BlError::ValueError("bad identity missing".to_owned()))?;
            let collection = globals
                .get_item("collection")?
                .ok_or_else(|| BlError::ValueError("fake collection missing".to_owned()))?;

            let result: Result<()> = transaction::run("create fake datablock", |runner| {
                register_datablock_rollback(runner, py, &collection, &bad)?;
                Ok(())
            });
            assert!(
                matches!(
                    result,
                    Err(BlError::PrimaryAndCleanup { primary, cleanup })
                        if matches!(
                            primary.as_ref(),
                            BlError::PartialMutation {
                                operation: "create fake datablock",
                                completed_steps: 0,
                                source,
                            } if matches!(source.as_ref(), BlError::PyError(_))
                        )
                        && matches!(cleanup.as_ref(), BlError::PyError(_))
                ),
                "identity proof and cleanup failures should remain paired"
            );
            Ok(())
        })
        .expect("identity failure test must initialize Python");
    }

    #[test]
    fn owned_datablock_cleanup_rejects_noop_or_collateral_removal() {
        use std::ffi::CString;
        let _python = test_tracing::python_test_lock();

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let globals = PyDict::new(py);
            let code = CString::new(
                "class Id:\n    def __init__(self, pointer, uid, name):\n        self.pointer, self.session_uid, self.name = pointer, uid, name\n    def as_pointer(self):\n        return self.pointer\nclass Collection:\n    def __init__(self, mode):\n        self.mode = mode\n        self.items = [Id(11, 101, 'foreign'), Id(22, 202, 'owned')]\n    def __iter__(self):\n        return iter(self.items)\n    def remove(self, value, **kwargs):\n        if self.mode == 'noop':\n            return\n        if self.mode == 'collateral':\n            self.items = [item for item in self.items if item is not value and item.name != 'foreign']\n            return\n        self.items.remove(value)\ndef make_collection(mode):\n    return Collection(mode)\n",
            )
            .expect("fake cleanup source has no interior NUL");
            py.run(code.as_c_str(), Some(&globals), None)?;
            let factory = globals
                .get_item("make_collection")?
                .ok_or_else(|| BlError::ValueError("fake collection factory missing".to_owned()))?;

            for mode in ["ok", "noop", "collateral"] {
                let collection = factory.call1((mode,))?;
                let items = collection.getattr(intern!(py, "items"))?;
                let owned = items.get_item(1)?.unbind();
                let result = remove_owned_datablock(py, &collection, &owned);
                match mode {
                    "ok" => {
                        result?;
                        let items = collection.getattr(intern!(py, "items"))?;
                        assert_eq!(items.len()?, 1);
                        assert_eq!(
                            items
                                .get_item(0)?
                                .getattr(intern!(py, "name"))?
                                .extract::<String>()?,
                            "foreign"
                        );
                    }
                    "noop" | "collateral" => {
                        assert!(
                            matches!(
                                result,
                                Err(BlError::ValueError(message))
                                    if message.contains("owned datablock rollback")
                            ),
                            "cleanup should reject {mode} removal"
                        );
                    }
                    _ => unreachable!(),
                }
            }
            Ok(())
        })
        .expect("cleanup identity test must initialize Python");
    }

    #[test]
    fn operator_creation_success_returns_resolved_value() {
        assert_eq!(
            run_irreversible_creation("record creation", || Ok(()), || Ok(42))
                .expect("successful creation should return its resolved value"),
            42
        );
    }

    #[test]
    fn stale_active_object_after_fake_operator_is_partial_failure() {
        let preexisting_object_uids = BTreeSet::from([7, 99]);
        let mut operator_calls = 0;
        let error = run_irreversible_creation(
            "record creation",
            || {
                operator_calls += 1;
                Ok(())
            },
            || {
                resolve_new_active_object(
                    &preexisting_object_uids,
                    || Ok(Some(FakeObject { session_uid: 7 })),
                    |object| Ok(object.session_uid),
                )
            },
        )
        .expect_err("an unchanged active object does not prove creation");

        assert_eq!(operator_calls, 1);
        assert!(
            matches!(
                error,
                BlError::PartialMutation {
                    operation: "record creation",
                    completed_steps: 1,
                    source,
                } if matches!(
                    &*source,
                    BlError::ValueError(message)
                        if message.contains("session_uid 7")
                            && message.contains("pre-operation bpy.data.objects")
                )
            ),
            "stale active object should report partial creation with its UID"
        );
    }

    #[test]
    fn new_active_object_rejects_any_preexisting_uid_and_accepts_new_uid() {
        let preexisting_object_uids = BTreeSet::from([7, 8]);
        let error = resolve_new_active_object(
            &preexisting_object_uids,
            || Ok(Some(FakeObject { session_uid: 8 })),
            |object| Ok(object.session_uid),
        )
        .expect_err("an active UID from another pre-existing object cannot prove creation");
        assert!(
            matches!(
                error,
                BlError::ValueError(message)
                    if message.contains("session_uid 8")
                        && message.contains("pre-operation bpy.data.objects")
            ),
            "pre-existing active object uid should be rejected"
        );

        let empty = BTreeSet::new();
        let object = resolve_new_active_object(
            &preexisting_object_uids,
            || Ok(Some(FakeObject { session_uid: 9 })),
            |object| Ok(object.session_uid),
        )
        .expect("a distinct session_uid absent from the snapshot proves creation");
        assert_eq!(object.session_uid, 9);

        let object = resolve_new_active_object(
            &empty,
            || Ok(Some(FakeObject { session_uid: 10 })),
            |object| Ok(object.session_uid),
        )
        .expect("an active object is sufficient when there were no pre-existing objects");
        assert_eq!(object.session_uid, 10);

        let error = resolve_new_active_object::<FakeObject>(
            &empty,
            || Ok(None),
            |_object| unreachable!("missing active object has no UID"),
        )
        .expect_err("creation without an active object cannot resolve a result");
        assert!(
            matches!(
                error,
                BlError::ValueError(message)
                    if message == "Blender creation operator returned without an active object"
            ),
            "missing active object should be rejected"
        );
    }
}
