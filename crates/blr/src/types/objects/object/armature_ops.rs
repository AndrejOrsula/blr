//! Armature edit planning and bone/pose lookup.

use std::collections::HashSet;

use blr_sys::PyObjectBase;
use blr_sys::bpy::types::{Bone, Object, Object_mode, PoseBone};
use pyo3::intern;
use pyo3::types::PyAnyMethods;

use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::types::armature::{self, BoneSpec};
use crate::utils::python_helpers;

use super::context;

pub(super) fn add_bones(
    object: &Object,
    access: SessionAccess<'_, '_>,
    bones: &[BoneSpec],
) -> Result<()> {
    let py = access.checked_python()?;
    let mut existing_names = HashSet::new();
    let existing = object
        .bind(py)
        .getattr(intern!(py, "data"))?
        .getattr(intern!(py, "bones"))?;
    for bone in existing.try_iter()? {
        existing_names.insert(bone?.getattr(intern!(py, "name"))?.extract::<String>()?);
    }
    armature::validate_bone_plan(bones, &existing_names)?;
    if bones.is_empty() {
        return Ok(());
    }

    with_edit_mode(
        || context::set_mode(object, access, Object_mode::Edit),
        || armature::build_bones(object, py, bones),
        || context::set_mode(object, access, Object_mode::Object),
    )
}

fn with_edit_mode<T>(
    enter: impl FnOnce() -> Result<()>,
    body: impl FnOnce() -> Result<T>,
    exit: impl FnOnce() -> Result<()>,
) -> Result<T> {
    match enter() {
        Ok(()) => python_helpers::finish_with_cleanup(body(), exit()),
        Err(primary) if mode_entry_may_have_changed(&primary) => {
            python_helpers::finish_with_cleanup(Err(primary), exit())
        }
        Err(primary) => Err(primary),
    }
}

fn mode_entry_may_have_changed(error: &BlError) -> bool {
    match error {
        BlError::PartialMutation {
            operation: "object.mode_set",
            ..
        } => true,
        // A failed context restore is paired in `cleanup`. Only a mode-set partial mutation
        // retained as the primary error proves that Edit entry crossed the operator boundary.
        BlError::PrimaryAndCleanup { primary, .. } => mode_entry_may_have_changed(primary),
        BlError::BuilderUninitializedFieldError(_)
        | BlError::DependencyError(_)
        | BlError::IoError(_)
        | BlError::PyError(_)
        | BlError::TypeError(_)
        | BlError::ResourceClosed { .. }
        | BlError::WrongOwner { .. }
        | BlError::StaleDocument { .. }
        | BlError::PrimaryAndValidation { .. }
        | BlError::PartialMutation { .. }
        | BlError::OperatorOutcome(_)
        | BlError::OperatorAdapter(_)
        | BlError::ValueError(_) => false,
    }
}

pub(super) fn bones(object: &Object, access: SessionAccess<'_, '_>) -> Result<Vec<Bone>> {
    let py = access.checked_python()?;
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
    let py = access.checked_python()?;
    python_helpers::get_optional(
        &object
            .bind(py)
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "bones"))?,
        py,
        name,
    )
}

pub(super) fn bone_parent(bone: &Bone, access: SessionAccess<'_, '_>) -> Result<Option<Bone>> {
    let py = access.checked_python()?;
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
    let py = access.checked_python()?;
    let bones = object
        .bind(py)
        .getattr(intern!(py, "pose"))?
        .getattr(intern!(py, "bones"))?;
    python_helpers::get_optional(&bones, py, name)
}

pub(super) fn pose_bones(object: &Object, access: SessionAccess<'_, '_>) -> Result<Vec<PoseBone>> {
    let py = access.checked_python()?;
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

#[cfg(test)]
mod tests {
    use crate::error::BlError;

    #[test]
    fn partial_edit_entry_attempts_object_mode_cleanup() {
        let mut cleanup_calls = 0;
        let error = super::with_edit_mode::<()>(
            || {
                Err(BlError::PartialMutation {
                    operation: "object.mode_set",
                    completed_steps: 0,
                    source: Box::new(BlError::ValueError("operator failed".to_owned())),
                })
            },
            || panic!("bone creation must not run when Edit entry fails"),
            || {
                cleanup_calls += 1;
                Ok(())
            },
        )
        .expect_err("partial Edit entry must remain an error");

        assert_eq!(cleanup_calls, 1, "Object mode cleanup must run once");
        assert!(
            matches!(
                error,
                BlError::PartialMutation {
                    operation: "object.mode_set",
                    completed_steps: 0,
                    ..
                }
            ),
            "partial edit entry must retain its mode mutation error"
        );
    }

    #[test]
    fn partial_edit_entry_preserves_cleanup_failure() {
        let error = super::with_edit_mode::<()>(
            || {
                Err(BlError::PartialMutation {
                    operation: "object.mode_set",
                    completed_steps: 0,
                    source: Box::new(BlError::ValueError("operator failed".to_owned())),
                })
            },
            || panic!("bone creation must not run when Edit entry fails"),
            || Err(BlError::ValueError("Object cleanup failed".to_owned())),
        )
        .expect_err("entry and cleanup failures must remain visible");

        match error {
            BlError::PrimaryAndCleanup { primary, cleanup } => {
                assert!(
                    matches!(
                        *primary,
                        BlError::PartialMutation {
                            operation: "object.mode_set",
                            ..
                        }
                    ),
                    "primary error must retain the partial mode mutation"
                );
                assert!(
                    matches!(
                        *cleanup,
                        BlError::ValueError(message) if message == "Object cleanup failed"
                    ),
                    "cleanup error must retain the object cleanup failure"
                );
            }
            other => panic!("expected both errors to be retained, got {other:?}"),
        }
    }

    #[test]
    fn pure_edit_entry_failure_does_not_attempt_cleanup() {
        let mut cleanup_calls = 0;
        let error = super::with_edit_mode::<()>(
            || Err(BlError::ValueError("preflight failed".to_owned())),
            || panic!("bone creation must not run after preflight failure"),
            || {
                cleanup_calls += 1;
                Ok(())
            },
        )
        .expect_err("preflight failure must be preserved");

        assert_eq!(
            cleanup_calls, 0,
            "preflight failure must not trigger cleanup"
        );
        assert!(
            matches!(
                error,
                BlError::ValueError(message) if message == "preflight failed"
            ),
            "preflight error must remain unchanged"
        );
    }
}
