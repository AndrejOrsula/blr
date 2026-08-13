//! Object-owned constraints, groups, shape keys, and material slots.

use blr_sys::bpy::types::{
    Constraint, Constraint_type, Material, Object, ObjectMethods, ShapeKey, VertexGroup,
};
use blr_sys::PyObjectBase;
use pyo3::{intern, prelude::*, types::PyDict};

use crate::{result::Result, runtime::SessionAccess, utils::pyx::get_opt};

pub(super) fn add_constraint(
    object: &Object,
    access: SessionAccess<'_, '_>,
    constraint_type: Constraint_type,
) -> Result<Constraint> {
    let py = access.raw_python();
    let constraint = object
        .bind(py)
        .getattr(intern!(py, "constraints"))?
        .call_method1(intern!(py, "new"), (constraint_type.as_py_name(),))?;
    Ok(constraint.extract()?)
}

pub(super) fn remove_constraint(
    object: &Object,
    access: SessionAccess<'_, '_>,
    constraint: &Constraint,
) -> Result<()> {
    let py = access.raw_python();
    object
        .bind(py)
        .getattr(intern!(py, "constraints"))?
        .call_method1(intern!(py, "remove"), (constraint.bind(py),))?;
    Ok(())
}

pub(super) fn clear_constraints(object: &Object, access: SessionAccess<'_, '_>) -> Result<()> {
    let py = access.raw_python();
    object
        .bind(py)
        .getattr(intern!(py, "constraints"))?
        .call_method0(intern!(py, "clear"))?;
    Ok(())
}

pub(super) fn add_vertex_group(
    object: &Object,
    access: SessionAccess<'_, '_>,
    name: &str,
) -> Result<VertexGroup> {
    let py = access.raw_python();
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "name"), name)?;
    let group = object
        .bind(py)
        .getattr(intern!(py, "vertex_groups"))?
        .call_method(intern!(py, "new"), (), Some(&kwargs))?;
    Ok(group.extract()?)
}

pub(super) fn vertex_group(
    object: &Object,
    access: SessionAccess<'_, '_>,
    name: &str,
) -> Result<Option<VertexGroup>> {
    let py = access.raw_python();
    get_opt(
        &object.bind(py).getattr(intern!(py, "vertex_groups"))?,
        py,
        name,
    )
}

pub(super) fn remove_vertex_group(
    object: &Object,
    access: SessionAccess<'_, '_>,
    group: &VertexGroup,
) -> Result<()> {
    let py = access.raw_python();
    object
        .bind(py)
        .getattr(intern!(py, "vertex_groups"))?
        .call_method1(intern!(py, "remove"), (group.bind(py),))?;
    Ok(())
}

pub(super) fn clear_vertex_groups(object: &Object, access: SessionAccess<'_, '_>) -> Result<()> {
    let py = access.raw_python();
    object
        .bind(py)
        .getattr(intern!(py, "vertex_groups"))?
        .call_method0(intern!(py, "clear"))?;
    Ok(())
}

pub(super) fn vertex_group_list(
    object: &Object,
    access: SessionAccess<'_, '_>,
) -> Result<Vec<VertexGroup>> {
    let py = access.raw_python();
    let groups = object.bind(py).getattr(intern!(py, "vertex_groups"))?;
    let mut out = Vec::new();
    for group in groups.try_iter()? {
        out.push(group?.extract::<VertexGroup>()?);
    }
    Ok(out)
}

pub(super) fn add_shape_key(
    object: &Object,
    access: SessionAccess<'_, '_>,
    name: &str,
    from_mix: bool,
) -> Result<ShapeKey> {
    let py = access.raw_python();
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "name"), name)?;
    kwargs.set_item(intern!(py, "from_mix"), from_mix)?;
    let key = object
        .bind(py)
        .call_method(intern!(py, "shape_key_add"), (), Some(&kwargs))?;
    Ok(key.extract()?)
}

pub(super) fn shape_key(
    object: &Object,
    access: SessionAccess<'_, '_>,
    name: &str,
) -> Result<Option<ShapeKey>> {
    let py = access.raw_python();
    let shape_keys = object
        .bind(py)
        .getattr(intern!(py, "data"))?
        .getattr(intern!(py, "shape_keys"))?;
    if shape_keys.is_none() {
        return Ok(None);
    }
    get_opt(&shape_keys.getattr(intern!(py, "key_blocks"))?, py, name)
}

pub(super) fn remove_shape_key(
    object: &Object,
    access: SessionAccess<'_, '_>,
    key: &ShapeKey,
) -> Result<()> {
    object.shape_key_remove(access.raw_python(), key)?;
    Ok(())
}

pub(super) fn clear_shape_keys(object: &Object, access: SessionAccess<'_, '_>) -> Result<()> {
    object.shape_key_clear(access.raw_python())?;
    Ok(())
}

pub(super) fn shape_keys(object: &Object, access: SessionAccess<'_, '_>) -> Result<Vec<ShapeKey>> {
    let py = access.raw_python();
    let shape_keys = object
        .bind(py)
        .getattr(intern!(py, "data"))?
        .getattr(intern!(py, "shape_keys"))?;
    if shape_keys.is_none() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for key in shape_keys.getattr(intern!(py, "key_blocks"))?.try_iter()? {
        out.push(key?.extract::<ShapeKey>()?);
    }
    Ok(out)
}

pub(super) fn add_material(
    object: &Object,
    access: SessionAccess<'_, '_>,
    material: &Material,
) -> Result<()> {
    let py = access.raw_python();
    object
        .bind(py)
        .getattr(intern!(py, "data"))?
        .getattr(intern!(py, "materials"))?
        .call_method1(intern!(py, "append"), (material.bind(py),))?;
    Ok(())
}
