//! Armature / bone ergonomics — the `BoneSpec` skeleton descriptor and the generated
//! armature type surface. The armature *methods* live on [`crate::ObjectExt`]
//! (`new_armature` / `add_bones` / `bones` / `bone`) because bones are created in the
//! object's EDIT mode.
//!
//! # Example
//!
//! ```no_run
//! use blr::prelude::*;
//! use blr::Object;
//!
//! # fn main() -> BlResult<()> {
//! let session = BlenderSession::initialize()?;
//! let _blend = BlendProject::empty(&session)?;
//! session.with_python(|access| {
//!     let armature = Object::new_armature(access, [0.0; 3], [0.0; 3])?;
//!     armature.add_bones(
//!         access,
//!         &[
//!             BoneSpec {
//!                 name: "root".into(),
//!                 head: [0.0, 0.0, 0.0],
//!                 tail: [0.0, 1.0, 0.0],
//!                 ..Default::default()
//!             },
//!             BoneSpec {
//!                 name: "child".into(),
//!                 head: [0.0, 1.0, 0.0],
//!                 tail: [0.0, 2.0, 0.0],
//!                 parent: Some("root".into()),
//!                 ..Default::default()
//!             },
//!         ],
//!     )?;
//!     let _root = armature.bone(access, "root")?;
//!     Ok(())
//! })?;
//! # Ok(())
//! # }
//! ```

// Re-exported (publicly) so callers can name the generated armature types and read bone data;
// the armature methods themselves are on `ObjectExt`.
pub use blr_sys::bpy::types::{Armature, Bone, BoneMethods, EditBone};
use blr_sys::{PyObjectBase, bpy::types::Object};
use pyo3::{intern, prelude::*};
use std::collections::{HashMap, HashSet};

use crate::{error::BlError, result::Result, utils::transaction};

/// A rest-pose bone to create via [`crate::ObjectExt::add_bones`]. `head`/`tail` are in
/// armature-local space; `parent` is another bone's name, resolved within the armature.
///
/// # Default
///
/// `BoneSpec::default()` produces a unit-length bone along +Y (Blender's conventional bone
/// direction): `head = [0, 0, 0]`, `tail = [0, 1, 0]`; callers must still provide a nonempty
/// `name`. [`crate::ObjectExt::add_bones`] validates the complete incoming graph before Edit Mode.
#[derive(Clone, Debug)]
pub struct BoneSpec {
    /// The bone's name (unique within the armature).
    pub name: String,
    /// The bone's head (root end) in armature-local space.
    pub head: [f64; 3],
    /// The bone's tail (tip end) in armature-local space. Must differ from `head`.
    pub tail: [f64; 3],
    /// The name of this bone's parent, if any.
    pub parent: Option<String>,
    /// The bone's roll (rotation about its own axis), in radians.
    pub roll: f64,
}

impl Default for BoneSpec {
    /// Returns a unit-length bone along +Y: `head = [0, 0, 0]`, `tail = [0, 1, 0]`.
    /// Blender silently deletes zero-length bones, so the default is intentionally non-degenerate.
    fn default() -> Self {
        Self {
            name: String::new(),
            head: [0.0, 0.0, 0.0],
            tail: [0.0, 1.0, 0.0],
            parent: None,
            roll: 0.0,
        }
    }
}

/// Returns `true` if `spec` would produce a zero-length bone that Blender would silently delete.
pub(crate) fn is_zero_length(spec: &BoneSpec) -> bool {
    const EPSILON: f64 = 1e-7;
    let [hx, hy, hz] = spec.head;
    let [tx, ty, tz] = spec.tail;
    let dx = tx - hx;
    let dy = ty - hy;
    let dz = tz - hz;
    dx * dx + dy * dy + dz * dz < EPSILON * EPSILON
}

/// Validates one complete bone-addition plan before Blender enters Edit Mode.
pub(crate) fn validate_bone_plan(
    bones: &[BoneSpec],
    existing_names: &HashSet<String>,
) -> Result<()> {
    let mut incoming_names = HashSet::with_capacity(bones.len());

    for spec in bones {
        if spec.name.is_empty() {
            return Err(BlError::ValueError(
                "bone names must not be empty".to_owned(),
            ));
        }
        if !spec
            .head
            .iter()
            .chain(spec.tail.iter())
            .chain(std::iter::once(&spec.roll))
            .all(|value| value.is_finite())
        {
            return Err(BlError::ValueError(format!(
                "bone {:?} has non-finite head, tail, or roll values",
                spec.name
            )));
        }
        if is_zero_length(spec) {
            return Err(BlError::ValueError(format!(
                "bone {:?} has zero length (head == tail)",
                spec.name
            )));
        }
        if existing_names.contains(&spec.name) {
            return Err(BlError::ValueError(format!(
                "bone {:?} already exists in this armature",
                spec.name
            )));
        }
        if !incoming_names.insert(spec.name.as_str()) {
            return Err(BlError::ValueError(format!(
                "bone plan contains duplicate name {:?}",
                spec.name
            )));
        }
    }

    let parent_by_name: HashMap<&str, Option<&str>> = bones
        .iter()
        .map(|spec| (spec.name.as_str(), spec.parent.as_deref()))
        .collect();
    for spec in bones {
        if let Some(parent) = spec.parent.as_deref() {
            if parent == spec.name {
                return Err(BlError::ValueError(format!(
                    "bone {:?} cannot parent itself",
                    spec.name
                )));
            }
            if !incoming_names.contains(parent) && !existing_names.contains(parent) {
                return Err(BlError::ValueError(format!(
                    "bone {:?} references unknown parent {:?}",
                    spec.name, parent
                )));
            }
        }

        let mut path = HashSet::new();
        let mut cursor = spec.name.as_str();
        while let Some(Some(parent)) = parent_by_name.get(cursor) {
            if existing_names.contains(*parent) {
                break;
            }
            if !path.insert(cursor) {
                return Err(BlError::ValueError(format!(
                    "bone plan contains a parent cycle involving {:?}",
                    spec.name
                )));
            }
            cursor = parent;
        }
    }

    Ok(())
}

/// Private adapter used to run the identical mutation plan against Blender and recording tests.
trait BoneMutationBackend {
    type Bone;

    fn create(&self, name: &str) -> Result<Self::Bone>;
    fn clone_bone(&self, bone: &Self::Bone) -> Self::Bone;
    fn remove(&self, bone: &Self::Bone) -> Result<()>;
    fn set_head(&self, bone: &Self::Bone, value: [f64; 3]) -> Result<()>;
    fn set_tail(&self, bone: &Self::Bone, value: [f64; 3]) -> Result<()>;
    fn set_roll(&self, bone: &Self::Bone, value: f64) -> Result<()>;
    fn find(&self, name: &str) -> Result<Option<Self::Bone>>;
    fn set_parent(&self, child: &Self::Bone, parent: &Self::Bone) -> Result<()>;
}

/// Executes one prevalidated plan and removes every successfully-created bone on failure.
fn execute_bone_plan<'a, B>(backend: &'a B, bones: &[BoneSpec]) -> Result<()>
where
    B: BoneMutationBackend,
    B::Bone: 'a,
{
    transaction::run("add_bones", |runner| {
        for spec in bones {
            let bone = runner.non_restorable_step(|| backend.create(&spec.name))?;
            let rollback_bone = backend.clone_bone(&bone);
            runner.register_rollback(move || backend.remove(&rollback_bone));
            runner.non_restorable_step(|| backend.set_head(&bone, spec.head))?;
            runner.non_restorable_step(|| backend.set_tail(&bone, spec.tail))?;
            runner.non_restorable_step(|| backend.set_roll(&bone, spec.roll))?;
        }

        for spec in bones {
            let Some(parent_name) = spec.parent.as_deref() else {
                continue;
            };
            let parent = backend.find(parent_name)?.ok_or_else(|| {
                BlError::ValueError(format!(
                    "prevalidated parent {parent_name:?} disappeared while creating bone {:?}",
                    spec.name
                ))
            })?;
            let child = backend.find(&spec.name)?.ok_or_else(|| {
                BlError::ValueError(format!(
                    "newly-created bone {:?} disappeared before parenting",
                    spec.name
                ))
            })?;
            runner.non_restorable_step(|| backend.set_parent(&child, &parent))?;
        }
        Ok(())
    })
}

struct BlenderBoneBackend<'py> {
    py: Python<'py>,
    edit_bones: Bound<'py, PyAny>,
}

impl BoneMutationBackend for BlenderBoneBackend<'_> {
    type Bone = Py<PyAny>;

    fn create(&self, name: &str) -> Result<Self::Bone> {
        Ok(self
            .edit_bones
            .call_method1(intern!(self.py, "new"), (name,))?
            .unbind())
    }

    fn clone_bone(&self, bone: &Self::Bone) -> Self::Bone {
        bone.clone_ref(self.py)
    }

    fn remove(&self, bone: &Self::Bone) -> Result<()> {
        self.edit_bones
            .call_method1(intern!(self.py, "remove"), (bone.bind(self.py),))?;
        Ok(())
    }

    fn set_head(&self, bone: &Self::Bone, value: [f64; 3]) -> Result<()> {
        bone.bind(self.py)
            .setattr(intern!(self.py, "head"), value)?;
        Ok(())
    }

    fn set_tail(&self, bone: &Self::Bone, value: [f64; 3]) -> Result<()> {
        bone.bind(self.py)
            .setattr(intern!(self.py, "tail"), value)?;
        Ok(())
    }

    fn set_roll(&self, bone: &Self::Bone, value: f64) -> Result<()> {
        bone.bind(self.py)
            .setattr(intern!(self.py, "roll"), value)?;
        Ok(())
    }

    fn find(&self, name: &str) -> Result<Option<Self::Bone>> {
        let bone = self
            .edit_bones
            .call_method1(intern!(self.py, "get"), (name,))?;
        if bone.is_none() {
            Ok(None)
        } else {
            Ok(Some(bone.unbind()))
        }
    }

    fn set_parent(&self, child: &Self::Bone, parent: &Self::Bone) -> Result<()> {
        child
            .bind(self.py)
            .setattr(intern!(self.py, "parent"), parent.bind(self.py))?;
        Ok(())
    }
}

/// Builds a prevalidated bone plan while retaining exact rollback diagnostics.
pub(crate) fn build_bones(object: &Object, py: Python<'_>, bones: &[BoneSpec]) -> Result<()> {
    let edit_bones = object
        .bind(py)
        .getattr(intern!(py, "data"))?
        .getattr(intern!(py, "edit_bones"))?;
    execute_bone_plan(&BlenderBoneBackend { py, edit_bones }, bones)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::BTreeMap};

    #[test]
    fn default_bone_spec_is_not_zero_length() {
        let spec = BoneSpec::default();
        assert_ne!(
            spec.head, spec.tail,
            "BoneSpec::default() must have head != tail to avoid silent Blender deletion"
        );
        assert!(
            !is_zero_length(&spec),
            "BoneSpec::default() must not be zero-length"
        );
    }

    fn spec(name: &str, parent: Option<&str>) -> BoneSpec {
        BoneSpec {
            name: name.to_owned(),
            parent: parent.map(str::to_owned),
            ..BoneSpec::default()
        }
    }

    #[test]
    fn complete_bone_plan_validation_rejects_invalid_graphs() {
        let existing = HashSet::from(["existing".to_owned()]);

        assert!(
            validate_bone_plan(
                &[spec("root", None), spec("child", Some("root"))],
                &existing
            )
            .is_ok()
        );
        assert!(validate_bone_plan(&[spec("", None)], &existing).is_err());
        assert!(validate_bone_plan(&[spec("dup", None), spec("dup", None)], &existing).is_err());
        assert!(validate_bone_plan(&[spec("existing", None)], &existing).is_err());
        assert!(validate_bone_plan(&[spec("child", Some("missing"))], &existing).is_err());
        assert!(validate_bone_plan(&[spec("self", Some("self"))], &existing).is_err());
        assert!(
            validate_bone_plan(
                &[spec("left", Some("right")), spec("right", Some("left"))],
                &existing
            )
            .is_err()
        );

        let mut non_finite = spec("bad", None);
        non_finite.roll = f64::NAN;
        assert!(validate_bone_plan(&[non_finite], &existing).is_err());

        let mut zero = spec("zero", None);
        zero.tail = zero.head;
        assert!(validate_bone_plan(&[zero], &existing).is_err());
    }

    #[derive(Clone, Debug, Default, PartialEq)]
    struct RecordedBone {
        head: [f64; 3],
        tail: [f64; 3],
        roll: f64,
        parent: Option<String>,
    }

    #[derive(Default)]
    struct RecordingState {
        bones: BTreeMap<String, RecordedBone>,
        attempt: usize,
        fail_at: Option<usize>,
        fail_removals: HashSet<String>,
        rollback_order: Vec<String>,
    }

    #[derive(Default)]
    struct RecordingBackend {
        state: RefCell<RecordingState>,
    }

    impl RecordingBackend {
        fn mutate(&self, apply: impl FnOnce(&mut RecordingState)) -> Result<()> {
            let mut state = self.state.borrow_mut();
            let attempt = state.attempt;
            state.attempt += 1;
            apply(&mut state);
            if state.fail_at == Some(attempt) {
                Err(BlError::ValueError(format!("step {attempt} failed")))
            } else {
                Ok(())
            }
        }
    }

    impl BoneMutationBackend for RecordingBackend {
        type Bone = String;

        fn create(&self, name: &str) -> Result<Self::Bone> {
            let mut state = self.state.borrow_mut();
            let attempt = state.attempt;
            state.attempt += 1;
            // Creation failures happen before a handle is returned. Once a handle exists, every
            // later failure can remove it through the registered inverse.
            if state.fail_at == Some(attempt) {
                return Err(BlError::ValueError(format!("step {attempt} failed")));
            }
            state.bones.insert(name.to_owned(), RecordedBone::default());
            Ok(name.to_owned())
        }

        fn clone_bone(&self, bone: &Self::Bone) -> Self::Bone {
            bone.clone()
        }

        fn remove(&self, bone: &Self::Bone) -> Result<()> {
            let mut state = self.state.borrow_mut();
            state.rollback_order.push(bone.clone());
            if state.fail_removals.contains(bone) {
                return Err(BlError::ValueError(format!(
                    "removing bone {bone:?} failed"
                )));
            }
            state.bones.remove(bone);
            for recorded in state.bones.values_mut() {
                if recorded.parent.as_ref() == Some(bone) {
                    recorded.parent = None;
                }
            }
            Ok(())
        }

        fn set_head(&self, bone: &Self::Bone, value: [f64; 3]) -> Result<()> {
            self.mutate(|state| state.bones.get_mut(bone).unwrap().head = value)
        }

        fn set_tail(&self, bone: &Self::Bone, value: [f64; 3]) -> Result<()> {
            self.mutate(|state| state.bones.get_mut(bone).unwrap().tail = value)
        }

        fn set_roll(&self, bone: &Self::Bone, value: f64) -> Result<()> {
            self.mutate(|state| state.bones.get_mut(bone).unwrap().roll = value)
        }

        fn find(&self, name: &str) -> Result<Option<Self::Bone>> {
            Ok(self
                .state
                .borrow()
                .bones
                .contains_key(name)
                .then(|| name.to_owned()))
        }

        fn set_parent(&self, child: &Self::Bone, parent: &Self::Bone) -> Result<()> {
            self.mutate(|state| {
                state.bones.get_mut(child).unwrap().parent = Some(parent.clone());
            })
        }
    }

    fn two_bone_plan() -> Vec<BoneSpec> {
        vec![spec("root", None), spec("child", Some("root"))]
    }

    fn diagnostic_messages(error: &BlError, output: &mut Vec<String>) {
        match error {
            BlError::PrimaryAndCleanup { primary, cleanup } => {
                diagnostic_messages(primary, output);
                diagnostic_messages(cleanup, output);
            }
            other => output.push(other.to_string()),
        }
    }

    #[test]
    fn bone_plan_rolls_back_every_failure_position_in_reverse_creation_order() {
        for fail_at in 0..9 {
            let backend = RecordingBackend {
                state: RefCell::new(RecordingState {
                    fail_at: Some(fail_at),
                    ..RecordingState::default()
                }),
            };
            let result = execute_bone_plan(&backend, &two_bone_plan());
            assert!(result.is_err(), "failure {fail_at} must fail");
            let state = backend.state.borrow();
            assert!(state.bones.is_empty(), "failure {fail_at} left bones");
            let expected: &[&str] = match fail_at {
                0 => &[],
                1..=4 => &["root"],
                _ => &["child", "root"],
            };
            assert_eq!(state.rollback_order, expected, "failure {fail_at}");
        }
    }

    #[test]
    fn bone_plan_preserves_all_removal_failures() {
        let backend = RecordingBackend {
            state: RefCell::new(RecordingState {
                fail_at: Some(8),
                fail_removals: HashSet::from(["root".to_owned(), "child".to_owned()]),
                ..RecordingState::default()
            }),
        };
        let error = execute_bone_plan(&backend, &two_bone_plan()).expect_err("parent must fail");
        let state = backend.state.borrow();
        assert_eq!(state.rollback_order, ["child", "root"]);
        let mut diagnostics = Vec::new();
        diagnostic_messages(&error, &mut diagnostics);
        assert_eq!(diagnostics.len(), 3);
        assert!(diagnostics[0].contains("step 8 failed"));
        assert!(diagnostics[1].contains("removing bone \"child\" failed"));
        assert!(diagnostics[2].contains("removing bone \"root\" failed"));
    }

    #[test]
    fn bone_plan_success_commits_expected_parent_graph() {
        let backend = RecordingBackend::default();
        execute_bone_plan(&backend, &two_bone_plan()).unwrap();
        let state = backend.state.borrow();
        assert_eq!(state.bones.len(), 2);
        assert_eq!(state.bones["child"].parent.as_deref(), Some("root"));
        assert_eq!(state.rollback_order, [] as [String; 0]);
    }
}
