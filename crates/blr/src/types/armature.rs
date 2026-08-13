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
use std::collections::{HashMap, HashSet};

use crate::{error::BlError, result::Result};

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

#[cfg(test)]
mod tests {
    use super::*;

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

        assert!(validate_bone_plan(
            &[spec("root", None), spec("child", Some("root"))],
            &existing
        )
        .is_ok());
        assert!(validate_bone_plan(&[spec("", None)], &existing).is_err());
        assert!(validate_bone_plan(&[spec("dup", None), spec("dup", None)], &existing).is_err());
        assert!(validate_bone_plan(&[spec("existing", None)], &existing).is_err());
        assert!(validate_bone_plan(&[spec("child", Some("missing"))], &existing).is_err());
        assert!(validate_bone_plan(&[spec("self", Some("self"))], &existing).is_err());
        assert!(validate_bone_plan(
            &[spec("left", Some("right")), spec("right", Some("left"))],
            &existing
        )
        .is_err());

        let mut non_finite = spec("bad", None);
        non_finite.roll = f64::NAN;
        assert!(validate_bone_plan(&[non_finite], &existing).is_err());

        let mut zero = spec("zero", None);
        zero.tail = zero.head;
        assert!(validate_bone_plan(&[zero], &existing).is_err());
    }
}
