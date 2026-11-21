//! Bounded, project-owned object inspection and checked local-transform edits.

use blr_sys::bpy::types::{Object, Object_rotation_mode, Object_type, ObjectMethods};
use pyo3::{PyResult, Python};

use crate::bpy;
use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::types::objects::mesh_geometry;
use std::collections::HashSet;

use super::BlendProject;
use crate::utils::transaction::DispatchOutcome;

const MAX_INVENTORY_LIMIT: usize = 4096;
const EDIT_OPERATION: &str = "BlendProject::set_object_transform";

/// Chooses the object collection included in a bounded project inventory.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ObjectInventoryScope {
    /// Objects linked to the scene that is current when the inventory is captured.
    CurrentScene,
    /// Every object datablock, including objects not linked to a scene.
    Document,
}

/// Opaque identity for an object in one project document.
///
/// The session UID survives object renames, while the project epoch prevents binding a selector
/// to a same-named object after document replacement. A scene-scoped selector also retains the
/// scene UID captured with the inventory. These values are process-local and are not stable across
/// Blender processes.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ObjectSelector {
    epoch: u64,
    object_session_uid: i64,
    scene_session_uid: Option<i64>,
}

/// An owned object description. The name is display metadata; [`selector`](Self::selector) is the
/// identity used by project-bound operations.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ObjectSnapshot {
    /// Opaque document and object identity.
    pub selector: ObjectSelector,
    /// Current name, which may change without changing the selector.
    pub name: String,
    /// Blender object type.
    pub object_type: Object_type,
    /// Stored local location, active rotation channel and scale.
    pub transform: ObjectTransform,
}

/// The owned prefix returned by [`BlendProject::inventory_objects`].
///
/// Completeness and the captured entries are kept together so unique-name conclusions remain
/// tied to the inventory that was actually captured. The guarantee covers this captured
/// collection; Blender may change after capture. Snapshots selected or consumed from the
/// inventory are ordinary owned values and do not retain a live uniqueness guarantee.
///
/// Callers cannot construct an inventory with a fabricated completeness claim:
///
/// ```compile_fail
/// use blr::project::{ObjectInventory, ObjectInventoryScope};
///
/// let _inventory = ObjectInventory {
///     scope: ObjectInventoryScope::Document,
///     objects: Vec::new(),
///     complete: true,
/// };
/// ```
///
/// The captured entries are exposed only through a shared slice, so callers cannot edit them in
/// place and invalidate a later selection:
///
/// ```compile_fail
/// use blr::project::ObjectInventory;
///
/// fn rename_captured_entry(inventory: &ObjectInventory) {
///     inventory.objects()[0].name = String::from("different name");
/// }
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct ObjectInventory {
    /// Collection used for this inventory.
    scope: ObjectInventoryScope,
    /// At most the requested number of owned snapshots, sorted by object session UID.
    objects: Vec<ObjectSnapshot>,
    /// `false` means another object was observed after the returned prefix; absence and unique
    /// name conclusions cannot be proven from this inventory.
    complete: bool,
}

/// Result of checking a name against an owned inventory.
#[must_use]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ObjectNameSelection<'inventory> {
    /// No matching name exists and the inventory is complete.
    NotFound,
    /// Exactly one matching name exists in the complete inventory.
    Unique(&'inventory ObjectSnapshot),
    /// At least two matching names were observed.
    Ambiguous,
    /// The inventory was truncated, so absence or uniqueness cannot be established.
    Incomplete,
}

impl ObjectInventory {
    /// Returns the collection used for this inventory.
    #[must_use]
    pub fn scope(&self) -> ObjectInventoryScope {
        self.scope
    }

    /// Returns the captured snapshots in object session UID order.
    #[must_use]
    pub fn objects(&self) -> &[ObjectSnapshot] {
        &self.objects
    }

    /// Returns whether this inventory observed every object in its scope.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.complete
    }

    /// Consumes this inventory and returns its captured snapshots.
    ///
    /// The returned values are detached snapshots and do not carry a live uniqueness guarantee.
    #[must_use]
    pub fn into_objects(self) -> Vec<ObjectSnapshot> {
        self.objects
    }

    /// Selects a name only when the inventory proves it is unique.
    ///
    /// Two observed matches prove ambiguity even in a truncated inventory. Zero or one observed
    /// matches in a truncated inventory remain [`ObjectNameSelection::Incomplete`].
    pub fn select_unique_name(&self, name: &str) -> ObjectNameSelection<'_> {
        let mut matches = self.objects.iter().filter(|object| object.name == name);
        let Some(first) = matches.next() else {
            return if self.complete {
                ObjectNameSelection::NotFound
            } else {
                ObjectNameSelection::Incomplete
            };
        };
        if matches.next().is_some() {
            ObjectNameSelection::Ambiguous
        } else if self.complete {
            ObjectNameSelection::Unique(first)
        } else {
            ObjectNameSelection::Incomplete
        }
    }
}

/// Stored local transform channels in Blender's active rotation representation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ObjectTransform {
    /// Local location, in Blender units.
    pub location: [f64; 3],
    /// Active Blender rotation representation.
    pub rotation_mode: Object_rotation_mode,
    /// Active rotation channel. Quaternion order is WXYZ; axis-angle is angle, X, Y, Z.
    pub rotation: ObjectRotation,
    /// Local scale; zero components are valid.
    pub scale: [f64; 3],
}

impl ObjectTransform {
    /// Validates and canonicalizes this transform to finite Blender RNA `f32` precision.
    ///
    /// Rotation data must match `rotation_mode`; quaternions must be nonzero, and an axis-angle
    /// value with a nonzero angle must have a nonzero axis. Identity axis-angle values may use a
    /// zero axis. This performs no Blender access.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if a channel value is not finite or overflows `f32`, the
    /// rotation variant does not match `rotation_mode`, the quaternion is zero, or a nonzero
    /// axis-angle angle has a zero axis.
    pub fn validated(self) -> Result<Self> {
        canonical_transform(self)
    }
}

/// Rotation channel matching a Blender object's active rotation mode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ObjectRotation {
    /// XYZ Euler radians.
    EulerXyz([f64; 3]),
    /// XZY Euler radians.
    EulerXzy([f64; 3]),
    /// YXZ Euler radians.
    EulerYxz([f64; 3]),
    /// YZX Euler radians.
    EulerYzx([f64; 3]),
    /// ZXY Euler radians.
    EulerZxy([f64; 3]),
    /// ZYX Euler radians.
    EulerZyx([f64; 3]),
    /// Blender quaternion channel in WXYZ order.
    QuaternionWxyz([f64; 4]),
    /// Blender axis-angle channel in angle, X, Y, Z order.
    AxisAngle([f64; 4]),
}

/// Absolute local-transform edit guarded by an optimistic state precondition.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ObjectTransformEdit {
    /// Transform that must still be observed unless the target is already applied.
    pub expected: ObjectTransform,
    /// Absolute local transform to write.
    pub target: ObjectTransform,
}

/// Verified result of a checked local-transform edit.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ObjectEditReport {
    /// Identity the edit resolved.
    pub selector: ObjectSelector,
    /// Whether setters ran, were unnecessary, or were blocked by a changed precondition.
    pub state: ObjectEditState,
    /// Exact canonical RNA-precision transform read after the decision or edit.
    pub observed: ObjectTransform,
}

/// State of a checked local-transform edit.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum ObjectEditState {
    /// Setters completed and exact readback matched the target.
    Applied,
    /// The absolute target was already present, including after an uncertain earlier call.
    Noop,
    /// The current transform differed from both target and expected; no setter ran.
    Conflict {
        /// Current transform that failed the expected-state precondition.
        observed: ObjectTransform,
    },
}

impl BlendProject {
    /// Captures at most `limit` owned object snapshots from the selected collection.
    ///
    /// The limit must be in `1..=4096`. The method observes at most one additional object to
    /// establish truncation and does not materialize the full Blender collection. Names are
    /// metadata; use the returned opaque selector for subsequent operations.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `limit` is outside `1..=4096`, the current-scene scope
    /// has no current scene, the scan finds a duplicate object session UID, an object changes
    /// identity while captured, or a stored transform value is not finite. Returns
    /// [`BlError::StaleDocument`] when this project's document is not current before the scan,
    /// and also checks it afterward; a scan failure followed by a failed check is returned as
    /// [`BlError::PrimaryAndValidation`]. Session-entry errors and Python exceptions from reading
    /// Blender objects are propagated.
    pub fn inventory_objects(
        &self,
        scope: ObjectInventoryScope,
        limit: usize,
    ) -> Result<ObjectInventory> {
        validate_limit(limit)?;
        self.ensure_current()?;
        let result = self.with_python(|access| inventory(access, self.epoch, scope, limit));
        self.finish_document_operation(result)
    }

    /// Reacquires an object selector and returns an owned current snapshot, if it remains in scope.
    ///
    /// A selector from another document returns [`BlError::StaleDocument`] before any object is
    /// reacquired. Deletion, scene changes for scene-scoped selectors, and absence from the
    /// captured scope return `Ok(None)`. Reacquisition scans the selected collection to prove
    /// unique identity, so its time is proportional to that collection; the inventory limit does
    /// not cap this lookup scan.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] for a selector or project whose document is not
    /// current, and [`BlError::ValueError`] if the scoped collection contains a duplicate session
    /// UID, the object changes identity while captured, or a stored transform value is not
    /// finite. The document is checked again afterward; a failure followed by a failed check is
    /// returned as [`BlError::PrimaryAndValidation`]. Session-entry errors and Python exceptions
    /// from reading Blender objects are propagated.
    pub fn inspect_object(&self, selector: ObjectSelector) -> Result<Option<ObjectSnapshot>> {
        self.ensure_selector_current(selector)?;
        let result = self.with_python(|access| {
            let Some(object) = reacquire_object(access, self.epoch, selector)? else {
                return Ok(None);
            };
            Ok(Some(snapshot(&object, access.checked_python()?, selector)?))
        });
        self.finish_document_operation(result)
    }

    /// Reacquires an object, checks its expected state, writes absolute local channels, and verifies
    /// exact RNA-precision readback. The target is checked before the precondition, so repeating a
    /// fully applied request returns [`ObjectEditState::Noop`].
    ///
    /// Each attempted setter dispatch invalidates outstanding evaluated-mesh reservations before
    /// result handling or readback. A setter failure or failed/mismatched readback returns
    /// [`BlError::PartialMutation`]; no rollback or automatic retry is attempted. These are local
    /// channels, not an evaluated world transform. Direct RNA writes follow Blender's data API and
    /// ignore the UI transform-lock flags.
    /// Reacquisition scans the selected collection to prove unique identity, so its time is
    /// proportional to that collection; the inventory limit does not cap this lookup scan.
    ///
    /// # Errors
    ///
    /// Before any setter runs, returns [`BlError::StaleDocument`] for a selector or project whose
    /// document is not current, [`BlError::ValueError`] if `edit.expected` or `edit.target` fails
    /// [`ObjectTransform::validated`] or reacquisition finds a duplicate session UID, and
    /// propagates session-entry errors and Python exceptions from reading the object. Once a
    /// setter is attempted, a setter failure or failed or mismatched readback is returned as
    /// [`BlError::PartialMutation`]. A failed document check after the operation is combined
    /// with any primary error.
    pub fn set_object_transform(
        &self,
        selector: ObjectSelector,
        edit: ObjectTransformEdit,
    ) -> Result<Option<ObjectEditReport>> {
        self.ensure_selector_current(selector)?;
        let expected = edit.expected.validated()?;
        let target = edit.target.validated()?;
        let result = self.with_python(|access| {
            let Some(object) = reacquire_object(access, self.epoch, selector)? else {
                return Ok(None);
            };
            let observed = read_transform(&object, access.checked_python()?)?;
            match decide_edit(observed, expected, target) {
                EditDecision::Noop => Ok(Some(ObjectEditReport {
                    selector,
                    state: ObjectEditState::Noop,
                    observed,
                })),
                EditDecision::Conflict => Ok(Some(ObjectEditReport {
                    selector,
                    state: ObjectEditState::Conflict { observed },
                    observed,
                })),
                EditDecision::Apply => {
                    let completed_steps = apply_transform(self, &object, access, observed, target)?;
                    let readback = access
                        .ensure_document_epoch(self.epoch)
                        .and_then(|()| read_transform(&object, access.checked_python()?));
                    let readback =
                        verify_readback(completed_steps, readback, target, self.ensure_current())?;
                    Ok(Some(ObjectEditReport {
                        selector,
                        state: ObjectEditState::Applied,
                        observed: readback,
                    }))
                }
            }
        });
        self.finish_document_operation(result)
    }

    fn ensure_selector_current(&self, selector: ObjectSelector) -> Result<()> {
        self.ensure_current()?;
        if selector.epoch != self.epoch {
            return Err(BlError::StaleDocument {
                expected_epoch: selector.epoch,
                actual_epoch: Some(self.epoch),
            });
        }
        Ok(())
    }

    fn finish_document_operation<T>(&self, result: Result<T>) -> Result<T> {
        finish_operation_result(result, self.ensure_current())
    }
}

fn finish_operation_result<T>(result: Result<T>, epoch_check: Result<()>) -> Result<T> {
    match (result, epoch_check) {
        (Ok(value), Ok(())) => Ok(value),
        (Ok(_), Err(validation)) => Err(validation),
        (Err(error), Ok(())) => Err(error),
        (
            Err(BlError::PartialMutation {
                operation,
                completed_steps,
                source,
            }),
            Err(validation),
        ) => Err(BlError::PartialMutation {
            operation,
            completed_steps,
            source: Box::new(BlError::PrimaryAndValidation {
                primary: source,
                validation: Box::new(validation),
            }),
        }),
        (Err(primary), Err(validation)) => Err(BlError::PrimaryAndValidation {
            primary: Box::new(primary),
            validation: Box::new(validation),
        }),
    }
}

fn validate_limit(limit: usize) -> Result<()> {
    if (1..=MAX_INVENTORY_LIMIT).contains(&limit) {
        Ok(())
    } else {
        Err(BlError::ValueError(format!(
            "object inventory limit must be in 1..={MAX_INVENTORY_LIMIT}"
        )))
    }
}

fn inventory(
    access: SessionAccess<'_, '_>,
    epoch: u64,
    scope: ObjectInventoryScope,
    limit: usize,
) -> Result<ObjectInventory> {
    use blr_sys::bpy::types::{BlendDataMethods, IDMethods, SceneMethods};
    use pyo3::types::PyAnyMethods;

    let py = access.checked_python()?;
    let (objects, scene_session_uid) = match scope {
        ObjectInventoryScope::CurrentScene => {
            let scene = bpy::context::scene(py)?.ok_or_else(|| {
                BlError::ValueError("no current Blender scene is available".into())
            })?;
            let scene_uid = scene.session_uid(py)?;
            (scene.objects(py)?, Some(scene_uid))
        }
        ObjectInventoryScope::Document => (bpy::data(py)?.objects(py)?, None),
    };

    let mut snapshots = Vec::with_capacity(limit);
    let mut identities = HashSet::with_capacity(limit.saturating_add(1));
    let mut complete = true;
    for item in objects.bind(py).try_iter()? {
        let object: Object = item?.extract()?;
        let uid = object.session_uid(py)?;
        if !identities.insert(uid) {
            return Err(BlError::ValueError(format!(
                "duplicate object session UID {uid} in scoped inventory"
            )));
        }
        if snapshots.len() == limit {
            complete = false;
            break;
        }
        let selector = ObjectSelector {
            epoch,
            object_session_uid: uid,
            scene_session_uid,
        };
        snapshots.push(snapshot_with_uid(&object, py, selector, uid)?);
    }
    snapshots.sort_unstable_by_key(|object| object.selector.object_session_uid);
    Ok(ObjectInventory {
        scope,
        objects: snapshots,
        complete,
    })
}

fn snapshot(object: &Object, py: Python<'_>, selector: ObjectSelector) -> Result<ObjectSnapshot> {
    snapshot_with_uid(object, py, selector, selector.object_session_uid)
}

fn snapshot_with_uid(
    object: &Object,
    py: Python<'_>,
    selector: ObjectSelector,
    uid: i64,
) -> Result<ObjectSnapshot> {
    use blr_sys::bpy::types::IDMethods;

    let current_uid = object.session_uid(py)?;
    if current_uid != uid {
        return Err(BlError::ValueError(
            "object identity changed while capturing its snapshot".into(),
        ));
    }
    Ok(ObjectSnapshot {
        selector,
        name: object.name(py)?,
        object_type: object.r#type(py)?,
        transform: read_transform(object, py)?,
    })
}

fn reacquire_object(
    access: SessionAccess<'_, '_>,
    epoch: u64,
    selector: ObjectSelector,
) -> Result<Option<Object>> {
    use blr_sys::bpy::types::{BlendDataMethods, IDMethods, SceneMethods};
    use pyo3::types::PyAnyMethods;

    if selector.epoch != epoch {
        return Err(BlError::StaleDocument {
            expected_epoch: selector.epoch,
            actual_epoch: Some(epoch),
        });
    }
    let py = access.checked_python()?;
    let objects = if let Some(scene_uid) = selector.scene_session_uid {
        let Some(scene) = bpy::context::scene(py)? else {
            return Ok(None);
        };
        if scene.session_uid(py)? != scene_uid {
            return Ok(None);
        }
        scene.objects(py)?
    } else {
        bpy::data(py)?.objects(py)?
    };

    let mut found = None;
    for item in objects.bind(py).try_iter()? {
        let object: Object = item?.extract()?;
        if object.session_uid(py)? == selector.object_session_uid {
            if found.is_some() {
                return Err(BlError::ValueError(format!(
                    "duplicate object session UID {} in scoped collection",
                    selector.object_session_uid
                )));
            }
            found = Some(object);
        }
    }
    Ok(found)
}

fn read_transform(object: &Object, py: Python<'_>) -> Result<ObjectTransform> {
    let rotation_mode = object.rotation_mode(py)?;
    let rotation = match rotation_mode {
        Object_rotation_mode::Xyz => ObjectRotation::EulerXyz(object.rotation_euler(py)?),
        Object_rotation_mode::Xzy => ObjectRotation::EulerXzy(object.rotation_euler(py)?),
        Object_rotation_mode::Yxz => ObjectRotation::EulerYxz(object.rotation_euler(py)?),
        Object_rotation_mode::Yzx => ObjectRotation::EulerYzx(object.rotation_euler(py)?),
        Object_rotation_mode::Zxy => ObjectRotation::EulerZxy(object.rotation_euler(py)?),
        Object_rotation_mode::Zyx => ObjectRotation::EulerZyx(object.rotation_euler(py)?),
        Object_rotation_mode::Quaternion => {
            ObjectRotation::QuaternionWxyz(object.rotation_quaternion(py)?)
        }
        Object_rotation_mode::AxisAngle => {
            ObjectRotation::AxisAngle(object.rotation_axis_angle(py)?)
        }
    };
    Ok(ObjectTransform {
        location: canonical_array(object.location(py)?, "location")?,
        rotation_mode,
        rotation: canonical_rotation(rotation)?,
        scale: canonical_array(object.scale(py)?, "scale")?,
    })
}

fn canonical_transform(mut transform: ObjectTransform) -> Result<ObjectTransform> {
    transform.location = canonical_array(transform.location, "location")?;
    transform.scale = canonical_array(transform.scale, "scale")?;
    transform.rotation = canonical_rotation(transform.rotation)?;
    if !rotation_matches_mode(transform.rotation_mode, transform.rotation) {
        return Err(BlError::ValueError(
            "object transform rotation variant must match rotation_mode".into(),
        ));
    }
    match transform.rotation {
        ObjectRotation::QuaternionWxyz(quaternion)
            if quaternion.iter().all(|component| *component == 0.0) =>
        {
            return Err(BlError::ValueError(
                "object quaternion must be nonzero".into(),
            ));
        }
        ObjectRotation::AxisAngle([angle, x, y, z])
            if angle != 0.0 && x == 0.0 && y == 0.0 && z == 0.0 =>
        {
            return Err(BlError::ValueError(
                "nonzero axis-angle rotation requires a nonzero axis".into(),
            ));
        }
        _ => {}
    }
    Ok(transform)
}

fn canonical_rotation(rotation: ObjectRotation) -> Result<ObjectRotation> {
    Ok(match rotation {
        ObjectRotation::EulerXyz(value) => {
            ObjectRotation::EulerXyz(canonical_array(value, "Euler XYZ rotation")?)
        }
        ObjectRotation::EulerXzy(value) => {
            ObjectRotation::EulerXzy(canonical_array(value, "Euler XZY rotation")?)
        }
        ObjectRotation::EulerYxz(value) => {
            ObjectRotation::EulerYxz(canonical_array(value, "Euler YXZ rotation")?)
        }
        ObjectRotation::EulerYzx(value) => {
            ObjectRotation::EulerYzx(canonical_array(value, "Euler YZX rotation")?)
        }
        ObjectRotation::EulerZxy(value) => {
            ObjectRotation::EulerZxy(canonical_array(value, "Euler ZXY rotation")?)
        }
        ObjectRotation::EulerZyx(value) => {
            ObjectRotation::EulerZyx(canonical_array(value, "Euler ZYX rotation")?)
        }
        ObjectRotation::QuaternionWxyz(value) => {
            ObjectRotation::QuaternionWxyz(canonical_array(value, "quaternion rotation")?)
        }
        ObjectRotation::AxisAngle(value) => {
            ObjectRotation::AxisAngle(canonical_array(value, "axis-angle rotation")?)
        }
    })
}

fn canonical_array<const N: usize>(values: [f64; N], channel: &str) -> Result<[f64; N]> {
    let mut canonical = [0.0; N];
    for (target, value) in canonical.iter_mut().zip(values) {
        if !value.is_finite() {
            return Err(BlError::ValueError(format!(
                "object {channel} values must be finite"
            )));
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "rounding to Blender's f32 RNA precision is the canonicalization; an \
                      overflow becomes infinite and is rejected below"
        )]
        let value = value as f32;
        if !value.is_finite() {
            return Err(BlError::ValueError(format!(
                "object {channel} values must fit Blender's f32 precision"
            )));
        }
        *target = f64::from(value);
    }
    Ok(canonical)
}

fn rotation_matches_mode(mode: Object_rotation_mode, rotation: ObjectRotation) -> bool {
    matches!(
        (mode, rotation),
        (Object_rotation_mode::Xyz, ObjectRotation::EulerXyz(_))
            | (Object_rotation_mode::Xzy, ObjectRotation::EulerXzy(_))
            | (Object_rotation_mode::Yxz, ObjectRotation::EulerYxz(_))
            | (Object_rotation_mode::Yzx, ObjectRotation::EulerYzx(_))
            | (Object_rotation_mode::Zxy, ObjectRotation::EulerZxy(_))
            | (Object_rotation_mode::Zyx, ObjectRotation::EulerZyx(_))
            | (
                Object_rotation_mode::Quaternion,
                ObjectRotation::QuaternionWxyz(_)
            )
            | (
                Object_rotation_mode::AxisAngle,
                ObjectRotation::AxisAngle(_)
            )
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum EditDecision {
    Apply,
    Noop,
    Conflict,
}

fn decide_edit(
    observed: ObjectTransform,
    expected: ObjectTransform,
    target: ObjectTransform,
) -> EditDecision {
    if observed == target {
        EditDecision::Noop
    } else if observed == expected {
        EditDecision::Apply
    } else {
        EditDecision::Conflict
    }
}

#[expect(
    clippy::float_cmp,
    reason = "both transforms are canonicalized to Blender's f32 RNA precision, so exact \
              inequality decides whether a setter must run"
)]
fn apply_transform(
    project: &BlendProject,
    object: &Object,
    access: SessionAccess<'_, '_>,
    observed: ObjectTransform,
    target: ObjectTransform,
) -> Result<usize> {
    let py = access.checked_python()?;
    let mut completed = 0;
    if observed.rotation_mode != target.rotation_mode {
        completed = dispatch_setter(project, completed, || {
            object.set_rotation_mode(py, &target.rotation_mode)
        })?;
    }
    if observed.location != target.location {
        completed = dispatch_setter(project, completed, || {
            object.set_location(py, &target.location)
        })?;
    }
    if observed.rotation_mode != target.rotation_mode || observed.rotation != target.rotation {
        let set_rotation = || match target.rotation {
            ObjectRotation::EulerXyz(value)
            | ObjectRotation::EulerXzy(value)
            | ObjectRotation::EulerYxz(value)
            | ObjectRotation::EulerYzx(value)
            | ObjectRotation::EulerZxy(value)
            | ObjectRotation::EulerZyx(value) => object.set_rotation_euler(py, &value),
            ObjectRotation::QuaternionWxyz(value) => object.set_rotation_quaternion(py, &value),
            ObjectRotation::AxisAngle(value) => object.set_rotation_axis_angle(py, &value),
        };
        completed = dispatch_setter(project, completed, set_rotation)?;
    }
    if observed.scale != target.scale {
        completed = dispatch_setter(project, completed, || object.set_scale(py, &target.scale))?;
    }
    Ok(completed)
}

fn dispatch_setter(
    project: &BlendProject,
    completed: usize,
    setter: impl FnOnce() -> PyResult<()>,
) -> Result<usize> {
    let dispatched = mesh_geometry::fenced_outcome(setter);
    let epoch_check = project.ensure_current();
    match dispatched {
        DispatchOutcome::Attempted(dispatched) => {
            classify_setter_result(completed, dispatched, epoch_check)
        }
        DispatchOutcome::Blocked(error) => match epoch_check {
            Ok(()) if completed == 0 => Err(error),
            Ok(()) => Err(partial_mutation(completed, error)),
            Err(validation) if completed == 0 => Err(BlError::PrimaryAndValidation {
                primary: Box::new(error),
                validation: Box::new(validation),
            }),
            Err(validation) => Err(partial_mutation(
                completed,
                BlError::PrimaryAndValidation {
                    primary: Box::new(error),
                    validation: Box::new(validation),
                },
            )),
        },
    }
}

fn classify_setter_result(
    completed: usize,
    dispatched: Result<()>,
    epoch_check: Result<()>,
) -> Result<usize> {
    match (dispatched, epoch_check) {
        (Ok(()), Ok(())) => Ok(completed + 1),
        (Err(error), Ok(())) => Err(partial_mutation(completed, error)),
        (Ok(()), Err(stale)) => Err(partial_mutation(completed + 1, stale)),
        // The epoch check is still performed, but `PrimaryAndCleanup` is reserved for actual
        // cleanup failures. Preserve the dispatched operation's structured failure here; the
        // partial-mutation state already requires inspection before recovery.
        (Err(error), Err(validation)) => Err(partial_mutation(
            completed,
            BlError::PrimaryAndValidation {
                primary: Box::new(error),
                validation: Box::new(validation),
            },
        )),
    }
}

fn verify_readback(
    completed_steps: usize,
    readback: Result<ObjectTransform>,
    target: ObjectTransform,
    epoch_check: Result<()>,
) -> Result<ObjectTransform> {
    let result = match readback {
        Ok(readback) if readback == target => Ok(readback),
        Ok(_) => Err(BlError::ValueError(
            "object transform readback did not match the absolute target".into(),
        )),
        Err(error) => Err(error),
    };
    match (result, epoch_check) {
        (Ok(readback), Ok(())) => Ok(readback),
        (Err(error), Ok(())) => Err(partial_mutation(completed_steps, error)),
        (Ok(_), Err(stale)) => Err(partial_mutation(completed_steps, stale)),
        // Both fallible operations were checked. Keep the actual readback error as the reported
        // cause; callers must inspect again, and stale selectors will fail closed on that call.
        (Err(error), Err(validation)) => Err(partial_mutation(
            completed_steps,
            BlError::PrimaryAndValidation {
                primary: Box::new(error),
                validation: Box::new(validation),
            },
        )),
    }
}

fn partial_mutation(completed_steps: usize, source: BlError) -> BlError {
    BlError::PartialMutation {
        operation: EDIT_OPERATION,
        completed_steps,
        source: Box::new(source),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transform(location: [f64; 3]) -> ObjectTransform {
        ObjectTransform {
            location,
            rotation_mode: Object_rotation_mode::Xyz,
            rotation: ObjectRotation::EulerXyz([0.0; 3]),
            scale: [1.0; 3],
        }
    }

    #[test]
    fn inventory_limit_is_bounded_and_rejects_zero() {
        assert!(
            validate_limit(1).is_ok(),
            "minimum inventory limit is valid"
        );
        assert!(
            validate_limit(MAX_INVENTORY_LIMIT).is_ok(),
            "maximum inventory limit is valid"
        );
        assert!(
            matches!(validate_limit(0), Err(BlError::ValueError(_))),
            "zero inventory limit is rejected"
        );
        assert!(
            matches!(
                validate_limit(MAX_INVENTORY_LIMIT + 1),
                Err(BlError::ValueError(_))
            ),
            "inventory limit above maximum is rejected"
        );
    }

    #[test]
    #[allow(
        clippy::float_cmp,
        reason = "canonicalization must yield exactly the f32-rounded value"
    )]
    fn transform_validation_canonicalizes_f32_and_rejects_bad_inputs() {
        let canonical = transform([0.1, 0.0, 0.0])
            .validated()
            .expect("valid transform");
        assert_eq!(
            canonical.location[0],
            f64::from(0.1_f32),
            "location is rounded to blender precision"
        );
        assert!(
            canonical_transform(transform([f64::NAN, 0.0, 0.0])).is_err(),
            "nonfinite location is rejected"
        );
        assert!(
            canonical_transform(transform([f64::MAX, 0.0, 0.0])).is_err(),
            "location beyond blender precision is rejected"
        );
        assert!(
            canonical_transform(ObjectTransform {
                rotation: ObjectRotation::EulerXzy([0.0; 3]),
                ..transform([0.0; 3])
            })
            .is_err(),
            "rotation variant must match its mode"
        );
    }

    #[test]
    fn transform_validation_pairs_each_mode_with_only_its_variant() {
        let pairs = [
            (
                Object_rotation_mode::Xyz,
                ObjectRotation::EulerXyz([0.0; 3]),
            ),
            (
                Object_rotation_mode::Xzy,
                ObjectRotation::EulerXzy([0.0; 3]),
            ),
            (
                Object_rotation_mode::Yxz,
                ObjectRotation::EulerYxz([0.0; 3]),
            ),
            (
                Object_rotation_mode::Yzx,
                ObjectRotation::EulerYzx([0.0; 3]),
            ),
            (
                Object_rotation_mode::Zxy,
                ObjectRotation::EulerZxy([0.0; 3]),
            ),
            (
                Object_rotation_mode::Zyx,
                ObjectRotation::EulerZyx([0.0; 3]),
            ),
            (
                Object_rotation_mode::Quaternion,
                ObjectRotation::QuaternionWxyz([1.0, 0.0, 0.0, 0.0]),
            ),
            (
                Object_rotation_mode::AxisAngle,
                ObjectRotation::AxisAngle([0.0, 0.0, 0.0, 1.0]),
            ),
        ];
        for (mode_index, (rotation_mode, _)) in pairs.iter().enumerate() {
            for (rotation_index, (_, rotation)) in pairs.iter().enumerate() {
                let result = ObjectTransform {
                    rotation_mode: *rotation_mode,
                    rotation: *rotation,
                    ..transform([0.0; 3])
                }
                .validated();
                assert_eq!(
                    result.is_ok(),
                    mode_index == rotation_index,
                    "{rotation_mode:?} with {rotation:?}: {result:?}"
                );
            }
        }
    }

    #[test]
    fn transform_validation_checks_rotation_after_f32_rounding_and_every_channel() {
        // 1e-50 is nonzero in f64 but rounds to zero at Blender's f32 RNA precision.
        let tiny = 1e-50;
        let quaternion = ObjectTransform {
            rotation_mode: Object_rotation_mode::Quaternion,
            rotation: ObjectRotation::QuaternionWxyz([tiny; 4]),
            ..transform([0.0; 3])
        };
        assert!(
            matches!(quaternion.validated(), Err(BlError::ValueError(message)) if message.contains("nonzero")),
            "quaternion that rounds to zero is rejected"
        );
        let axis_angle = ObjectTransform {
            rotation_mode: Object_rotation_mode::AxisAngle,
            rotation: ObjectRotation::AxisAngle([0.5, tiny, tiny, tiny]),
            ..transform([0.0; 3])
        };
        assert!(
            matches!(axis_angle.validated(), Err(BlError::ValueError(message)) if message.contains("nonzero axis")),
            "axis angle with a zero rounded axis is rejected"
        );

        let mut scaled = transform([0.0; 3]);
        scaled.scale = [1.0, f64::NAN, 1.0];
        assert!(scaled.validated().is_err(), "nonfinite scale is rejected");
        scaled.scale = [0.0; 3];
        assert!(
            scaled.validated().is_ok(),
            "zero scale components are valid"
        );
        let mut rotated = transform([0.0; 3]);
        rotated.rotation = ObjectRotation::EulerXyz([0.0, f64::INFINITY, 0.0]);
        assert!(
            rotated.validated().is_err(),
            "nonfinite rotation is rejected"
        );
    }

    #[test]
    fn axis_angle_identity_accepts_zero_axis_but_nonzero_angle_requires_axis() {
        let mut identity = transform([0.0; 3]);
        identity.rotation_mode = Object_rotation_mode::AxisAngle;
        identity.rotation = ObjectRotation::AxisAngle([0.0; 4]);
        assert!(
            canonical_transform(identity).is_ok(),
            "identity axis angle accepts a zero axis"
        );
        identity.rotation = ObjectRotation::AxisAngle([0.5, 0.0, 0.0, 0.0]);
        assert!(
            canonical_transform(identity).is_err(),
            "nonzero axis angle requires a nonzero axis"
        );
        identity.rotation_mode = Object_rotation_mode::Quaternion;
        identity.rotation = ObjectRotation::QuaternionWxyz([0.0; 4]);
        assert!(
            canonical_transform(identity).is_err(),
            "zero quaternion is rejected"
        );
    }

    #[test]
    fn no_op_precedes_conflict_and_target_is_absolute() {
        let current = transform([1.0, 0.0, 0.0]);
        let expected = transform([0.0; 3]);
        let target = transform([1.0, 0.0, 0.0]);
        assert_eq!(
            decide_edit(current, expected, target),
            EditDecision::Noop,
            "target already present is a no op"
        );
        assert_eq!(
            decide_edit(transform([2.0, 0.0, 0.0]), expected, target),
            EditDecision::Conflict,
            "unexpected current transform is a conflict"
        );
        assert_eq!(
            decide_edit(expected, expected, target),
            EditDecision::Apply,
            "matching expected transform permits the edit"
        );
    }

    #[test]
    fn dispatched_setter_and_unverifiable_readback_are_partial_mutations() {
        let setter =
            classify_setter_result(2, Err(BlError::ValueError("setter failed".into())), Ok(()))
                .expect_err("dispatched setter errors must be partial");
        assert!(
            matches!(
                setter,
                BlError::PartialMutation {
                    operation: EDIT_OPERATION,
                    completed_steps: 2,
                    ..
                }
            ),
            "dispatched setter failure is reported as partial mutation"
        );

        let expected = transform([1.0, 0.0, 0.0]);
        let mismatched = verify_readback(3, Ok(transform([2.0, 0.0, 0.0])), expected, Ok(()))
            .expect_err("mismatched readback must be partial");
        assert!(
            matches!(
                mismatched,
                BlError::PartialMutation {
                    operation: EDIT_OPERATION,
                    completed_steps: 3,
                    ..
                }
            ),
            "mismatched readback is reported as partial mutation"
        );
        let failed_readback = verify_readback(
            3,
            Err(BlError::TypeError("readback failed".into())),
            expected,
            Ok(()),
        )
        .expect_err("failed readback must be partial");
        assert!(
            matches!(failed_readback, BlError::PartialMutation { .. }),
            "failed readback is reported as partial mutation"
        );

        let stale = BlError::StaleDocument {
            expected_epoch: 1,
            actual_epoch: Some(2),
        };
        let setter_and_epoch_error = classify_setter_result(
            0,
            Err(BlError::ValueError("setter failed".into())),
            Err(stale),
        )
        .expect_err("setter error remains partial when the epoch check also fails");
        assert!(
            matches!(
                setter_and_epoch_error,
                BlError::PartialMutation { source, .. }
                    if matches!(source.as_ref(), BlError::PrimaryAndValidation { primary, validation }
                        if matches!(primary.as_ref(), BlError::ValueError(message) if message == "setter failed")
                        && matches!(validation.as_ref(), BlError::StaleDocument { .. }))
            ),
            "setter and epoch failures are both retained"
        );

        let stale = BlError::StaleDocument {
            expected_epoch: 1,
            actual_epoch: Some(2),
        };
        let readback_and_epoch_error = verify_readback(
            1,
            Err(BlError::TypeError("readback failed".into())),
            expected,
            Err(stale),
        )
        .expect_err("readback error remains partial when the epoch check also fails");
        assert!(
            matches!(
                readback_and_epoch_error,
                BlError::PartialMutation { source, .. }
                    if matches!(source.as_ref(), BlError::PrimaryAndValidation { primary, validation }
                        if matches!(primary.as_ref(), BlError::TypeError(message) if message == "readback failed")
                        && matches!(validation.as_ref(), BlError::StaleDocument { .. }))
            ),
            "readback and epoch failures are both retained"
        );
    }

    #[test]
    fn operation_finish_preserves_primary_and_epoch_validation_failures() {
        let stale = || BlError::StaleDocument {
            expected_epoch: 1,
            actual_epoch: Some(2),
        };
        let paired = finish_operation_result::<()>(
            Err(BlError::TypeError("inspection failed".into())),
            Err(stale()),
        )
        .expect_err("both failures must be retained");
        assert!(
            matches!(
                paired,
                BlError::PrimaryAndValidation { primary, validation }
                    if matches!(*primary, BlError::TypeError(ref message) if message == "inspection failed")
                    && matches!(*validation, BlError::StaleDocument { .. })
            ),
            "operation and epoch failures are both retained"
        );

        let paired_partial = finish_operation_result::<()>(
            Err(partial_mutation(
                2,
                BlError::TypeError("setter failed".into()),
            )),
            Err(stale()),
        )
        .expect_err("partial mutation and stale epoch must both be retained");
        assert!(
            matches!(
                paired_partial,
                BlError::PartialMutation {
                    completed_steps: 2,
                    source,
                    ..
                } if matches!(source.as_ref(), BlError::PrimaryAndValidation { primary, validation }
                    if matches!(primary.as_ref(), BlError::TypeError(message) if message == "setter failed")
                    && matches!(validation.as_ref(), BlError::StaleDocument { .. }))
            ),
            "partial mutation and epoch failures are both retained"
        );
    }

    #[test]
    fn truncated_inventory_never_proves_unique_or_absent() {
        let snapshot = ObjectSnapshot {
            selector: ObjectSelector {
                epoch: 1,
                object_session_uid: 5,
                scene_session_uid: None,
            },
            name: "Cube".into(),
            object_type: Object_type::Mesh,
            transform: transform([0.0; 3]),
        };
        let incomplete = ObjectInventory {
            scope: ObjectInventoryScope::Document,
            objects: vec![snapshot.clone()],
            complete: false,
        };
        assert_eq!(
            incomplete.select_unique_name("Cube"),
            ObjectNameSelection::Incomplete,
            "truncated inventory cannot prove a unique name"
        );
        assert_eq!(
            incomplete.select_unique_name("Missing"),
            ObjectNameSelection::Incomplete,
            "truncated inventory cannot prove a missing name"
        );
        let complete = ObjectInventory {
            complete: true,
            ..incomplete.clone()
        };
        assert!(
            matches!(
                complete.select_unique_name("Cube"),
                ObjectNameSelection::Unique(found) if found.selector == snapshot.selector
            ),
            "complete inventory proves a unique name"
        );
        assert_eq!(
            complete.select_unique_name("Missing"),
            ObjectNameSelection::NotFound,
            "complete inventory proves a missing name"
        );
        let ambiguous = ObjectInventory {
            objects: vec![snapshot.clone(), snapshot],
            complete: false,
            ..incomplete
        };
        assert_eq!(
            ambiguous.select_unique_name("Cube"),
            ObjectNameSelection::Ambiguous,
            "multiple observed names prove ambiguity"
        );
        let complete_ambiguous = ObjectInventory {
            complete: true,
            ..ambiguous
        };
        assert_eq!(
            complete_ambiguous.select_unique_name("Cube"),
            ObjectNameSelection::Ambiguous,
            "complete inventory preserves ambiguity"
        );
    }

    #[test]
    fn selector_equality_includes_document_and_scene_anchors() {
        let selector = ObjectSelector {
            epoch: 8,
            object_session_uid: 21,
            scene_session_uid: Some(34),
        };
        assert_eq!(selector, selector, "selector is equal to itself");
        assert_ne!(
            selector,
            ObjectSelector {
                epoch: 9,
                ..selector
            },
            "selector equality includes the document epoch"
        );
        assert_ne!(
            selector,
            ObjectSelector {
                scene_session_uid: None,
                ..selector
            },
            "selector equality includes the scene identity"
        );
    }
}
