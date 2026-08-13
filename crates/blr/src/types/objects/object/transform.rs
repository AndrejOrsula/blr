//! Transform and parent-relationship operations.

use blr_sys::bpy::types::{Object, ObjectMethods, Object_rotation_mode};
use blr_sys::PyObjectBase;
use nalgebra::UnitQuaternion;
use pyo3::{intern, prelude::*};

use crate::{math, result::Result, runtime::SessionAccess};

pub(super) fn translate(
    object: &Object,
    access: SessionAccess<'_, '_>,
    translation: [f64; 3],
) -> Result<()> {
    let py = access.raw_python();
    let location = math::vec3_from(object.location(py)?) + math::vec3_from(translation);
    object.set_location(py, &math::vec3_to(&location))?;
    Ok(())
}

pub(super) fn rotate_euler(
    object: &Object,
    access: SessionAccess<'_, '_>,
    rotation: [f64; 3],
) -> Result<()> {
    let py = access.raw_python();
    if matches!(
        object.rotation_mode(py)?,
        Object_rotation_mode::Quaternion | Object_rotation_mode::AxisAngle
    ) {
        object.set_rotation_mode(py, &Object_rotation_mode::Xyz)?;
    }
    let current = object.rotation_euler(py)?;
    object.set_rotation_euler(
        py,
        &[
            current[0] + rotation[0],
            current[1] + rotation[1],
            current[2] + rotation[2],
        ],
    )?;
    Ok(())
}

pub(super) fn rotate_quaternion(
    object: &Object,
    access: SessionAccess<'_, '_>,
    rotation: UnitQuaternion<f64>,
) -> Result<()> {
    let py = access.raw_python();
    object.set_rotation_mode(py, &Object_rotation_mode::Quaternion)?;
    let current = math::quat_from_wxyz(object.rotation_quaternion(py)?);
    object.set_rotation_quaternion(py, &math::quat_to_wxyz(&(current * rotation)))?;
    Ok(())
}

pub(super) fn resize(object: &Object, access: SessionAccess<'_, '_>, size: [f64; 3]) -> Result<()> {
    let py = access.raw_python();
    let scale = math::vec3_from(object.scale(py)?).component_mul(&math::vec3_from(size));
    object.set_scale(py, &math::vec3_to(&scale))?;
    Ok(())
}

pub(super) fn parent_to(
    object: &Object,
    access: SessionAccess<'_, '_>,
    parent: &Object,
    keep_transform: bool,
) -> Result<()> {
    let py = access.raw_python();
    let child = object.bind(py);
    let world_before = if keep_transform {
        Some(
            child
                .getattr(intern!(py, "matrix_world"))?
                .call_method0(intern!(py, "copy"))?,
        )
    } else {
        None
    };
    child.setattr(intern!(py, "parent"), parent.bind(py))?;
    if let Some(world_before) = world_before {
        child.setattr(intern!(py, "matrix_world"), world_before)?;
    }
    Ok(())
}

pub(super) fn clear_parent(object: &Object, access: SessionAccess<'_, '_>) -> Result<()> {
    let py = access.raw_python();
    object.bind(py).setattr(intern!(py, "parent"), py.None())?;
    Ok(())
}
