//! Transform and parent-relationship operations.

use super::ParentTransform;
use blr_sys::PyObjectBase;
use blr_sys::bpy::types::{Object, Object_rotation_mode, ObjectMethods};
use nalgebra::UnitQuaternion;
use pyo3::intern;
use pyo3::prelude::{Bound, PyAny, PyResult, Python};
use pyo3::types::PyAnyMethods;

use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::types::objects::mesh_geometry;
use crate::utils::{numeric, transaction};
use crate::{BlError, math, runtime};

fn require_finite(values: &[f64], operation: &str) -> Result<()> {
    if values.iter().all(|value| value.is_finite()) {
        Ok(())
    } else {
        Err(BlError::ValueError(format!(
            "{operation} requires finite values"
        )))
    }
}

fn checked_result(values: [f64; 3], operation: &str) -> Result<[f64; 3]> {
    if values.iter().copied().all(numeric::is_finite_blender_float) {
        Ok(values)
    } else {
        Err(BlError::ValueError(format!(
            "{operation} computed values outside Blender's finite float range"
        )))
    }
}

pub(super) fn translate(
    object: &Object,
    access: SessionAccess<'_, '_>,
    translation: [f64; 3],
) -> Result<()> {
    require_finite(&translation, "Object::translate")?;
    let py = access.checked_python()?;
    let location = math::vec3_from(object.location(py)?) + math::vec3_from(translation);
    let location = checked_result(math::vec3_to(&location), "Object::translate")?;
    let result = mesh_geometry::fenced(|| object.set_location(py, &location));
    result?;
    Ok(())
}

pub(super) fn rotate_euler(
    object: &Object,
    access: SessionAccess<'_, '_>,
    rotation: [f64; 3],
) -> Result<()> {
    require_finite(&rotation, "Object::rotate_euler")?;
    let py = access.checked_python()?;
    let mode = object.rotation_mode(py)?;
    let mut current = current_rotation_xyz(object, py, mode)?;
    require_finite(&current, "Object::rotate_euler")?;
    current[0] += rotation[0];
    current[1] += rotation[1];
    current[2] += rotation[2];
    let current = checked_result(current, "Object::rotate_euler")?;

    transaction::run("Object::rotate_euler", |runner| {
        if mode != Object_rotation_mode::Xyz {
            runner.irreversible_dispatch(|| {
                mesh_geometry::fenced_outcome(|| {
                    object.set_rotation_mode(py, &Object_rotation_mode::Xyz)
                })
            })?;
        }
        runner.irreversible_dispatch(|| {
            mesh_geometry::fenced_outcome(|| object.set_rotation_euler(py, &current))
        })?;
        Ok(())
    })
}

fn current_rotation_xyz(
    object: &Object,
    py: Python<'_>,
    mode: Object_rotation_mode,
) -> PyResult<[f64; 3]> {
    if mode == Object_rotation_mode::Xyz {
        return object.rotation_euler(py);
    }

    let mathutils = py.import("mathutils")?;
    let quaternion = mathutils
        .getattr(intern!(py, "Quaternion"))?
        .call1((current_rotation_quaternion(object, py, mode)?,))?;
    quaternion
        .call_method1(intern!(py, "to_euler"), ("XYZ",))?
        .extract()
}

fn current_rotation_quaternion(
    object: &Object,
    py: Python<'_>,
    mode: Object_rotation_mode,
) -> PyResult<[f64; 4]> {
    if mode == Object_rotation_mode::Quaternion {
        return object.rotation_quaternion(py);
    }

    let mathutils = py.import("mathutils")?;
    let quaternion = match mode {
        Object_rotation_mode::AxisAngle => {
            let [angle, x, y, z] = object.rotation_axis_angle(py)?;
            mathutils
                .getattr(intern!(py, "Quaternion"))?
                .call1(([x, y, z], angle))?
        }
        Object_rotation_mode::Xyz
        | Object_rotation_mode::Xzy
        | Object_rotation_mode::Yxz
        | Object_rotation_mode::Yzx
        | Object_rotation_mode::Zxy
        | Object_rotation_mode::Zyx => {
            let order = match mode {
                Object_rotation_mode::Xyz => "XYZ",
                Object_rotation_mode::Xzy => "XZY",
                Object_rotation_mode::Yxz => "YXZ",
                Object_rotation_mode::Yzx => "YZX",
                Object_rotation_mode::Zxy => "ZXY",
                Object_rotation_mode::Zyx => "ZYX",
                Object_rotation_mode::Quaternion | Object_rotation_mode::AxisAngle => {
                    unreachable!()
                }
            };
            mathutils
                .getattr(intern!(py, "Euler"))?
                .call1((object.rotation_euler(py)?, order))?
                .call_method0(intern!(py, "to_quaternion"))?
        }
        Object_rotation_mode::Quaternion => unreachable!(),
    };
    quaternion.extract()
}

pub(super) fn rotate_quaternion(
    object: &Object,
    access: SessionAccess<'_, '_>,
    rotation: UnitQuaternion<f64>,
) -> Result<()> {
    let components = rotation.quaternion();
    let components = [components.w, components.i, components.j, components.k];
    require_finite(&components, "Object::rotate_quaternion")?;
    let py = access.checked_python()?;
    let mode = object.rotation_mode(py)?;
    let current = math::quat_from_wxyz(current_rotation_quaternion(object, py, mode)?);
    let composed = math::quat_to_wxyz(&(current * rotation));
    if !composed
        .iter()
        .copied()
        .all(numeric::is_finite_blender_float)
    {
        return Err(BlError::ValueError(
            "Object::rotate_quaternion computed values outside Blender's finite float range"
                .to_owned(),
        ));
    }

    transaction::run("Object::rotate_quaternion", |runner| {
        runner.irreversible_dispatch(|| {
            mesh_geometry::fenced_outcome(|| {
                object.set_rotation_mode(py, &Object_rotation_mode::Quaternion)
            })
        })?;
        runner.irreversible_dispatch(|| {
            mesh_geometry::fenced_outcome(|| object.set_rotation_quaternion(py, &composed))
        })?;
        Ok(())
    })
}

pub(super) fn resize(object: &Object, access: SessionAccess<'_, '_>, size: [f64; 3]) -> Result<()> {
    require_finite(&size, "Object::resize")?;
    let py = access.checked_python()?;
    let scale = math::vec3_from(object.scale(py)?).component_mul(&math::vec3_from(size));
    let scale = checked_result(math::vec3_to(&scale), "Object::resize")?;
    let result = mesh_geometry::fenced(|| object.set_scale(py, &scale));
    result?;
    Ok(())
}

/// Captures the child's current world matrix after updating the view layer when `KeepWorld` is active.
fn snapshot_world_before_parenting<'py>(
    py: Python<'py>,
    access: SessionAccess<'_, '_>,
    child: &Bound<'py, PyAny>,
    parent_transform: ParentTransform,
    epoch: u64,
) -> Result<Option<Bound<'py, PyAny>>> {
    if parent_transform != ParentTransform::KeepWorld {
        return Ok(None);
    }
    // Blender refreshes an original object's `matrix_world` only when the depsgraph is
    // evaluated, and assigning it derives the local transform from the parent's *stored* world
    // matrix. Evaluate before copying, so the copy includes pending transform edits, and again
    // before the restore, so the new parent's world matrix is current.
    update_view_layer(py)?;
    access.ensure_document_epoch(epoch)?;
    Ok(Some(
        child
            .getattr(intern!(py, "matrix_world"))?
            .call_method0(intern!(py, "copy"))?,
    ))
}

/// Assigns `parent_value` as `child.parent` and verifies Blender kept the requested parent.
fn assign_and_verify_parent(
    runner: &mut transaction::RollbackRunner<'_>,
    py: Python<'_>,
    child: &Bound<'_, PyAny>,
    parent_value: &Bound<'_, PyAny>,
) -> Result<()> {
    runner.irreversible_dispatch(|| {
        mesh_geometry::fenced_outcome(|| child.setattr(intern!(py, "parent"), parent_value))
    })?;
    // Blender may decline the assignment without raising; report what it kept. The
    // successful parent write is irreversible for this plan, so a failed readback stays
    // partial even though the read itself is outside the dispatch fence.
    if !child.getattr(intern!(py, "parent"))?.eq(parent_value)? {
        return Err(BlError::ValueError(
            "Object::parent_to: Blender did not keep the requested parent".to_owned(),
        ));
    }
    Ok(())
}

/// Restores the saved world matrix after re-evaluating the view layer under the new parent.
fn restore_world_after_parenting(
    runner: &mut transaction::RollbackRunner<'_>,
    py: Python<'_>,
    access: SessionAccess<'_, '_>,
    child: &Bound<'_, PyAny>,
    world_before: Option<Bound<'_, PyAny>>,
    epoch: u64,
) -> Result<()> {
    let Some(world_before) = world_before else {
        return Ok(());
    };
    update_view_layer(py)?;
    access.ensure_document_epoch(epoch)?;
    runner.irreversible_dispatch(|| {
        mesh_geometry::fenced_outcome(|| child.setattr(intern!(py, "matrix_world"), world_before))
    })?;
    Ok(())
}

pub(super) fn parent_to(
    object: &Object,
    access: SessionAccess<'_, '_>,
    parent: &Object,
    parent_transform: ParentTransform,
) -> Result<()> {
    let py = access.checked_python()?;
    let child = object.bind(py);
    let parent_value = parent.bind(py);
    reject_parent_cycle(py, child.as_any(), parent_value.as_any())?;
    let epoch = runtime::current_document_epoch()?;
    let world_before =
        snapshot_world_before_parenting(py, access, child.as_any(), parent_transform, epoch)?;
    transaction::run("Object::parent_to", |runner| {
        assign_and_verify_parent(runner, py, child.as_any(), parent_value.as_any())?;
        restore_world_after_parenting(runner, py, access, child.as_any(), world_before, epoch)
    })
}

/// Rejects a parent that is the object itself or one of its descendants. Blender clears such a
/// parent instead of raising, which would leave the object unparented behind an `Ok`.
fn reject_parent_cycle(
    py: Python<'_>,
    child: &Bound<'_, PyAny>,
    parent: &Bound<'_, PyAny>,
) -> Result<()> {
    let mut ancestor = parent.clone();
    while !ancestor.is_none() {
        if ancestor.eq(child)? {
            return Err(BlError::ValueError(
                "Object::parent_to: the parent is the object itself or one of its descendants"
                    .to_owned(),
            ));
        }
        ancestor = ancestor.getattr(intern!(py, "parent"))?;
    }
    Ok(())
}

/// Evaluates the context view layer inside the evaluated-mesh fence.
fn update_view_layer(py: Python<'_>) -> Result<()> {
    let view_layer = py
        .import(intern!(py, "bpy"))?
        .getattr(intern!(py, "context"))?
        .getattr(intern!(py, "view_layer"))?;
    mesh_geometry::fenced(|| view_layer.call_method0(intern!(py, "update")).map(|_| ()))?;
    Ok(())
}

pub(super) fn clear_parent(object: &Object, access: SessionAccess<'_, '_>) -> Result<()> {
    let py = access.checked_python()?;
    let result =
        mesh_geometry::fenced(|| object.bind(py).setattr(intern!(py, "parent"), py.None()));
    result?;
    Ok(())
}
