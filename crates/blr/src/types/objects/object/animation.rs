//! Object keyframe operations and channel-qualified outcomes.
//!
//! [`keyframe_transform`] is intentionally Euler-only: it inserts `location`, `rotation_euler`,
//! and `scale` in that order without inspecting `rotation_mode`. Objects using `QUATERNION` or
//! `AXIS_ANGLE` rotation must use the public
//! [`crate::types::objects::ObjectExt::insert_keyframe`] method with `rotation_quaternion` or
//! `rotation_axis_angle` explicitly.

use blr_sys::bpy::types::Object;
use blr_sys::PyObjectBase;
use pyo3::{intern, prelude::*, types::PyDict};

use crate::{result::Result, runtime::SessionAccess};

use super::KeyframeTransformOutcome;

pub(super) fn insert_keyframe(
    object: &Object,
    access: SessionAccess<'_, '_>,
    data_path: &str,
    frame: Option<i32>,
) -> Result<bool> {
    let py = access.raw_python();
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "data_path"), data_path)?;
    if let Some(frame) = frame {
        kwargs.set_item(intern!(py, "frame"), frame)?;
    }
    let inserted = object
        .bind(py)
        .call_method(intern!(py, "keyframe_insert"), (), Some(&kwargs));
    let inserted = crate::types::objects::mesh_geometry::invalidate_after_dispatch(inserted)?;
    Ok(inserted.extract()?)
}

pub(super) fn delete_keyframe(
    object: &Object,
    access: SessionAccess<'_, '_>,
    data_path: &str,
    frame: Option<i32>,
) -> Result<bool> {
    let py = access.raw_python();
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "data_path"), data_path)?;
    if let Some(frame) = frame {
        kwargs.set_item(intern!(py, "frame"), frame)?;
    }
    let deleted = object
        .bind(py)
        .call_method(intern!(py, "keyframe_delete"), (), Some(&kwargs));
    let deleted = crate::types::objects::mesh_geometry::invalidate_after_dispatch(deleted)?;
    Ok(deleted.extract()?)
}

pub(super) fn keyframe_transform(
    object: &Object,
    access: SessionAccess<'_, '_>,
    frame: Option<i32>,
) -> Result<KeyframeTransformOutcome> {
    let location = insert_keyframe(object, access, "location", frame)?;
    let rotation_euler = insert_keyframe(object, access, "rotation_euler", frame)?;
    let scale = insert_keyframe(object, access, "scale", frame)?;
    Ok(KeyframeTransformOutcome {
        location,
        rotation_euler,
        scale,
    })
}
