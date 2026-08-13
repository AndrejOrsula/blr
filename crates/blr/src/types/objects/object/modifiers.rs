//! Modifier-stack mutation and evaluated-mesh ownership.

use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};

use blr_sys::bpy::types::{
    Depsgraph, IDMethods, Mesh, Modifier, ModifierMethods, Modifier_type, NodesModifierMethods,
    Object, ObjectMethods,
};
use blr_sys::{PyObjectBase, PyTypeMarker};
use pyo3::{intern, prelude::*, types::PyDict};

use crate::runtime::SessionAccess;
use crate::types::nodes::{GeometryNodeTree, NodesModifier};
use crate::types::objects::mesh_geometry::EvaluatedMesh;
use crate::types::objects::modifier::ModifierExt;
use crate::types::temp_override::TempOverride;
use crate::utils::pyx::{finish_with_cleanup, rna_pointer, single_object_override};
use crate::{bpy, error::BlError, result::Result};

fn ensure_modifier_member(object: &Object, py: Python<'_>, modifier: &Modifier) -> Result<()> {
    let requested = rna_pointer(modifier.bind(py).as_any())?;
    for candidate in object.modifiers(py)?.iter(py)? {
        if rna_pointer(candidate.bind(py).as_any())? == requested {
            return Ok(());
        }
    }
    Err(BlError::ValueError(
        "modifier does not belong to this object".to_owned(),
    ))
}

pub(super) fn add_modifier(
    object: &Object,
    access: SessionAccess<'_, '_>,
    modifier_type: Modifier_type,
) -> Result<Modifier> {
    let py = access.raw_python();
    let bound = object.bind(py);
    let overrides = single_object_override(py, bound.as_any())?;
    let mut guard = TempOverride::new(access, &overrides)?;
    let primary =
        (|| {
            let kwargs = PyDict::new(py);
            kwargs.set_item(intern!(py, "type"), modifier_type.as_py_name())?;
            bpy::ops_call(py, "object", "modifier_add", &kwargs)?;
            object.modifiers(py)?.iter(py)?.pop().ok_or_else(|| {
                BlError::ValueError("modifier_add did not add a modifier".to_owned())
            })
        })();
    finish_with_cleanup(primary, guard.close(access))
}

pub(super) fn add_geometry_nodes(
    object: &Object,
    access: SessionAccess<'_, '_>,
    tree: &GeometryNodeTree,
) -> Result<NodesModifier> {
    let py = access.raw_python();
    let modifier = add_modifier(object, access, Modifier_type::Nodes)?.as_nodes(access)?;
    let tree: &blr_sys::bpy::types::NodeTree = tree.as_ref();
    modifier.set_node_group(py, Some(tree.clone_ref(py)))?;
    Ok(modifier)
}

pub(super) fn remove_modifier(
    object: &Object,
    access: SessionAccess<'_, '_>,
    modifier: &Modifier,
) -> Result<()> {
    let py = access.raw_python();
    ensure_modifier_member(object, py, modifier)?;
    let bound = object.bind(py);
    let overrides = single_object_override(py, bound.as_any())?;
    let mut guard = TempOverride::new(access, &overrides)?;
    let primary = (|| {
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "modifier"), modifier.name(py)?)?;
        bpy::ops_call(py, "object", "modifier_remove", &kwargs).map(|_| ())
    })();
    finish_with_cleanup(primary, guard.close(access))
}

pub(super) fn clear_modifiers(object: &Object, access: SessionAccess<'_, '_>) -> Result<()> {
    let py = access.raw_python();
    let modifiers = object.modifiers(py)?.iter(py)?;
    let bound = object.bind(py);
    let overrides = single_object_override(py, bound.as_any())?;
    let mut guard = TempOverride::new(access, &overrides)?;
    let primary = (|| {
        for modifier in modifiers {
            let kwargs = PyDict::new(py);
            kwargs.set_item(intern!(py, "modifier"), modifier.name(py)?)?;
            bpy::ops_call(py, "object", "modifier_remove", &kwargs)?;
        }
        Ok(())
    })();
    finish_with_cleanup(primary, guard.close(access))
}

fn make_evaluated_mesh(
    object: &Object,
    access: SessionAccess<'_, '_>,
    depsgraph: &Depsgraph,
    preserve_all_data_layers: bool,
) -> Result<EvaluatedMesh> {
    let py = access.raw_python();
    let evaluated = object
        .evaluated_get(py, depsgraph)?
        .downcast::<Object>(py)?;
    let kwargs = PyDict::new(py);
    kwargs.set_item(
        intern!(py, "preserve_all_data_layers"),
        preserve_all_data_layers,
    )?;
    kwargs.set_item(intern!(py, "depsgraph"), depsgraph.bind(py))?;
    let temporary = evaluated
        .bind(py)
        .call_method(intern!(py, "to_mesh"), (), Some(&kwargs))?;
    let mesh: Mesh = match temporary.extract() {
        Ok(mesh) => mesh,
        Err(error) => {
            let primary =
                BlError::ValueError(format!("evaluated object data is not a mesh: {error}"));
            let cleanup = evaluated.to_mesh_clear(py).map(|_| ()).map_err(Into::into);
            return finish_with_cleanup(Err(primary), cleanup);
        }
    };
    Ok(EvaluatedMesh::from_parts(access, evaluated, mesh))
}

pub(super) fn evaluated_mesh(
    object: &Object,
    access: SessionAccess<'_, '_>,
    depsgraph: &Depsgraph,
) -> Result<EvaluatedMesh> {
    make_evaluated_mesh(object, access, depsgraph, false)
}

pub(super) fn with_evaluated_mesh<R>(
    object: &Object,
    access: SessionAccess<'_, '_>,
    depsgraph: &Depsgraph,
    preserve_all_data_layers: bool,
    f: impl FnOnce(SessionAccess<'_, '_>, &EvaluatedMesh) -> Result<R>,
) -> Result<R> {
    let mut evaluated = make_evaluated_mesh(object, access, depsgraph, preserve_all_data_layers)?;
    let callback = catch_unwind(AssertUnwindSafe(|| f(access, &evaluated)));
    let cleanup = evaluated.close(access);

    match callback {
        Ok(primary) => finish_with_cleanup(primary, cleanup),
        Err(payload) => {
            if let Err(error) = cleanup {
                tracing::warn!(
                    resource = "evaluated_mesh",
                    operation = "close",
                    error = %error,
                    "evaluated mesh cleanup failed after callback panic"
                );
            }
            resume_unwind(payload);
        }
    }
}
