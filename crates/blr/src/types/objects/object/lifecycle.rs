//! Object construction, lookup, deletion, and typed data access.

use blr_sys::bpy::types::{
    BlendDataMethods, Camera, Collection, Light, Light_type, Object, ObjectMethods, Object_type,
};
use blr_sys::PyObjectBase;
use pyo3::{intern, prelude::*, types::PyDict};

use crate::runtime::SessionAccess;
use crate::types::objects::creation::{
    armature_object, collection_instance, operator_created_object,
};
use crate::{bpy, enums::Alignment, error::BlError, result::Result};

use super::context;

fn transform_kwargs<'py>(
    py: Python<'py>,
    location: [f64; 3],
    rotation: [f64; 3],
) -> Result<Bound<'py, PyDict>> {
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "align"), Alignment::World)?;
    kwargs.set_item(intern!(py, "location"), location)?;
    kwargs.set_item(intern!(py, "rotation"), rotation)?;
    kwargs.set_item(intern!(py, "scale"), [1.0_f64, 1.0, 1.0])?;
    Ok(kwargs)
}

pub(super) fn new_camera(
    access: SessionAccess<'_, '_>,
    location: [f64; 3],
    rotation: [f64; 3],
) -> Result<Object> {
    let py = access.raw_python();
    context::force_object_mode(access)?;
    let kwargs = transform_kwargs(py, location, rotation)?;
    kwargs.set_item(intern!(py, "enter_editmode"), false)?;
    operator_created_object(access, "object", "camera_add", &kwargs)
}

pub(super) fn new_empty(
    access: SessionAccess<'_, '_>,
    location: [f64; 3],
    rotation: [f64; 3],
) -> Result<Object> {
    let py = access.raw_python();
    context::force_object_mode(access)?;
    let kwargs = transform_kwargs(py, location, rotation)?;
    kwargs.set_item(intern!(py, "type"), "PLAIN_AXES")?;
    kwargs.set_item(intern!(py, "radius"), 1.0_f64)?;
    operator_created_object(access, "object", "empty_add", &kwargs)
}

pub(super) fn new_light(
    access: SessionAccess<'_, '_>,
    r#type: Light_type,
    location: [f64; 3],
    rotation: [f64; 3],
) -> Result<Object> {
    let py = access.raw_python();
    context::force_object_mode(access)?;
    let kwargs = transform_kwargs(py, location, rotation)?;
    kwargs.set_item(intern!(py, "type"), r#type.as_py_name())?;
    kwargs.set_item(intern!(py, "radius"), 1.0_f64)?;
    operator_created_object(access, "object", "light_add", &kwargs)
}

pub(super) fn new_mesh(
    access: SessionAccess<'_, '_>,
    location: [f64; 3],
    rotation: [f64; 3],
) -> Result<Object> {
    let py = access.raw_python();
    context::force_object_mode(access)?;
    let kwargs = transform_kwargs(py, location, rotation)?;
    kwargs.set_item(intern!(py, "type"), Object_type::Mesh.as_py_name())?;
    kwargs.set_item(intern!(py, "radius"), 1.0_f64)?;
    kwargs.set_item(intern!(py, "enter_editmode"), false)?;
    operator_created_object(access, "object", "add", &kwargs)
}

pub(super) fn new_pointcloud(
    access: SessionAccess<'_, '_>,
    location: [f64; 3],
    rotation: [f64; 3],
) -> Result<Object> {
    let py = access.raw_python();
    context::force_object_mode(access)?;
    let kwargs = transform_kwargs(py, location, rotation)?;
    // pointcloud_add is preference-gated; this operator is always present in Blender 5.2.
    operator_created_object(access, "object", "pointcloud_random_add", &kwargs)
}

pub(super) fn new_text(
    access: SessionAccess<'_, '_>,
    location: [f64; 3],
    rotation: [f64; 3],
) -> Result<Object> {
    let py = access.raw_python();
    context::force_object_mode(access)?;
    let kwargs = transform_kwargs(py, location, rotation)?;
    kwargs.set_item(intern!(py, "radius"), 1.0_f64)?;
    kwargs.set_item(intern!(py, "enter_editmode"), false)?;
    operator_created_object(access, "object", "text_add", &kwargs)
}

pub(super) fn new_volume(
    access: SessionAccess<'_, '_>,
    location: [f64; 3],
    rotation: [f64; 3],
) -> Result<Object> {
    let py = access.raw_python();
    context::force_object_mode(access)?;
    let kwargs = transform_kwargs(py, location, rotation)?;
    operator_created_object(access, "object", "volume_add", &kwargs)
}

pub(super) fn from_name(access: SessionAccess<'_, '_>, name: &str) -> Result<Object> {
    let py = access.raw_python();
    bpy::data(py)?
        .objects(py)?
        .get_by_key(py, name)?
        .ok_or_else(|| BlError::ValueError(format!("There is no object named '{name}'")))
}

pub(super) fn try_from_active(access: SessionAccess<'_, '_>) -> Result<Option<Object>> {
    bpy::context_manifest::active_object(access.raw_python())
}

pub(super) fn delete(object: Object, access: SessionAccess<'_, '_>) -> Result<()> {
    let py = access.raw_python();
    let objects = bpy::data(py)?.objects(py)?;
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "do_unlink"), true)?;
    objects
        .bind(py)
        .call_method(intern!(py, "remove"), (object.bind(py),), Some(&kwargs))?;
    Ok(())
}

pub(super) fn object_type(object: &Object, access: SessionAccess<'_, '_>) -> Result<Object_type> {
    Ok(object.r#type(access.raw_python())?)
}

pub(super) fn camera_data(object: &Object, access: SessionAccess<'_, '_>) -> Result<Camera> {
    let py = access.raw_python();
    Ok(object
        .data(py)?
        .ok_or_else(|| {
            BlError::ValueError("Object has no data block, so it is not a camera".to_owned())
        })?
        .downcast::<Camera>(py)?)
}

pub(super) fn light_data(object: &Object, access: SessionAccess<'_, '_>) -> Result<Light> {
    let py = access.raw_python();
    Ok(object
        .data(py)?
        .ok_or_else(|| {
            BlError::ValueError("Object has no data block, so it is not a light".to_owned())
        })?
        .downcast::<Light>(py)?)
}

pub(super) fn new_collection_instance(
    access: SessionAccess<'_, '_>,
    collection: &Collection,
    location: [f64; 3],
) -> Result<Object> {
    collection_instance(access, collection, location)
}

pub(super) fn new_armature(
    access: SessionAccess<'_, '_>,
    location: [f64; 3],
    rotation: [f64; 3],
) -> Result<Object> {
    armature_object(access, location, rotation)
}
