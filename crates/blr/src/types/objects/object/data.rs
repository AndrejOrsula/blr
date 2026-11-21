//! Object-owned constraints, groups, shape keys, and material slots.

use super::ShapeKeySource;
use blr_sys::PyObjectBase;
use blr_sys::bpy::types::{
    Constraint, Constraint_type, Material, Object, ObjectMethods, ShapeKey, VertexGroup,
};
use pyo3::intern;
use pyo3::prelude::{Bound, PyAny};
use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods};

use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::types::objects::mesh_geometry;
use crate::utils::python_helpers;

fn ensure_collection_member(
    collection: &Bound<'_, PyAny>,
    requested: &Bound<'_, PyAny>,
    resource: &str,
) -> Result<()> {
    let requested_pointer = python_helpers::rna_pointer(requested)?;
    for candidate in collection.try_iter()? {
        let candidate = candidate?;
        if python_helpers::rna_pointer(&candidate)? == requested_pointer {
            return Ok(());
        }
    }
    Err(BlError::ValueError(format!(
        "{resource} does not belong to this object"
    )))
}

pub(super) fn add_constraint(
    object: &Object,
    access: SessionAccess<'_, '_>,
    constraint_type: Constraint_type,
) -> Result<Constraint> {
    let py = access.checked_python()?;
    let result = mesh_geometry::fenced(|| {
        object
            .bind(py)
            .getattr(intern!(py, "constraints"))?
            .call_method1(intern!(py, "new"), (constraint_type.as_py_name(),))
    });
    let constraint = result?;
    access.ensure_live()?;
    Ok(constraint.extract()?)
}

pub(super) fn remove_constraint(
    object: &Object,
    access: SessionAccess<'_, '_>,
    constraint: &Constraint,
) -> Result<()> {
    let py = access.checked_python()?;
    let constraints = object.bind(py).getattr(intern!(py, "constraints"))?;
    let requested = constraint.bind(py).as_any();
    ensure_collection_member(&constraints, requested, "constraint")?;
    let result =
        mesh_geometry::fenced(|| constraints.call_method1(intern!(py, "remove"), (requested,)));
    result?;
    Ok(())
}

pub(super) fn clear_constraints(object: &Object, access: SessionAccess<'_, '_>) -> Result<()> {
    let py = access.checked_python()?;
    let result = mesh_geometry::fenced(|| {
        object
            .bind(py)
            .getattr(intern!(py, "constraints"))?
            .call_method0(intern!(py, "clear"))
    });
    result?;
    Ok(())
}

pub(super) fn add_vertex_group(
    object: &Object,
    access: SessionAccess<'_, '_>,
    name: &str,
) -> Result<VertexGroup> {
    let py = access.checked_python()?;
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "name"), name)?;
    let result = mesh_geometry::fenced(|| {
        object
            .bind(py)
            .getattr(intern!(py, "vertex_groups"))?
            .call_method(intern!(py, "new"), (), Some(&kwargs))
    });
    let group = result?;
    access.ensure_live()?;
    Ok(group.extract()?)
}

pub(super) fn vertex_group(
    object: &Object,
    access: SessionAccess<'_, '_>,
    name: &str,
) -> Result<Option<VertexGroup>> {
    let py = access.checked_python()?;
    python_helpers::get_optional(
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
    let py = access.checked_python()?;
    let groups = object.bind(py).getattr(intern!(py, "vertex_groups"))?;
    let requested = group.bind(py).as_any();
    ensure_collection_member(&groups, requested, "vertex group")?;
    let result = mesh_geometry::fenced(|| groups.call_method1(intern!(py, "remove"), (requested,)));
    result?;
    Ok(())
}

pub(super) fn clear_vertex_groups(object: &Object, access: SessionAccess<'_, '_>) -> Result<()> {
    let py = access.checked_python()?;
    let result = mesh_geometry::fenced(|| {
        object
            .bind(py)
            .getattr(intern!(py, "vertex_groups"))?
            .call_method0(intern!(py, "clear"))
    });
    result?;
    Ok(())
}

pub(super) fn vertex_group_list(
    object: &Object,
    access: SessionAccess<'_, '_>,
) -> Result<Vec<VertexGroup>> {
    let py = access.checked_python()?;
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
    source: ShapeKeySource,
) -> Result<ShapeKey> {
    let py = access.checked_python()?;
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "name"), name)?;
    kwargs.set_item(intern!(py, "from_mix"), source == ShapeKeySource::Mix)?;
    let result = mesh_geometry::fenced(|| {
        object
            .bind(py)
            .call_method(intern!(py, "shape_key_add"), (), Some(&kwargs))
    });
    let key = result?;
    access.ensure_live()?;
    Ok(key.extract()?)
}

pub(super) fn shape_key(
    object: &Object,
    access: SessionAccess<'_, '_>,
    name: &str,
) -> Result<Option<ShapeKey>> {
    let py = access.checked_python()?;
    let shape_keys = object
        .bind(py)
        .getattr(intern!(py, "data"))?
        .getattr(intern!(py, "shape_keys"))?;
    if shape_keys.is_none() {
        return Ok(None);
    }
    python_helpers::get_optional(&shape_keys.getattr(intern!(py, "key_blocks"))?, py, name)
}

pub(super) fn remove_shape_key(
    object: &Object,
    access: SessionAccess<'_, '_>,
    key: &ShapeKey,
) -> Result<()> {
    let py = access.checked_python()?;
    let shape_keys = object
        .bind(py)
        .getattr(intern!(py, "data"))?
        .getattr(intern!(py, "shape_keys"))?;
    if shape_keys.is_none() {
        return Err(BlError::ValueError(
            "shape key does not belong to this object".to_owned(),
        ));
    }
    let key_blocks = shape_keys.getattr(intern!(py, "key_blocks"))?;
    let requested = key.bind(py).as_any();
    ensure_collection_member(&key_blocks, requested, "shape key")?;
    let result = mesh_geometry::fenced(|| object.shape_key_remove(access.checked_python()?, key));
    result?;
    Ok(())
}

pub(super) fn clear_shape_keys(object: &Object, access: SessionAccess<'_, '_>) -> Result<()> {
    let result = mesh_geometry::fenced(|| object.shape_key_clear(access.checked_python()?));
    result?;
    Ok(())
}

pub(super) fn shape_keys(object: &Object, access: SessionAccess<'_, '_>) -> Result<Vec<ShapeKey>> {
    let py = access.checked_python()?;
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
    let py = access.checked_python()?;
    let result = mesh_geometry::fenced(|| {
        object
            .bind(py)
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "materials"))?
            .call_method1(intern!(py, "append"), (material.bind(py),))
    });
    result?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pyo3::prelude::Python;
    use std::ffi::CString;

    #[test]
    fn collection_membership_uses_rna_identity_not_same_name() {
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let globals = PyDict::new(py);
            py.run(
                CString::new(concat!(
                    "class FakeMember:\n",
                    "    def __init__(self, pointer):\n",
                    "        self.name = 'Shared'\n",
                    "        self.pointer = pointer\n",
                    "    def as_pointer(self): return self.pointer\n",
                    "members = [FakeMember(11)]\n",
                    "local = members[0]\n",
                    "foreign = FakeMember(22)\n",
                ))
                .expect("fake member source has no interior NUL")
                .as_c_str(),
                Some(&globals),
                None,
            )?;
            let members = globals
                .get_item("members")?
                .ok_or_else(|| BlError::ValueError("members missing".to_owned()))?;
            let local = globals
                .get_item("local")?
                .ok_or_else(|| BlError::ValueError("local missing".to_owned()))?;
            let foreign = globals
                .get_item("foreign")?
                .ok_or_else(|| BlError::ValueError("foreign missing".to_owned()))?;

            assert!(
                ensure_collection_member(&members, &local, "vertex group").is_ok(),
                "collection membership accepts matching RNA identity"
            );
            assert!(
                matches!(
                    ensure_collection_member(&members, &foreign, "vertex group"),
                    Err(BlError::ValueError(message))
                        if message == "vertex group does not belong to this object"
                ),
                "collection membership rejects different RNA identity"
            );
            Ok(())
        })
        .expect("initialized test interpreter should be attachable");
    }
}
