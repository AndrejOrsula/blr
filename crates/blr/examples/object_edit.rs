//! Inspect and safely edit one Blender object's local transform through `BlendProject`.
//!
//! The project facade pairs an object's session identity with the document epoch and checks the
//! expected transform before applying an absolute target. A Python `bpy` script can implement the
//! same checks, but direct name lookup and delta edits do not provide them automatically. These
//! local channels do not promise a world-space or evaluated transform, and the edit is not an
//! atomic transaction.

use blr::error::BlError;
use blr::project::{
    BlendProject, ObjectEditReport, ObjectEditState, ObjectInventoryScope, ObjectNameSelection,
    ObjectSelector, ObjectTransform, ObjectTransformEdit,
};
use blr::result::BlResult;
use blr::runtime::BlenderSession;
use blr::types::Object;
#[cfg(test)]
use blr::types::Object_rotation_mode;
use std::error::Error;
use std::fmt;
use std::fmt::{Display, Formatter};
use std::process::ExitCode;

const OBJECT_NAME: &str = "EditCube";
const INVENTORY_LIMIT: usize = 128;

fn example_error(message: &str) -> BlError {
    BlError::ValueError(message.to_owned())
}

fn edit_error(message: &str) -> ObjectEditError {
    ObjectEditError::Blender(example_error(message))
}

#[must_use]
#[derive(Debug)]
pub(crate) enum ObjectEditError {
    Blender(BlError),
    PartialRecovery {
        original: BlError,
        recovery: Box<RecoveryFailure>,
    },
}

#[must_use]
#[derive(Debug)]
pub(crate) enum RecoveryFailure {
    Error(BlError),
    RetryAndInspection {
        retry: BlError,
        inspection: Box<BlError>,
    },
}

impl From<BlError> for RecoveryFailure {
    fn from(error: BlError) -> Self {
        Self::Error(error)
    }
}

impl Display for RecoveryFailure {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Error(error) => write!(formatter, "{error}"),
            Self::RetryAndInspection { retry, inspection } => write!(
                formatter,
                "retry failed: {retry}; post-retry inspection failed: {inspection}"
            ),
        }
    }
}

impl Error for RecoveryFailure {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Error(error) => Some(error),
            Self::RetryAndInspection { retry, .. } => Some(retry),
        }
    }
}

impl From<BlError> for ObjectEditError {
    fn from(error: BlError) -> Self {
        Self::Blender(error)
    }
}

impl Display for ObjectEditError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Blender(error) => write!(formatter, "{error}"),
            Self::PartialRecovery { original, recovery } => write!(
                formatter,
                "original edit failed: {original}; recovery failed: {recovery}"
            ),
        }
    }
}

impl Error for ObjectEditError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Blender(error) => Some(error),
            Self::PartialRecovery { original, .. } => Some(original),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RecoveryDecision {
    AlreadyApplied,
    RetryOnce,
    StopMissing,
    StopUncertain,
}

fn recovery_decision(
    observed: Option<ObjectTransform>,
    edit: ObjectTransformEdit,
) -> RecoveryDecision {
    match observed {
        Some(transform) if transform == edit.target => RecoveryDecision::AlreadyApplied,
        Some(transform) if transform == edit.expected => RecoveryDecision::RetryOnce,
        Some(_) => RecoveryDecision::StopUncertain,
        None => RecoveryDecision::StopMissing,
    }
}

fn require_target(report: &ObjectEditReport, target: ObjectTransform) -> BlResult<()> {
    if report.observed != target {
        return Err(example_error("transform readback did not match the target"));
    }
    match report.state {
        ObjectEditState::Applied => println!("EDIT_APPLIED"),
        ObjectEditState::Noop => println!("EDIT_NOOP"),
        ObjectEditState::Conflict { .. } | _ => {
            return Err(example_error("edit did not report Applied or Noop"));
        }
    }
    Ok(())
}

fn recover_partial_mutation(
    project: &BlendProject,
    selector: ObjectSelector,
    edit: ObjectTransformEdit,
) -> Result<(), RecoveryFailure> {
    let Some(observed) = project.inspect_object(selector)? else {
        return Err(
            example_error("object disappeared after a partial mutation; recovery stopped").into(),
        );
    };
    match recovery_decision(Some(observed.transform), edit) {
        RecoveryDecision::AlreadyApplied => {
            println!("PARTIAL_MUTATION_TARGET_VERIFIED");
            return Ok(());
        }
        RecoveryDecision::RetryOnce => {}
        RecoveryDecision::StopUncertain => {
            println!("PARTIAL_MUTATION_UNCERTAIN_STATE {:?}", observed.transform);
            return Err(example_error(
                "partial mutation left an unexpected transform; recovery stopped",
            )
            .into());
        }
        RecoveryDecision::StopMissing => unreachable!("snapshot exists"),
    }

    // The observed state still satisfies the original precondition. Retry this absolute edit once.
    println!("PARTIAL_MUTATION_EXPECTED_STATE_RETRY_ONCE");
    match project.set_object_transform(selector, edit) {
        Ok(Some(report)) => require_target(&report, edit.target).map_err(Into::into),
        Ok(None) => {
            Err(example_error("object disappeared during the bounded recovery retry").into())
        }
        Err(retry_error @ BlError::PartialMutation { .. }) => {
            let after_retry = match project.inspect_object(selector) {
                Ok(Some(snapshot)) => snapshot,
                Ok(None) => {
                    return Err(RecoveryFailure::RetryAndInspection {
                        retry: retry_error,
                        inspection: Box::new(example_error(
                            "object disappeared after the recovery retry; state remains uncertain",
                        )),
                    });
                }
                Err(inspection) => {
                    return Err(RecoveryFailure::RetryAndInspection {
                        retry: retry_error,
                        inspection: Box::new(inspection),
                    });
                }
            };
            match recovery_decision(Some(after_retry.transform), edit) {
                RecoveryDecision::AlreadyApplied => {
                    println!("PARTIAL_MUTATION_RETRY_TARGET_VERIFIED");
                    Ok(())
                }
                RecoveryDecision::RetryOnce | RecoveryDecision::StopUncertain => {
                    println!(
                        "PARTIAL_MUTATION_RETRY_UNCERTAIN_STATE {:?}",
                        after_retry.transform
                    );
                    Err(RecoveryFailure::Error(retry_error))
                }
                RecoveryDecision::StopMissing => unreachable!("snapshot exists"),
            }
        }
        Err(error) => Err(error.into()),
    }
}

fn apply_with_recovery(
    project: &BlendProject,
    selector: ObjectSelector,
    edit: ObjectTransformEdit,
) -> Result<(), ObjectEditError> {
    match project.set_object_transform(selector, edit) {
        Ok(Some(report)) => require_target(&report, edit.target).map_err(ObjectEditError::Blender),
        Ok(None) => Err(ObjectEditError::Blender(example_error(
            "selected object disappeared before the edit",
        ))),
        Err(original @ BlError::PartialMutation { .. }) => {
            println!("PARTIAL_MUTATION_INSPECTED");
            recover_partial_mutation(project, selector, edit).map_err(|recovery| {
                ObjectEditError::PartialRecovery {
                    original,
                    recovery: Box::new(recovery),
                }
            })
        }
        Err(error) => Err(ObjectEditError::Blender(error)),
    }
}

pub(crate) fn run() -> Result<(), ObjectEditError> {
    let session = BlenderSession::initialize()?;
    let project = BlendProject::empty(&session)?;
    session.with_python(|access| {
        use blr::blr_sys::bpy::types::IDMethods;
        use blr::types::{ObjectPrimitivesExt, PrimitiveUvs};

        let py = access.raw_python();
        let cube = Object::try_new_mesh_primitive_cube(
            access,
            1.0,
            PrimitiveUvs::Generate,
            [0.0; 3],
            [0.0; 3],
            [1.0; 3],
        )?;
        // Select by this explicit name after creation; never depend on Blender's default name.
        cube.set_name(py, OBJECT_NAME)?;
        Ok(())
    })?;

    let inventory =
        project.inventory_objects(ObjectInventoryScope::CurrentScene, INVENTORY_LIMIT)?;
    let snapshot = match inventory.select_unique_name(OBJECT_NAME) {
        ObjectNameSelection::Unique(snapshot) => snapshot,
        ObjectNameSelection::NotFound => {
            return Err(edit_error("named object is missing from the inventory"));
        }
        ObjectNameSelection::Ambiguous => {
            return Err(edit_error("object name is ambiguous in the inventory"));
        }
        ObjectNameSelection::Incomplete => {
            return Err(edit_error(
                "object inventory was truncated; refusing to select by name",
            ));
        }
    };
    let selector = snapshot.selector;
    let before = project
        .inspect_object(selector)?
        .ok_or_else(|| example_error("selected object disappeared before inspection"))?;
    if before.name != OBJECT_NAME {
        return Err(edit_error("selected object's display name changed"));
    }

    let mut target = before.transform;
    target.location = [0.1, 0.0, 0.0];
    let target = target.validated()?;
    println!("CANONICAL_TARGET_X={:.9}", target.location[0]);
    let edit = ObjectTransformEdit {
        expected: before.transform,
        target,
    };

    apply_with_recovery(&project, selector, edit)?;
    let after = project
        .inspect_object(selector)?
        .ok_or_else(|| example_error("selected object disappeared after the edit"))?;
    if after.transform != target {
        return Err(edit_error(
            "post-edit inspection did not observe the target",
        ));
    }
    println!("EDIT_READBACK_OK");

    // Repeating the same absolute request succeeds as a no-op, including after an ambiguous call.
    let retry = project
        .set_object_transform(selector, edit)?
        .ok_or_else(|| example_error("selected object disappeared during idempotent retry"))?;
    if retry.state != ObjectEditState::Noop || retry.observed != target {
        return Err(edit_error("identical retry was not an observed no-op"));
    }
    println!("IDENTICAL_RETRY_NOOP");

    // A stale expectation conflicts without writing the different requested target.
    let mut conflicting_target = target;
    conflicting_target.location = [0.2, 0.0, 0.0];
    let conflict = project
        .set_object_transform(
            selector,
            ObjectTransformEdit {
                expected: before.transform,
                target: conflicting_target,
            },
        )?
        .ok_or_else(|| example_error("selected object disappeared during conflict check"))?;
    if !matches!(conflict.state, ObjectEditState::Conflict { .. }) || conflict.observed != target {
        return Err(edit_error(
            "stale precondition did not preserve the observed transform",
        ));
    }
    println!("PRECONDITION_CONFLICT_NO_WRITE");
    println!("OBJECT_EDIT_EXAMPLE_OK");
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("object edit example failed: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use blr::project::ObjectRotation;

    fn transform(location: [f64; 3]) -> ObjectTransform {
        ObjectTransform {
            location,
            rotation_mode: Object_rotation_mode::Xyz,
            rotation: ObjectRotation::EulerXyz([0.0; 3]),
            scale: [1.0; 3],
        }
    }

    #[test]
    fn recovery_retries_only_expected_state_and_accepts_the_target() {
        let edit = ObjectTransformEdit {
            expected: transform([0.0; 3]),
            target: transform([0.1, 0.0, 0.0])
                .validated()
                .expect("finite bounded fixture target is valid"),
        };
        assert_eq!(
            recovery_decision(Some(edit.expected), edit),
            RecoveryDecision::RetryOnce
        );
        assert_eq!(
            recovery_decision(Some(edit.target), edit),
            RecoveryDecision::AlreadyApplied
        );
        assert_eq!(
            recovery_decision(Some(transform([0.05, 0.0, 0.0])), edit),
            RecoveryDecision::StopUncertain
        );
        assert_eq!(recovery_decision(None, edit), RecoveryDecision::StopMissing);
    }

    #[test]
    #[allow(
        clippy::float_cmp,
        reason = "RNA rounding to f32 precision is exact, so bitwise equality is the contract"
    )]
    fn validated_target_uses_rna_precision_before_state_comparison() {
        let requested = transform([0.1, 0.0, 0.0]);
        let validated = requested.validated().expect("finite target is valid");
        assert_eq!(validated.location[0], f64::from(0.1_f32));
        assert_ne!(validated.location[0], requested.location[0]);
    }

    #[test]
    fn failed_recovery_retains_both_partial_mutation_causes() {
        let original = BlError::PartialMutation {
            operation: "initial edit",
            completed_steps: 1,
            source: Box::new(BlError::ValueError("initial setter failed".into())),
        };
        let recovery = RecoveryFailure::Error(BlError::PartialMutation {
            operation: "recovery retry",
            completed_steps: 2,
            source: Box::new(BlError::ValueError("retry setter failed".into())),
        });
        let paired = ObjectEditError::PartialRecovery {
            original,
            recovery: Box::new(recovery),
        };
        let rendered = paired.to_string();
        assert!(
            rendered.contains("original edit failed:"),
            "partial recovery display should retain the original edit context"
        );
        assert!(
            rendered.contains("initial setter failed"),
            "partial recovery display should retain the initial setter error"
        );
        assert!(
            rendered.contains("retry setter failed"),
            "partial recovery display should retain the retry setter error"
        );
        assert!(
            matches!(
                Error::source(&paired).and_then(|source| source.downcast_ref::<BlError>()),
                Some(BlError::PartialMutation {
                    operation: "initial edit",
                    ..
                })
            ),
            "partial recovery source should retain the initial edit error"
        );
        let ObjectEditError::PartialRecovery { original, recovery } = paired else {
            unreachable!();
        };
        assert!(
            matches!(
                Error::source(recovery.as_ref())
                    .and_then(|source| source.downcast_ref::<BlError>()),
                Some(BlError::PartialMutation {
                    operation: "recovery retry",
                    ..
                })
            ),
            "recovery source should retain the retry error"
        );
        assert!(
            matches!(
                original,
                BlError::PartialMutation {
                    operation: "initial edit",
                    completed_steps: 1,
                    source,
                } if matches!(*source, BlError::ValueError(ref message) if message == "initial setter failed")
            ),
            "original partial mutation should retain its error details"
        );
        assert!(
            matches!(
                recovery.as_ref(),
                RecoveryFailure::Error(BlError::PartialMutation {
                    operation: "recovery retry",
                    completed_steps: 2,
                    source,
                }) if matches!(**source, BlError::ValueError(ref message) if message == "retry setter failed")
            ),
            "recovery partial mutation should retain its error details"
        );
    }

    #[test]
    fn failed_retry_inspection_keeps_retry_and_inspection_errors() {
        let paired = ObjectEditError::PartialRecovery {
            original: BlError::PartialMutation {
                operation: "initial edit",
                completed_steps: 1,
                source: Box::new(BlError::ValueError("initial setter failed".into())),
            },
            recovery: Box::new(RecoveryFailure::RetryAndInspection {
                retry: BlError::PartialMutation {
                    operation: "recovery retry",
                    completed_steps: 2,
                    source: Box::new(BlError::ValueError("retry setter failed".into())),
                },
                inspection: Box::new(BlError::TypeError("post-retry inspection failed".into())),
            }),
        };
        let rendered = paired.to_string();
        assert!(
            rendered.contains("initial setter failed"),
            "paired failure display should retain the initial setter error"
        );
        assert!(
            rendered.contains("retry setter failed"),
            "paired failure display should retain the retry setter error"
        );
        assert!(
            rendered.contains("post-retry inspection failed"),
            "paired failure display should retain the inspection error"
        );
        assert!(
            matches!(
                Error::source(&paired).and_then(|source| source.downcast_ref::<BlError>()),
                Some(BlError::PartialMutation {
                    operation: "initial edit",
                    ..
                })
            ),
            "paired recovery source should retain the initial edit error"
        );
        let ObjectEditError::PartialRecovery { original, recovery } = &paired else {
            unreachable!();
        };
        assert!(
            matches!(
                original,
                BlError::PartialMutation {
                    operation: "initial edit",
                    completed_steps: 1,
                    ..
                }
            ),
            "paired recovery should retain the original partial mutation"
        );
        assert!(
            matches!(
                Error::source(recovery.as_ref())
                    .and_then(|source| source.downcast_ref::<BlError>()),
                Some(BlError::PartialMutation {
                    operation: "recovery retry",
                    ..
                })
            ),
            "paired recovery source should retain the retry error"
        );
        assert!(
            matches!(
                recovery.as_ref(),
                RecoveryFailure::RetryAndInspection { retry, inspection }
                    if matches!(retry, BlError::PartialMutation {
                        operation,
                        completed_steps,
                        source,
                    } if *operation == "recovery retry"
                        && *completed_steps == 2
                        && matches!(source.as_ref(), BlError::ValueError(message) if message == "retry setter failed"))
                    && matches!(inspection.as_ref(), BlError::TypeError(message) if message == "post-retry inspection failed")
            ),
            "paired recovery should retain retry and inspection errors"
        );
    }
}
