//! Armature edit planning and bone/pose lookup.

use std::collections::HashSet;

use blr_sys::PyObjectBase;
use blr_sys::bpy::types::{Bone, Object, Object_mode, PoseBone};
use pyo3::{intern, prelude::*};

use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::types::armature::{BoneSpec, build_bones, validate_bone_plan};
use crate::utils::pyx::{finish_with_cleanup, get_opt};

use super::context;

pub(super) fn add_bones(
    object: &Object,
    access: SessionAccess<'_, '_>,
    bones: &[BoneSpec],
) -> Result<()> {
    let py = access.raw_python();
    let mut existing_names = HashSet::new();
    let existing = object
        .bind(py)
        .getattr(intern!(py, "data"))?
        .getattr(intern!(py, "bones"))?;
    for bone in existing.try_iter()? {
        existing_names.insert(bone?.getattr(intern!(py, "name"))?.extract::<String>()?);
    }
    validate_bone_plan(bones, &existing_names)?;
    if bones.is_empty() {
        return Ok(());
    }

    context::set_mode(object, access, Object_mode::Edit)?;
    let result = build_bones(object, py, bones);
    let exited = context::set_mode(object, access, Object_mode::Object);
    finish_with_cleanup(result, exited)
}

pub(super) fn bones(object: &Object, access: SessionAccess<'_, '_>) -> Result<Vec<Bone>> {
    let py = access.raw_python();
    let bones = object
        .bind(py)
        .getattr(intern!(py, "data"))?
        .getattr(intern!(py, "bones"))?;
    let mut out = Vec::new();
    for bone in bones.try_iter()? {
        out.push(bone?.extract::<Bone>()?);
    }
    Ok(out)
}

pub(super) fn bone(
    object: &Object,
    access: SessionAccess<'_, '_>,
    name: &str,
) -> Result<Option<Bone>> {
    let py = access.raw_python();
    get_opt(
        &object
            .bind(py)
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "bones"))?,
        py,
        name,
    )
}

pub(super) fn bone_parent(bone: &Bone, access: SessionAccess<'_, '_>) -> Result<Option<Bone>> {
    let py = access.raw_python();
    let parent = bone.bind(py).getattr(intern!(py, "parent"))?;
    if parent.is_none() {
        Ok(None)
    } else {
        Ok(Some(parent.extract::<Bone>()?))
    }
}

pub(super) fn pose_bone(
    object: &Object,
    access: SessionAccess<'_, '_>,
    name: &str,
) -> Result<Option<PoseBone>> {
    let py = access.raw_python();
    let bones = object
        .bind(py)
        .getattr(intern!(py, "pose"))?
        .getattr(intern!(py, "bones"))?;
    get_opt(&bones, py, name)
}

pub(super) fn pose_bones(object: &Object, access: SessionAccess<'_, '_>) -> Result<Vec<PoseBone>> {
    let py = access.raw_python();
    let bones = object
        .bind(py)
        .getattr(intern!(py, "pose"))?
        .getattr(intern!(py, "bones"))?;
    let mut out = Vec::new();
    for pose_bone in bones.try_iter()? {
        out.push(pose_bone?.extract::<PoseBone>()?);
    }
    Ok(out)
}
