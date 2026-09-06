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
    let result = object.set_location(py, &math::vec3_to(&location));
    crate::types::objects::mesh_geometry::invalidate_after_dispatch(result)?;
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
        let result = object.set_rotation_mode(py, &Object_rotation_mode::Xyz);
        crate::types::objects::mesh_geometry::invalidate_after_dispatch(result)?;
    }
    let current = object.rotation_euler(py)?;
    let result = object.set_rotation_euler(
        py,
        &[
            current[0] + rotation[0],
            current[1] + rotation[1],
            current[2] + rotation[2],
        ],
    );
    crate::types::objects::mesh_geometry::invalidate_after_dispatch(result)?;
    Ok(())
}

pub(super) fn rotate_quaternion(
    object: &Object,
    access: SessionAccess<'_, '_>,
    rotation: UnitQuaternion<f64>,
) -> Result<()> {
    let py = access.raw_python();
    let result = object.set_rotation_mode(py, &Object_rotation_mode::Quaternion);
    crate::types::objects::mesh_geometry::invalidate_after_dispatch(result)?;
    let current = math::quat_from_wxyz(object.rotation_quaternion(py)?);
    let result = object.set_rotation_quaternion(py, &math::quat_to_wxyz(&(current * rotation)));
    crate::types::objects::mesh_geometry::invalidate_after_dispatch(result)?;
    Ok(())
}

pub(super) fn resize(object: &Object, access: SessionAccess<'_, '_>, size: [f64; 3]) -> Result<()> {
    let py = access.raw_python();
    let scale = math::vec3_from(object.scale(py)?).component_mul(&math::vec3_from(size));
    let result = object.set_scale(py, &math::vec3_to(&scale));
    crate::types::objects::mesh_geometry::invalidate_after_dispatch(result)?;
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
    let result = child.setattr(intern!(py, "parent"), parent.bind(py));
    crate::types::objects::mesh_geometry::invalidate_after_dispatch(result)?;
    if let Some(world_before) = world_before {
        let result = child.setattr(intern!(py, "matrix_world"), world_before);
        crate::types::objects::mesh_geometry::invalidate_after_dispatch(result)?;
    }
    Ok(())
}

pub(super) fn clear_parent(object: &Object, access: SessionAccess<'_, '_>) -> Result<()> {
    let py = access.raw_python();
    let result = object.bind(py).setattr(intern!(py, "parent"), py.None());
    crate::types::objects::mesh_geometry::invalidate_after_dispatch(result)?;
    Ok(())
}
