//! Private object-creation policy shared by operator-backed constructors.

use pyo3::{intern, prelude::*, types::PyDict};

use crate::{
    bpy,
    result::Result,
    runtime::SessionAccess,
    utils::{pyx::scene_master_collection, transaction},
};
use blr_sys::{
    bpy::types::{Armature, Collection, Object},
    PyObjectBase, PyTypeMarker,
};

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

/// Runs one Blender add operator and resolves the new active object. The operator has no usable
/// inverse until Blender hands back the object, so a failed operator or active-object resolution
/// is explicitly reported as a partial mutation.
pub(crate) fn operator_created_object(
    access: SessionAccess<'_, '_>,
    module: &'static str,
    operator: &'static str,
    kwargs: &Bound<'_, PyDict>,
) -> Result<Object> {
    let py = access.raw_python();
    run_irreversible_creation(
        "create object through Blender operator",
        || bpy::ops_call(py, module, operator, kwargs).map(|_| ()),
        || {
            bpy::context_manifest::active_object(py)?.ok_or_else(|| {
                crate::error::BlError::ValueError(
                    "Blender creation operator returned without an active object".to_owned(),
                )
            })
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
        Ok(object)
    })
}

#[cfg(test)]
mod tests {
    use crate::error::BlError;

    use super::*;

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
}
