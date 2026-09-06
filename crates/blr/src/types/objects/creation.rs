//! Private object-creation policy shared by operator-backed constructors.

use pyo3::{intern, prelude::*, types::PyDict};

use crate::{
    bpy,
    result::Result,
    runtime::SessionAccess,
    utils::{pyx::scene_master_collection, transaction},
};
use blr_sys::{
    bpy::types::{Armature, BlendDataMethods, Collection, IDMethods, Object, ViewLayerMethods},
    PyObjectBase, PyTypeMarker,
};
use std::collections::BTreeSet;

fn run_irreversible_creation<T>(
    operation: &'static str,
    create: impl FnOnce() -> Result<()>,
    resolve: impl FnOnce() -> Result<T>,
) -> Result<T> {
    transaction::run(operation, |runner| {
        runner.irreversible_step(create)?;
        resolve()
    })
}

fn snapshot_object_session_uids(py: Python<'_>) -> Result<BTreeSet<i64>> {
    bpy::data(py)?
        .objects(py)?
        .iter(py)?
        .into_iter()
        .map(|object| object.session_uid(py).map_err(crate::error::BlError::from))
        .collect()
}

fn resolve_new_active_object<T>(
    preexisting_object_uids: &BTreeSet<i64>,
    resolve_active: impl FnOnce() -> Result<Option<T>>,
    session_uid: impl FnOnce(&T) -> Result<i64>,
) -> Result<T> {
    let active = resolve_active()?.ok_or_else(|| {
        crate::error::BlError::ValueError(
            "Blender creation operator returned without an active object".to_owned(),
        )
    })?;
    let active_uid = session_uid(&active)?;
    if preexisting_object_uids.contains(&active_uid) {
        return Err(crate::error::BlError::ValueError(format!(
            "Blender creation operator did not produce a new active object: session_uid {active_uid} was already present in pre-operation bpy.data.objects"
        )));
    }
    Ok(active)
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
    let py = access.raw_python();
    let preexisting_object_uids = snapshot_object_session_uids(py)?;
    run_irreversible_creation(
        "create object through Blender operator",
        || bpy::ops_call(py, module, operator, kwargs).map(|_| ()),
        || {
            resolve_new_active_object(
                &preexisting_object_uids,
                || bpy::context_manifest::active_object(py),
                |object| object.session_uid(py).map_err(crate::error::BlError::from),
            )
        },
    )
}

fn remove_datablock(
    py: Python<'_>,
    collection: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> Result<()> {
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "do_unlink"), true)?;
    collection.call_method(intern!(py, "remove"), (value,), Some(&kwargs))?;
    Ok(())
}

pub(crate) fn collection_instance(
    access: SessionAccess<'_, '_>,
    collection: &Collection,
    location: [f64; 3],
) -> Result<Object> {
    let py = access.raw_python();
    let objects = py
        .import(intern!(py, "bpy"))?
        .getattr(intern!(py, "data"))?
        .getattr(intern!(py, "objects"))?;
    let scene_objects = scene_master_collection(py)?.getattr(intern!(py, "objects"))?;
    transaction::run("create collection instance", |runner| {
        let object: Object = runner.non_restorable_step(|| {
            Ok(objects
                .call_method1(intern!(py, "new"), ("Collection Instance", py.None()))?
                .extract()?)
        })?;
        let rollback_object = object.clone_ref(py);
        runner.register_rollback(move || {
            remove_datablock(py, &objects, rollback_object.bind(py).as_any())
        });
        let bound = object.bind(py);
        runner.non_restorable_step(|| {
            bound.setattr(intern!(py, "instance_type"), "COLLECTION")?;
            Ok(())
        })?;
        runner.non_restorable_step(|| {
            bound.setattr(intern!(py, "instance_collection"), collection.bind(py))?;
            Ok(())
        })?;
        runner.non_restorable_step(|| {
            bound.setattr(intern!(py, "location"), location)?;
            Ok(())
        })?;
        runner.non_restorable_step(|| {
            scene_objects.call_method1(intern!(py, "link"), (bound,))?;
            Ok(())
        })?;
        Ok(object)
    })
}

pub(crate) fn armature_object(
    access: SessionAccess<'_, '_>,
    location: [f64; 3],
    rotation: [f64; 3],
) -> Result<Object> {
    let py = access.raw_python();
    let data = py
        .import(intern!(py, "bpy"))?
        .getattr(intern!(py, "data"))?;
    let armatures = data.getattr(intern!(py, "armatures"))?;
    let objects = data.getattr(intern!(py, "objects"))?;
    let scene_objects = scene_master_collection(py)?.getattr(intern!(py, "objects"))?;
    transaction::run("create armature object", |runner| {
        let armature: Armature = runner.non_restorable_step(|| {
            Ok(armatures
                .call_method1(intern!(py, "new"), ("Armature",))?
                .extract()?)
        })?;
        let rollback_armature = armature.clone_ref(py);
        runner.register_rollback(move || {
            remove_datablock(py, &armatures, rollback_armature.bind(py).as_any())
        });

        let object: Object = runner.non_restorable_step(|| {
            Ok(objects
                .call_method1(intern!(py, "new"), ("Armature", armature.bind(py)))?
                .extract()?)
        })?;
        let rollback_object = object.clone_ref(py);
        runner.register_rollback(move || {
            remove_datablock(py, &objects, rollback_object.bind(py).as_any())
        });
        let bound = object.bind(py);
        runner.non_restorable_step(|| {
            bound.setattr(intern!(py, "location"), location)?;
            Ok(())
        })?;
        runner.non_restorable_step(|| {
            bound.setattr(intern!(py, "rotation_euler"), rotation)?;
            Ok(())
        })?;
        runner.non_restorable_step(|| {
            scene_objects.call_method1(intern!(py, "link"), (bound,))?;
            Ok(())
        })?;
        // A direct collection link leaves the active view layer's object collection stale until
        // explicitly synchronized. Context-scoped mode operations resolve receivers there.
        if let Some(view_layer) = crate::bpy::context::view_layer(py)? {
            runner.irreversible_step(|| view_layer.update(py).map_err(Into::into))?;
        }
        Ok(object)
    })
}

#[cfg(test)]
mod tests {
    use crate::error::BlError;

    use super::*;

    #[derive(Debug)]
    struct FakeObject {
        session_uid: i64,
    }

    #[test]
    fn operator_creation_reports_both_uncertain_failure_surfaces_as_partial() {
        let operator_error = run_irreversible_creation(
            "record creation",
            || Err(BlError::ValueError("operator failed".to_owned())),
            || Ok(1),
        )
        .expect_err("operator failure must fail");
        assert!(matches!(
            operator_error,
            BlError::PartialMutation {
                operation: "record creation",
                completed_steps: 0,
                ..
            }
        ));

        let resolution_error = run_irreversible_creation(
            "record creation",
            || Ok(()),
            || Err::<i32, _>(BlError::ValueError("resolution failed".to_owned())),
        )
        .expect_err("resolution failure must fail");
        assert!(matches!(
            resolution_error,
            BlError::PartialMutation {
                operation: "record creation",
                completed_steps: 1,
                ..
            }
        ));
    }

    #[test]
    fn operator_creation_success_returns_resolved_value() {
        assert_eq!(
            run_irreversible_creation("record creation", || Ok(()), || Ok(42)).unwrap(),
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
        assert!(matches!(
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
        ));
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
        assert!(matches!(
            error,
            BlError::ValueError(message)
                if message.contains("session_uid 8")
                    && message.contains("pre-operation bpy.data.objects")
        ));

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
        assert!(matches!(
            error,
            BlError::ValueError(message)
                if message == "Blender creation operator returned without an active object"
        ));
    }
}
