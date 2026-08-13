//! Ergonomics for the generated [`Object`] newtype.
//!
//! The per-subtype object newtypes and the `Object` -> subtype downcasts are provided by
//! `blr_sys` (generic `PyObjectBase::downcast::<T>()`). The hand layer keeps only the workflow
//! ergonomics that survive the migration, rebased onto `blr_sys` + the [`crate::math`] layer and
//! standardized on `f64`. Operators are omitted from the reduced generated surface, so calls go
//! through `bpy::ops_call` with keyword dictionaries.
use crate::runtime::SessionAccess;
use crate::types::armature::{validate_bone_plan, BoneSpec};
use crate::types::nodes::{GeometryNodeTree, NodesModifier};
use crate::types::objects::mesh_geometry::EvaluatedMesh;
use crate::types::objects::modifier::ModifierExt;
use crate::types::temp_override::TempOverride;
use crate::utils::pyx::{
    finish_with_cleanup, get_opt, rna_pointer, scene_master_collection, single_object_override,
};
use crate::{
    bpy,
    enums::{Alignment, OriginCenter, OriginType},
    error::BlError,
    math,
    result::Result,
};
use blr_sys::bpy::types::{
    BlendDataMethods, Bone, Camera, Collection, Constraint, Constraint_type, Depsgraph, IDMethods,
    Light, Light_type, Material, Mesh, Modifier, ModifierMethods, Modifier_type,
    NodesModifierMethods, Object, ObjectMethods, Object_mode, Object_rotation_mode, Object_type,
    PoseBone, ShapeKey, VertexGroup, ViewLayer, ViewLayerMethods,
};
use blr_sys::PyObjectBase;
use blr_sys::PyTypeMarker;
use nalgebra::UnitQuaternion;
use pyo3::{intern, prelude::*, types::PyDict};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    panic::{catch_unwind, resume_unwind, AssertUnwindSafe},
};

struct ObjectContextSnapshot {
    selected: Vec<Object>,
    active: Option<Object>,
}

impl ObjectContextSnapshot {
    fn clone_ref(&self, py: Python<'_>) -> Self {
        Self {
            selected: self
                .selected
                .iter()
                .map(|object| object.clone_ref(py))
                .collect(),
            active: self.active.as_ref().map(|object| object.clone_ref(py)),
        }
    }
}

thread_local! {
    /// Original selections held while one receiver remains in a non-Object mode. Blender cannot
    /// reselect other objects without adding them to multi-object Edit Mode, so restoration is
    /// deferred until that receiver returns to Object mode.
    static MODE_CONTEXT_SNAPSHOTS: RefCell<HashMap<usize, ObjectContextSnapshot>> =
        RefCell::new(HashMap::new());
}

/// Returns the active object, erroring if there is none.
fn active_object_required(py: Python) -> Result<Object> {
    bpy::context_manifest::active_object(py)?
        .ok_or_else(|| BlError::ValueError("There is no active object".to_string()))
}

/// Proves that `modifier` is the exact Python object in `object`'s modifier collection.
///
/// Modifier names are only unique within one object, so a name lookup is not an ownership check.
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

fn set_selected(
    py: Python<'_>,
    object: &Object,
    selected: bool,
    view_layer: &ViewLayer,
) -> Result<()> {
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "state"), selected)?;
    kwargs.set_item(intern!(py, "view_layer"), view_layer.bind(py))?;
    object
        .bind(py)
        .call_method(intern!(py, "select_set"), (), Some(&kwargs))?;
    Ok(())
}

fn restore_selection(
    py: Python<'_>,
    view_layer: &ViewLayer,
    selected_before: &[Object],
) -> Result<()> {
    let selected_before_ids = selected_before
        .iter()
        .map(|object| rna_pointer(object.bind(py).as_any()))
        .collect::<Result<HashSet<_>>>()?;
    let mut result = Ok(());

    match bpy::context_manifest::selected_objects(py) {
        Ok(current) => {
            for object in current {
                let should_remain = rna_pointer(object.bind(py).as_any())
                    .map(|identity| selected_before_ids.contains(&identity));
                let step = should_remain.and_then(|should_remain| {
                    if should_remain {
                        Ok(())
                    } else {
                        set_selected(py, &object, false, view_layer)
                    }
                });
                result = finish_with_cleanup(result, step);
            }
        }
        Err(error) => result = Err(error),
    }

    for object in selected_before {
        result = finish_with_cleanup(result, set_selected(py, object, true, view_layer));
    }
    result
}

fn set_active_object(
    py: Python<'_>,
    view_layer: &ViewLayer,
    active: Option<&Object>,
) -> Result<()> {
    let objects = view_layer.objects(py)?;
    match active {
        Some(active) => objects
            .bind(py)
            .setattr(intern!(py, "active"), active.bind(py))?,
        None => objects.bind(py).setattr(intern!(py, "active"), py.None())?,
    }
    Ok(())
}

fn restore_object_context(
    py: Python<'_>,
    view_layer: &ViewLayer,
    snapshot: &ObjectContextSnapshot,
) -> Result<()> {
    finish_with_cleanup(
        restore_selection(py, view_layer, &snapshot.selected),
        set_active_object(py, view_layer, snapshot.active.as_ref()),
    )
}

fn isolate_receiver_selection(
    object: &Object,
    py: Python<'_>,
) -> Result<(ViewLayer, ObjectContextSnapshot)> {
    let view_layer = bpy::context::view_layer(py)?
        .ok_or_else(|| BlError::ValueError("There is no active view layer".to_owned()))?;
    let snapshot = ObjectContextSnapshot {
        selected: bpy::context_manifest::selected_objects(py)?,
        active: bpy::context_manifest::active_object(py)?,
    };
    let receiver_id = rna_pointer(object.bind(py).as_any())?;

    let mut setup = Ok(());
    let mut receiver_selected = false;
    for selected in &snapshot.selected {
        match rna_pointer(selected.bind(py).as_any()) {
            Ok(identity) if identity == receiver_id => receiver_selected = true,
            Ok(_) => {
                setup = finish_with_cleanup(setup, set_selected(py, selected, false, &view_layer));
            }
            Err(error) => setup = finish_with_cleanup(setup, Err(error)),
        }
    }
    if !receiver_selected {
        setup = finish_with_cleanup(setup, set_selected(py, object, true, &view_layer));
    }
    setup = finish_with_cleanup(setup, set_active_object(py, &view_layer, Some(object)));
    if let Err(error) = setup {
        return finish_with_cleanup(
            Err(error),
            restore_object_context(py, &view_layer, &snapshot),
        );
    }

    let isolated = bpy::context_manifest::selected_objects(py)?;
    let isolated_ids = isolated
        .iter()
        .map(|selected| rna_pointer(selected.bind(py).as_any()))
        .collect::<Result<Vec<_>>>()?;
    if isolated_ids.len() != 1 || isolated_ids[0] != receiver_id {
        return finish_with_cleanup(
            Err(BlError::ValueError(
                "failed to isolate the receiver as the sole selected object".to_owned(),
            )),
            restore_object_context(py, &view_layer, &snapshot),
        );
    }

    let isolated_active = bpy::context_manifest::active_object(py)?
        .ok_or_else(|| BlError::ValueError("isolated receiver is not active".to_owned()))?;
    if rna_pointer(isolated_active.bind(py).as_any())? != receiver_id {
        return finish_with_cleanup(
            Err(BlError::ValueError(
                "failed to isolate the receiver as the active object".to_owned(),
            )),
            restore_object_context(py, &view_layer, &snapshot),
        );
    }

    Ok((view_layer, snapshot))
}

fn run_receiver_override_parts<'py, R>(
    object: &Object,
    access: SessionAccess<'_, 'py>,
    operation: impl FnOnce(Python<'py>) -> Result<R>,
) -> Result<(Result<R>, Result<()>)> {
    let py = access.raw_python();
    let overrides = single_object_override(py, object.bind(py).as_any())?;
    let mut guard = TempOverride::new(access, &overrides)?;
    let primary = operation(py);
    let cleanup = guard.close(access);
    Ok((primary, cleanup))
}

fn with_receiver_operator<'py, R>(
    object: &Object,
    access: SessionAccess<'_, 'py>,
    operation: impl FnOnce(Python<'py>) -> Result<R>,
) -> Result<R> {
    let py = access.raw_python();
    let (view_layer, snapshot) = isolate_receiver_selection(object, py)?;
    let primary = match run_receiver_override_parts(object, access, operation) {
        Ok((primary, cleanup)) => finish_with_cleanup(primary, cleanup),
        Err(error) => Err(error),
    };
    finish_with_cleanup(primary, restore_object_context(py, &view_layer, &snapshot))
}

fn saved_mode_context(py: Python<'_>, receiver_id: usize) -> Option<ObjectContextSnapshot> {
    MODE_CONTEXT_SNAPSHOTS.with(|snapshots| {
        snapshots
            .borrow()
            .get(&receiver_id)
            .map(|snapshot| snapshot.clone_ref(py))
    })
}

fn save_mode_context(receiver_id: usize, snapshot: ObjectContextSnapshot) {
    MODE_CONTEXT_SNAPSHOTS.with(|snapshots| {
        snapshots
            .borrow_mut()
            .entry(receiver_id)
            .or_insert(snapshot);
    });
}

fn clear_mode_context(receiver_id: usize) {
    MODE_CONTEXT_SNAPSHOTS.with(|snapshots| {
        snapshots.borrow_mut().remove(&receiver_id);
    });
}

fn partial_bone_mutation(completed_steps: usize, source: BlError) -> BlError {
    BlError::PartialMutation {
        operation: "add_bones",
        completed_steps,
        source: Box::new(source),
    }
}

/// Builds a prevalidated bone plan while reporting the exact number of completed Blender writes.
fn build_bones(object: &Object, py: Python, bones: &[BoneSpec]) -> Result<()> {
    let edit_bones = object
        .bind(py)
        .getattr(intern!(py, "data"))?
        .getattr(intern!(py, "edit_bones"))?;
    let mut completed_steps = 0;
    for spec in bones {
        let edit_bone = edit_bones
            .call_method1(intern!(py, "new"), (spec.name.as_str(),))
            .map_err(|error| partial_bone_mutation(completed_steps, error.into()))?;
        completed_steps += 1;
        edit_bone
            .setattr(intern!(py, "head"), spec.head)
            .map_err(|error| partial_bone_mutation(completed_steps, error.into()))?;
        completed_steps += 1;
        edit_bone
            .setattr(intern!(py, "tail"), spec.tail)
            .map_err(|error| partial_bone_mutation(completed_steps, error.into()))?;
        completed_steps += 1;
        edit_bone
            .setattr(intern!(py, "roll"), spec.roll)
            .map_err(|error| partial_bone_mutation(completed_steps, error.into()))?;
        completed_steps += 1;
    }
    for spec in bones {
        if let Some(parent_name) = &spec.parent {
            let parent_bone = edit_bones
                .call_method1(intern!(py, "get"), (parent_name.as_str(),))
                .map_err(|error| partial_bone_mutation(completed_steps, error.into()))?;
            if parent_bone.is_none() {
                return Err(partial_bone_mutation(
                    completed_steps,
                    BlError::ValueError(format!(
                        "prevalidated parent {:?} disappeared while creating bone {:?}",
                        parent_name, spec.name
                    )),
                ));
            }
            let child_bone = edit_bones
                .call_method1(intern!(py, "get"), (spec.name.as_str(),))
                .map_err(|error| partial_bone_mutation(completed_steps, error.into()))?;
            if child_bone.is_none() {
                return Err(partial_bone_mutation(
                    completed_steps,
                    BlError::ValueError(format!(
                        "newly-created bone {:?} disappeared before parenting",
                        spec.name
                    )),
                ));
            }
            child_bone
                .setattr(intern!(py, "parent"), &parent_bone)
                .map_err(|error| partial_bone_mutation(completed_steps, error.into()))?;
            completed_steps += 1;
        }
    }
    Ok(())
}

/// Per-channel result of [`ObjectExt::keyframe_transform`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyframeTransformOutcome {
    /// Whether Blender inserted the location keyframe.
    pub location: bool,
    /// Whether Blender inserted the Euler-rotation keyframe.
    pub rotation_euler: bool,
    /// Whether Blender inserted the scale keyframe.
    pub scale: bool,
}

impl KeyframeTransformOutcome {
    /// Returns `true` only when Blender reported insertion for all three transform channels.
    #[must_use]
    pub const fn all_inserted(self) -> bool {
        self.location && self.rotation_euler && self.scale
    }
}

/// Ergonomic extension methods for the generated [`Object`] newtype.
///
/// Bring this trait into scope to call the constructors and transform helpers, e.g.
/// `use blr::types::ObjectExt;` then `Object::new_mesh(access, [0.0; 3], [0.0; 3])`.
pub trait ObjectExt: Sized {
    /// Creates a new camera object at the given world-space location and Euler rotation, leaving it active.
    fn new_camera(
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Self>;
    /// Creates a new plain-axes empty object at the given world-space location and Euler rotation.
    fn new_empty(
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Self>;
    /// Creates a new light object of the given [`Light_type`] at the given location and Euler rotation.
    fn new_light(
        access: SessionAccess<'_, '_>,
        r#type: Light_type,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Self>;
    /// Creates a new empty mesh object at the given world-space location and Euler rotation.
    fn new_mesh(
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Self>;
    /// Creates a new randomly-populated point-cloud object at the given world-space location and
    /// Euler rotation. Uses `object.pointcloud_random_add` (always available in Blender 5.2),
    /// which seeds the cloud with a small set of random points; the cloud is **not** empty.
    fn new_pointcloud(
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Self>;
    /// Creates a new text object at the given world-space location and Euler rotation.
    fn new_text(
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Self>;
    /// Creates a new volume object at the given world-space location and Euler rotation.
    fn new_volume(
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Self>;

    /// Looks up an object by name in `bpy.data.objects`, erroring if no such object exists.
    fn from_name(access: SessionAccess<'_, '_>, name: &str) -> Result<Object>;
    /// Returns the currently active object, or `None` if there is none.
    fn try_from_active(access: SessionAccess<'_, '_>) -> Result<Option<Object>>;

    /// Makes this object the active object in the current view layer.
    fn set_active(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Removes this object from `bpy.data.objects` with `do_unlink = true`.
    fn delete(self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Returns this object's [`Object_type`] (MESH, CAMERA, LIGHT, …).
    fn object_type(&self, access: SessionAccess<'_, '_>) -> Result<Object_type>;

    /// Adds `translation` to this object's `location`. For an unparented object (what every
    /// `new_*` constructor produces) this is a world-space delta; for a parented object `location`
    /// is expressed in the parent's frame, so the delta is applied there, not in world space.
    fn translate(&self, access: SessionAccess<'_, '_>, translation: [f64; 3]) -> Result<()>;
    /// Adds an XYZ Euler rotation (radians) to this object's current rotation.
    fn rotate_euler(&self, access: SessionAccess<'_, '_>, rotation: [f64; 3]) -> Result<()>;
    /// Composes `rotation` onto this object's current quaternion rotation.
    fn rotate_quaternion(
        &self,
        access: SessionAccess<'_, '_>,
        rotation: UnitQuaternion<f64>,
    ) -> Result<()>;
    /// Component-multiplies this object's current scale by `size`.
    fn resize(&self, access: SessionAccess<'_, '_>, size: [f64; 3]) -> Result<()>;

    /// Sets this object's interaction mode (e.g. `OBJECT`, `EDIT`).
    fn set_mode(&self, access: SessionAccess<'_, '_>, mode: Object_mode) -> Result<()>;
    /// Sets the origin of this object via the `object.origin_set` operator.
    fn set_origin(
        &self,
        access: SessionAccess<'_, '_>,
        r#type: OriginType,
        center: OriginCenter,
    ) -> Result<()>;
    /// If an object is active and not already in Object mode, forces it back to Object mode.
    fn force_object_mode(access: SessionAccess<'_, '_>) -> Result<()>;

    /// Adds a modifier of the given type and returns the newly created modifier.
    fn add_modifier(
        &self,
        access: SessionAccess<'_, '_>,
        modifier_type: Modifier_type,
    ) -> Result<Modifier>;
    /// Adds a geometry-nodes (`NODES`) modifier driven by `tree` and returns it typed.
    fn add_geometry_nodes(
        &self,
        access: SessionAccess<'_, '_>,
        tree: &GeometryNodeTree,
    ) -> Result<NodesModifier>;
    /// Removes the given modifier from this object's modifier stack.
    fn remove_modifier(&self, access: SessionAccess<'_, '_>, modifier: &Modifier) -> Result<()>;
    /// Removes every modifier from this object's modifier stack.
    fn clear_modifiers(&self, access: SessionAccess<'_, '_>) -> Result<()>;

    /// The object's final evaluated mesh (modifiers + geometry-nodes applied) as an owned temporary.
    ///
    /// The returned [`EvaluatedMesh`] retains the evaluated object and Blender's `to_mesh` result
    /// privately. Read geometry through its session-gated [`MeshGeometryExt`](crate::MeshGeometryExt)
    /// methods and call [`EvaluatedMesh::close`] when finished. Obtain `depsgraph` from
    /// [`crate::bpy::evaluated_depsgraph_get`]. Returns [`BlError::ValueError`] if the evaluated
    /// object's data is not a mesh.
    fn evaluated_mesh(
        &self,
        access: SessionAccess<'_, '_>,
        depsgraph: &Depsgraph,
    ) -> Result<EvaluatedMesh>;

    /// Runs `f` with an opaque, owned evaluated-mesh temporary, then always frees it.
    ///
    /// The callback cannot access the generated [`Mesh`] or retain the wrapper beyond this call.
    /// Callback errors and cleanup errors are preserved structurally; a callback panic is resumed
    /// after cleanup has been attempted.
    ///
    /// ```compile_fail
    /// use blr::{BlResult, Depsgraph, EvaluatedMesh, Object, ObjectExt, SessionAccess};
    ///
    /// fn escape<'a>(
    ///     object: &'a Object,
    ///     access: SessionAccess<'_, '_>,
    ///     depsgraph: &'a Depsgraph,
    /// ) -> BlResult<&'a EvaluatedMesh> {
    ///     object.with_evaluated_mesh(access, depsgraph, false, |_access, evaluated| {
    ///         Ok(evaluated)
    ///     })
    /// }
    /// ```
    fn with_evaluated_mesh<R>(
        &self,
        access: SessionAccess<'_, '_>,
        depsgraph: &Depsgraph,
        preserve_all_data_layers: bool,
        f: impl FnOnce(SessionAccess<'_, '_>, &EvaluatedMesh) -> Result<R>,
    ) -> Result<R>;

    /// Parents this object to `parent`. With `keep_transform`, the child's world matrix is copied
    /// before the parent change and restored afterward.
    fn parent_to(
        &self,
        access: SessionAccess<'_, '_>,
        parent: &Object,
        keep_transform: bool,
    ) -> Result<()>;
    /// Clears this object's parent (sets `parent` to `None`).
    fn clear_parent(&self, access: SessionAccess<'_, '_>) -> Result<()>;

    /// Adds a constraint of the given type to this object and returns it.
    fn add_constraint(
        &self,
        access: SessionAccess<'_, '_>,
        constraint_type: Constraint_type,
    ) -> Result<Constraint>;
    /// Removes the given constraint from this object.
    fn remove_constraint(
        &self,
        access: SessionAccess<'_, '_>,
        constraint: &Constraint,
    ) -> Result<()>;
    /// Removes every constraint from this object.
    fn clear_constraints(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Creates a new, empty vertex group named `name` (`obj.vertex_groups.new(name=name)`).
    /// Always creates a new group (Blender appends `.001` on a duplicate name); use
    /// [`vertex_group`](Self::vertex_group) to fetch an existing one.
    fn add_vertex_group(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<VertexGroup>;

    /// Returns this object's vertex group named `name`, or `None` if there is none such.
    fn vertex_group(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
    ) -> Result<Option<VertexGroup>>;

    /// Removes `group` from this object (`obj.vertex_groups.remove(group)`).
    fn remove_vertex_group(&self, access: SessionAccess<'_, '_>, group: &VertexGroup)
        -> Result<()>;

    /// Removes all vertex groups from this object (`obj.vertex_groups.clear()`).
    fn clear_vertex_groups(&self, access: SessionAccess<'_, '_>) -> Result<()>;

    /// Adds a shape key named `name` (`obj.shape_key_add`). With `from_mix = false` the key copies
    /// the base mesh; the first key added is the reference ("Basis"). Returns the new key.
    fn add_shape_key(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        from_mix: bool,
    ) -> Result<ShapeKey>;

    /// Returns this object's shape key named `name`, or `None` if the mesh has no shape keys or
    /// none of that name. Expects a mesh object; on a data-less object (e.g. an empty) the
    /// missing `data.shape_keys` surfaces as an error rather than `None`.
    fn shape_key(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<Option<ShapeKey>>;

    /// Removes `key` from this object (`obj.shape_key_remove(key)`).
    fn remove_shape_key(&self, access: SessionAccess<'_, '_>, key: &ShapeKey) -> Result<()>;

    /// Removes all shape keys from this object (`obj.shape_key_clear()`).
    fn clear_shape_keys(&self, access: SessionAccess<'_, '_>) -> Result<()>;

    /// Appends a material to this object's data, creating a new material slot.
    fn add_material(&self, access: SessionAccess<'_, '_>, material: &Material) -> Result<()>;

    /// Inserts a keyframe on the given RNA `data_path` (e.g. `"location"`, `"rotation_euler"`,
    /// `"scale"`) at `frame` (or the current frame when `None`). Returns whether a keyframe was
    /// inserted.
    fn insert_keyframe(
        &self,
        access: SessionAccess<'_, '_>,
        data_path: &str,
        frame: Option<i32>,
    ) -> Result<bool>;
    /// Deletes the keyframe on the given RNA `data_path` at `frame` (or the current frame when
    /// `None`). Returns whether a keyframe was deleted.
    fn delete_keyframe(
        &self,
        access: SessionAccess<'_, '_>,
        data_path: &str,
        frame: Option<i32>,
    ) -> Result<bool>;
    /// Keyframes the full transform (`location`, `rotation_euler`, `scale`) at `frame` (or the
    /// current frame when `None`) and reports each Blender insertion result. Calls are sequential:
    /// an exception returns `Err`, but an earlier channel may already have been inserted.
    fn keyframe_transform(
        &self,
        access: SessionAccess<'_, '_>,
        frame: Option<i32>,
    ) -> Result<KeyframeTransformOutcome>;

    /// Returns this object's [`Camera`] data-block, erroring if the object is not a camera.
    fn camera_data(&self, access: SessionAccess<'_, '_>) -> Result<Camera>;
    /// Returns this object's [`Light`] data-block, erroring if the object is not a light.
    fn light_data(&self, access: SessionAccess<'_, '_>) -> Result<Light>;

    /// Creates an Empty that instances `collection` (a collection instance — the collection's
    /// contents rendered at `location` as one linked duplicate), linked into the active scene
    /// collection. Sets `instance_type = "COLLECTION"` and `instance_collection = collection`.
    fn new_collection_instance(
        access: SessionAccess<'_, '_>,
        collection: &Collection,
        location: [f64; 3],
    ) -> Result<Self>;

    /// Creates an empty armature object (`bpy.data.armatures.new` + `objects.new`, scene-linked)
    /// at `location` with XYZ Euler `rotation`. Add bones with [`add_bones`](Self::add_bones).
    fn new_armature(
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Self>;

    /// Builds this armature's bones in one Edit-Mode session. Names, finite coordinates, lengths,
    /// collisions, and the complete parent graph are validated before entering Edit Mode, so a
    /// validation error leaves the armature untouched. Blender writes are still not transactional:
    /// an unexpected runtime failure returns [`BlError::PartialMutation`] with the number of
    /// completed mutation steps, and mode-exit failures are preserved separately.
    fn add_bones(&self, access: SessionAccess<'_, '_>, bones: &[BoneSpec]) -> Result<()>;

    /// This armature's rest bones (`object.data.bones`).
    fn bones(&self, access: SessionAccess<'_, '_>) -> Result<Vec<Bone>>;

    /// A rest bone by name, or `None` if there is none such (`object.data.bones.get`).
    fn bone(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<Option<Bone>>;

    /// The `bone`'s parent bone, or `None` if it is a root bone (`bone.parent`, `None`-safe —
    /// unlike the generated `BoneMethods::parent`, which errors on a root).
    fn bone_parent(&self, access: SessionAccess<'_, '_>, bone: &Bone) -> Result<Option<Bone>>;

    /// This object's pose bone named `name`, or `None` if there is none such
    /// (`object.pose.bones.get`). Pose bones carry the pose transform; the rest bones are `bone`.
    /// Expects an armature object; on a non-armature the missing `pose` surfaces as an error.
    fn pose_bone(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<Option<PoseBone>>;

    /// This object's pose bones (`object.pose.bones`).
    fn pose_bones(&self, access: SessionAccess<'_, '_>) -> Result<Vec<PoseBone>>;

    /// This object's vertex groups as an owned `Vec` (`object.vertex_groups`).
    ///
    /// Named `vertex_group_list` (not `vertex_groups`) to avoid shadowing the generated
    /// `ObjectMethods::vertex_groups` accessor when both traits are in scope via the prelude.
    fn vertex_group_list(&self, access: SessionAccess<'_, '_>) -> Result<Vec<VertexGroup>>;

    /// This object's shape keys (`object.data.shape_keys.key_blocks`); empty if the mesh has none.
    fn shape_keys(&self, access: SessionAccess<'_, '_>) -> Result<Vec<ShapeKey>>;
}

/// Builds the `align`/`location`/`rotation`/`scale` keyword set shared by `object.*_add` ops.
fn transform_kwargs<'py>(
    py: Python<'py>,
    location: [f64; 3],
    rotation: [f64; 3],
) -> Result<Bound<'py, PyDict>> {
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "align"), Alignment::World)?;
    kwargs.set_item(intern!(py, "location"), location)?;
    kwargs.set_item(intern!(py, "rotation"), rotation)?;
    kwargs.set_item(intern!(py, "scale"), [1.0_f64, 1.0, 1.0])?;
    Ok(kwargs)
}

/// Evaluates `object` and owns the temporary mesh returned by the evaluated object's `to_mesh`.
fn make_evaluated_mesh(
    object: &Object,
    access: SessionAccess<'_, '_>,
    depsgraph: &Depsgraph,
    preserve_all_data_layers: bool,
) -> Result<EvaluatedMesh> {
    let py = access.raw_python();
    // `to_mesh` must be called on the evaluated object: calling it on the original object would
    // return the base mesh without modifiers or geometry-nodes output.
    let evaluated = object
        .evaluated_get(py, depsgraph)?
        .downcast::<Object>(py)?;
    // Blender 5.2 makes these arguments keyword-only, so use the dynamic call rather than the
    // generated positional method.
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

impl ObjectExt for Object {
    fn new_camera(
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Object> {
        let py = access.raw_python();
        Self::force_object_mode(access)?;
        let kwargs = transform_kwargs(py, location, rotation)?;
        kwargs.set_item(intern!(py, "enter_editmode"), false)?;
        bpy::ops_call(py, "object", "camera_add", &kwargs)?;
        active_object_required(py)
    }

    fn new_empty(
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Object> {
        let py = access.raw_python();
        Self::force_object_mode(access)?;
        let kwargs = transform_kwargs(py, location, rotation)?;
        kwargs.set_item(intern!(py, "type"), "PLAIN_AXES")?;
        kwargs.set_item(intern!(py, "radius"), 1.0_f64)?;
        bpy::ops_call(py, "object", "empty_add", &kwargs)?;
        active_object_required(py)
    }

    fn new_light(
        access: SessionAccess<'_, '_>,
        r#type: Light_type,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Object> {
        let py = access.raw_python();
        Self::force_object_mode(access)?;
        let kwargs = transform_kwargs(py, location, rotation)?;
        kwargs.set_item(intern!(py, "type"), r#type.as_py_name())?;
        kwargs.set_item(intern!(py, "radius"), 1.0_f64)?;
        bpy::ops_call(py, "object", "light_add", &kwargs)?;
        active_object_required(py)
    }

    fn new_mesh(
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Object> {
        let py = access.raw_python();
        Self::force_object_mode(access)?;
        let kwargs = transform_kwargs(py, location, rotation)?;
        kwargs.set_item(intern!(py, "type"), Object_type::Mesh.as_py_name())?;
        kwargs.set_item(intern!(py, "radius"), 1.0_f64)?;
        kwargs.set_item(intern!(py, "enter_editmode"), false)?;
        bpy::ops_call(py, "object", "add", &kwargs)?;
        active_object_required(py)
    }

    fn new_pointcloud(
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Object> {
        let py = access.raw_python();
        Self::force_object_mode(access)?;
        let kwargs = transform_kwargs(py, location, rotation)?;
        // `object.pointcloud_add` only registers when the experimental point-cloud preference is
        // enabled; `object.pointcloud_random_add` is the always-available operator in Blender 5.2
        // and takes the same align/location/rotation/scale arguments.
        bpy::ops_call(py, "object", "pointcloud_random_add", &kwargs)?;
        active_object_required(py)
    }

    fn new_text(
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Object> {
        let py = access.raw_python();
        Self::force_object_mode(access)?;
        let kwargs = transform_kwargs(py, location, rotation)?;
        kwargs.set_item(intern!(py, "radius"), 1.0_f64)?;
        kwargs.set_item(intern!(py, "enter_editmode"), false)?;
        bpy::ops_call(py, "object", "text_add", &kwargs)?;
        active_object_required(py)
    }

    fn new_volume(
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Object> {
        let py = access.raw_python();
        Self::force_object_mode(access)?;
        let kwargs = transform_kwargs(py, location, rotation)?;
        bpy::ops_call(py, "object", "volume_add", &kwargs)?;
        active_object_required(py)
    }

    fn from_name(access: SessionAccess<'_, '_>, name: &str) -> Result<Object> {
        let py = access.raw_python();
        bpy::data(py)?
            .objects(py)?
            .get_by_key(py, name)?
            .ok_or_else(|| BlError::ValueError(format!("There is no object named '{name}'")))
    }

    fn try_from_active(access: SessionAccess<'_, '_>) -> Result<Option<Object>> {
        let py = access.raw_python();
        bpy::context_manifest::active_object(py)
    }

    fn set_active(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.raw_python();
        let view_layer = bpy::context::view_layer(py)?.ok_or_else(|| {
            BlError::ValueError("There is no view layer in the current context".to_string())
        })?;
        view_layer
            .objects(py)?
            .bind(py)
            .setattr(intern!(py, "active"), self.bind(py))?;
        Ok(())
    }

    fn delete(self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.raw_python();
        let objects = bpy::data(py)?.objects(py)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "do_unlink"), true)?;
        objects
            .bind(py)
            .call_method(intern!(py, "remove"), (self.bind(py),), Some(&kwargs))?;
        Ok(())
    }

    fn object_type(&self, access: SessionAccess<'_, '_>) -> Result<Object_type> {
        let py = access.raw_python();
        Ok(self.r#type(py)?)
    }

    fn translate(&self, access: SessionAccess<'_, '_>, translation: [f64; 3]) -> Result<()> {
        let py = access.raw_python();
        let location = math::vec3_from(self.location(py)?) + math::vec3_from(translation);
        self.set_location(py, &math::vec3_to(&location))?;
        Ok(())
    }

    fn rotate_euler(&self, access: SessionAccess<'_, '_>, rotation: [f64; 3]) -> Result<()> {
        let py = access.raw_python();
        // On QUATERNION or AXIS_ANGLE mode a `rotation_euler` write is silently ignored; switch to
        // Euler XYZ first so the write is honoured (mirrors `rotate_quaternion`). An object already
        // in an Euler mode keeps its order — `set_rotation_mode` converts the stored orientation.
        if matches!(
            self.rotation_mode(py)?,
            Object_rotation_mode::Quaternion | Object_rotation_mode::AxisAngle
        ) {
            self.set_rotation_mode(py, &Object_rotation_mode::Xyz)?;
        }
        let current = self.rotation_euler(py)?;
        let result = [
            current[0] + rotation[0],
            current[1] + rotation[1],
            current[2] + rotation[2],
        ];
        self.set_rotation_euler(py, &result)?;
        Ok(())
    }

    fn rotate_quaternion(
        &self,
        access: SessionAccess<'_, '_>,
        rotation: UnitQuaternion<f64>,
    ) -> Result<()> {
        let py = access.raw_python();
        // Switch to QUATERNION mode first so Blender actually honours the write; on the default
        // Euler XYZ mode the `rotation_quaternion` write is silently ignored.
        self.set_rotation_mode(py, &Object_rotation_mode::Quaternion)?;
        let current = math::quat_from_wxyz(self.rotation_quaternion(py)?);
        let result = current * rotation;
        self.set_rotation_quaternion(py, &math::quat_to_wxyz(&result))?;
        Ok(())
    }

    fn resize(&self, access: SessionAccess<'_, '_>, size: [f64; 3]) -> Result<()> {
        let py = access.raw_python();
        let scale = math::vec3_from(self.scale(py)?).component_mul(&math::vec3_from(size));
        self.set_scale(py, &math::vec3_to(&scale))?;
        Ok(())
    }

    fn set_mode(&self, access: SessionAccess<'_, '_>, mode: Object_mode) -> Result<()> {
        let py = access.raw_python();
        let receiver_id = rna_pointer(self.bind(py).as_any())?;
        let returning_to_object = matches!(mode, Object_mode::Object);
        let saved_context = saved_mode_context(py, receiver_id);
        let (view_layer, context_before) = isolate_receiver_selection(self, py)?;
        let operation = run_receiver_override_parts(self, access, |py| {
            let kwargs = PyDict::new(py);
            kwargs.set_item(intern!(py, "mode"), mode.as_py_name())?;
            kwargs.set_item(intern!(py, "toggle"), false)?;
            bpy::ops_call(py, "object", "mode_set", &kwargs).map(|_| ())
        });

        match operation {
            Err(error) => finish_with_cleanup(
                Err(error),
                restore_object_context(py, &view_layer, &context_before),
            ),
            Ok((Err(primary), override_cleanup)) => {
                let cleanup = finish_with_cleanup(
                    override_cleanup,
                    restore_object_context(py, &view_layer, &context_before),
                );
                finish_with_cleanup(Err(primary), cleanup)
            }
            Ok((Ok(()), override_cleanup)) if returning_to_object => {
                let restore_to = saved_context.as_ref().unwrap_or(&context_before);
                let context_cleanup = restore_object_context(py, &view_layer, restore_to);
                if context_cleanup.is_ok() && saved_context.is_some() {
                    clear_mode_context(receiver_id);
                }
                let cleanup = finish_with_cleanup(override_cleanup, context_cleanup);
                finish_with_cleanup(Ok(()), cleanup)
            }
            Ok((Ok(()), override_cleanup)) => {
                if saved_context.is_none() {
                    save_mode_context(receiver_id, context_before);
                }
                finish_with_cleanup(Ok(()), override_cleanup)
            }
        }
    }

    fn set_origin(
        &self,
        access: SessionAccess<'_, '_>,
        r#type: OriginType,
        center: OriginCenter,
    ) -> Result<()> {
        with_receiver_operator(self, access, |py| {
            let kwargs = PyDict::new(py);
            kwargs.set_item(intern!(py, "type"), r#type)?;
            kwargs.set_item(intern!(py, "center"), center)?;
            bpy::ops_call(py, "object", "origin_set", &kwargs).map(|_| ())
        })
    }

    fn force_object_mode(access: SessionAccess<'_, '_>) -> Result<()> {
        if let Some(object) = Self::try_from_active(access)? {
            object.set_mode(access, Object_mode::Object)?;
        }
        Ok(())
    }

    fn add_modifier(
        &self,
        access: SessionAccess<'_, '_>,
        modifier_type: Modifier_type,
    ) -> Result<Modifier> {
        let py = access.raw_python();
        let bound = self.bind(py);
        let overrides = single_object_override(py, bound.as_any())?;
        let mut guard = TempOverride::new(access, &overrides)?;
        let primary = (|| {
            let kwargs = PyDict::new(py);
            kwargs.set_item(intern!(py, "type"), modifier_type.as_py_name())?;
            bpy::ops_call(py, "object", "modifier_add", &kwargs)?;
            // `object.modifier_add` appends to the active object's stack; the new modifier is the last.
            self.modifiers(py)?.iter(py)?.pop().ok_or_else(|| {
                BlError::ValueError("modifier_add did not add a modifier".to_string())
            })
        })();
        finish_with_cleanup(primary, guard.close(access))
    }

    fn add_geometry_nodes(
        &self,
        access: SessionAccess<'_, '_>,
        tree: &GeometryNodeTree,
    ) -> Result<NodesModifier> {
        let py = access.raw_python();
        let modifier = self
            .add_modifier(access, Modifier_type::Nodes)?
            .as_nodes(access)?;
        let tree: &blr_sys::bpy::types::NodeTree = tree.as_ref();
        modifier.set_node_group(py, Some(tree.clone_ref(py)))?;
        Ok(modifier)
    }

    fn remove_modifier(&self, access: SessionAccess<'_, '_>, modifier: &Modifier) -> Result<()> {
        let py = access.raw_python();
        ensure_modifier_member(self, py, modifier)?;
        let bound = self.bind(py);
        let overrides = single_object_override(py, bound.as_any())?;
        let mut guard = TempOverride::new(access, &overrides)?;
        let primary = (|| {
            let kwargs = PyDict::new(py);
            kwargs.set_item(intern!(py, "modifier"), modifier.name(py)?)?;
            bpy::ops_call(py, "object", "modifier_remove", &kwargs).map(|_| ())
        })();
        finish_with_cleanup(primary, guard.close(access))
    }

    fn clear_modifiers(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.raw_python();
        let modifiers = self.modifiers(py)?.iter(py)?;
        let bound = self.bind(py);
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

    fn evaluated_mesh(
        &self,
        access: SessionAccess<'_, '_>,
        depsgraph: &Depsgraph,
    ) -> Result<EvaluatedMesh> {
        make_evaluated_mesh(self, access, depsgraph, false)
    }

    fn with_evaluated_mesh<R>(
        &self,
        access: SessionAccess<'_, '_>,
        depsgraph: &Depsgraph,
        preserve_all_data_layers: bool,
        f: impl FnOnce(SessionAccess<'_, '_>, &EvaluatedMesh) -> Result<R>,
    ) -> Result<R> {
        let mut evaluated = make_evaluated_mesh(self, access, depsgraph, preserve_all_data_layers)?;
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

    fn parent_to(
        &self,
        access: SessionAccess<'_, '_>,
        parent: &Object,
        keep_transform: bool,
    ) -> Result<()> {
        let py = access.raw_python();
        let child = self.bind(py);
        let world_before = if keep_transform {
            Some(
                child
                    .getattr(intern!(py, "matrix_world"))?
                    .call_method0(intern!(py, "copy"))?,
            )
        } else {
            None
        };
        child.setattr(intern!(py, "parent"), parent.bind(py))?;
        if let Some(world_before) = world_before {
            child.setattr(intern!(py, "matrix_world"), world_before)?;
        }
        Ok(())
    }

    fn clear_parent(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.raw_python();
        self.bind(py).setattr(intern!(py, "parent"), py.None())?;
        Ok(())
    }

    fn add_constraint(
        &self,
        access: SessionAccess<'_, '_>,
        constraint_type: Constraint_type,
    ) -> Result<Constraint> {
        let py = access.raw_python();
        // No `object.constraint_remove` operator exists, so constraints are managed entirely via
        // the `object.constraints` collection data-API (whose `new` returns the new constraint).
        let constraint = self
            .bind(py)
            .getattr(intern!(py, "constraints"))?
            .call_method1(intern!(py, "new"), (constraint_type.as_py_name(),))?;
        Ok(constraint.extract()?)
    }

    fn remove_constraint(
        &self,
        access: SessionAccess<'_, '_>,
        constraint: &Constraint,
    ) -> Result<()> {
        let py = access.raw_python();
        self.bind(py)
            .getattr(intern!(py, "constraints"))?
            .call_method1(intern!(py, "remove"), (constraint.bind(py),))?;
        Ok(())
    }

    fn clear_constraints(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.raw_python();
        self.bind(py)
            .getattr(intern!(py, "constraints"))?
            .call_method0(intern!(py, "clear"))?;
        Ok(())
    }

    fn add_vertex_group(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<VertexGroup> {
        let py = access.raw_python();
        // Bypass the generated `VertexGroupsMethods::new`: Blender 5.2 made `name` keyword-only
        // (`VertexGroups.new(name="Group")`), so the generated positional call raises `TypeError`.
        // `obj.vertex_groups` also no longer passes `isinstance(_, bpy.types.VertexGroups)` in
        // 5.2, so it can't be `extract`ed to the typed collection either — call `new` duck-typed
        // on the raw attribute instead.
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "name"), name)?;
        let group = self
            .bind(py)
            .getattr(intern!(py, "vertex_groups"))?
            .call_method(intern!(py, "new"), (), Some(&kwargs))?;
        Ok(group.extract()?)
    }

    fn vertex_group(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
    ) -> Result<Option<VertexGroup>> {
        let py = access.raw_python();
        get_opt(
            &self.bind(py).getattr(intern!(py, "vertex_groups"))?,
            py,
            name,
        )
    }

    fn remove_vertex_group(
        &self,
        access: SessionAccess<'_, '_>,
        group: &VertexGroup,
    ) -> Result<()> {
        let py = access.raw_python();
        self.bind(py)
            .getattr(intern!(py, "vertex_groups"))?
            .call_method1(intern!(py, "remove"), (group.bind(py),))?;
        Ok(())
    }

    fn clear_vertex_groups(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.raw_python();
        self.bind(py)
            .getattr(intern!(py, "vertex_groups"))?
            .call_method0(intern!(py, "clear"))?;
        Ok(())
    }

    fn add_shape_key(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        from_mix: bool,
    ) -> Result<ShapeKey> {
        let py = access.raw_python();
        // Bypass the generated `shape_key_add`: Blender 5.2 made both `name` and `from_mix`
        // keyword-only (`Object.shape_key_add(name="Key", from_mix=True)`), so the generated
        // positional call raises `TypeError`.
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "name"), name)?;
        kwargs.set_item(intern!(py, "from_mix"), from_mix)?;
        let key = self
            .bind(py)
            .call_method(intern!(py, "shape_key_add"), (), Some(&kwargs))?;
        Ok(key.extract()?)
    }

    fn shape_key(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<Option<ShapeKey>> {
        let py = access.raw_python();
        let shape_keys = self
            .bind(py)
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "shape_keys"))?;
        if shape_keys.is_none() {
            return Ok(None);
        }
        get_opt(&shape_keys.getattr(intern!(py, "key_blocks"))?, py, name)
    }

    fn remove_shape_key(&self, access: SessionAccess<'_, '_>, key: &ShapeKey) -> Result<()> {
        let py = access.raw_python();
        self.shape_key_remove(py, key)?;
        Ok(())
    }

    fn clear_shape_keys(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.raw_python();
        self.shape_key_clear(py)?;
        Ok(())
    }

    fn add_material(&self, access: SessionAccess<'_, '_>, material: &Material) -> Result<()> {
        let py = access.raw_python();
        // Append onto `object.data.materials` (the data-block's material collection) so a new
        // slot is created; `active_material` would only overwrite the active slot.
        self.bind(py)
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "materials"))?
            .call_method1(intern!(py, "append"), (material.bind(py),))?;
        Ok(())
    }

    fn insert_keyframe(
        &self,
        access: SessionAccess<'_, '_>,
        data_path: &str,
        frame: Option<i32>,
    ) -> Result<bool> {
        let py = access.raw_python();
        // `keyframe_insert` is a bpy_struct method (not emitted by the generated bindings) with an
        // optional `frame`, so call it dynamically with a keyword dict.
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "data_path"), data_path)?;
        if let Some(frame) = frame {
            kwargs.set_item(intern!(py, "frame"), frame)?;
        }
        let inserted =
            self.bind(py)
                .call_method(intern!(py, "keyframe_insert"), (), Some(&kwargs))?;
        Ok(inserted.extract()?)
    }

    fn delete_keyframe(
        &self,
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
        let deleted =
            self.bind(py)
                .call_method(intern!(py, "keyframe_delete"), (), Some(&kwargs))?;
        Ok(deleted.extract()?)
    }

    fn keyframe_transform(
        &self,
        access: SessionAccess<'_, '_>,
        frame: Option<i32>,
    ) -> Result<KeyframeTransformOutcome> {
        let location = self.insert_keyframe(access, "location", frame)?;
        let rotation_euler = self.insert_keyframe(access, "rotation_euler", frame)?;
        let scale = self.insert_keyframe(access, "scale", frame)?;
        Ok(KeyframeTransformOutcome {
            location,
            rotation_euler,
            scale,
        })
    }

    fn camera_data(&self, access: SessionAccess<'_, '_>) -> Result<Camera> {
        let py = access.raw_python();
        // `object.data` is the base `Option<ID>` (`None` for an Empty); the checked downcast
        // errors (TypeError) if this object is not a camera, rather than silently wrapping a
        // non-camera data-block.
        Ok(self
            .data(py)?
            .ok_or_else(|| {
                BlError::ValueError("Object has no data block, so it is not a camera".to_string())
            })?
            .downcast::<Camera>(py)?)
    }

    fn light_data(&self, access: SessionAccess<'_, '_>) -> Result<Light> {
        let py = access.raw_python();
        // Downcasts to the `Light` base, which every light subtype (point/sun/spot/area)
        // satisfies; subtype-specific properties need a further downcast to that subtype.
        Ok(self
            .data(py)?
            .ok_or_else(|| {
                BlError::ValueError("Object has no data block, so it is not a light".to_string())
            })?
            .downcast::<Light>(py)?)
    }

    fn new_collection_instance(
        access: SessionAccess<'_, '_>,
        collection: &Collection,
        location: [f64; 3],
    ) -> Result<Object> {
        let py = access.raw_python();
        // `data.objects.new(name, None)` creates an Empty (no object-data).
        let object: Object = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "objects"))?
            .call_method1(intern!(py, "new"), ("Collection Instance", py.None()))?
            .extract()?;
        let bound = object.bind(py);
        bound.setattr(intern!(py, "instance_type"), "COLLECTION")?;
        bound.setattr(intern!(py, "instance_collection"), collection.bind(py))?;
        bound.setattr(intern!(py, "location"), location)?;
        scene_master_collection(py)?
            .getattr(intern!(py, "objects"))?
            .call_method1(intern!(py, "link"), (bound,))?;
        Ok(object)
    }

    fn new_armature(
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Object> {
        let py = access.raw_python();
        let bpy_data = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?;
        let armature = bpy_data
            .getattr(intern!(py, "armatures"))?
            .call_method1(intern!(py, "new"), ("Armature",))?;
        let object: Object = bpy_data
            .getattr(intern!(py, "objects"))?
            .call_method1(intern!(py, "new"), ("Armature", &armature))?
            .extract()?;
        let bound = object.bind(py);
        bound.setattr(intern!(py, "location"), location)?;
        bound.setattr(intern!(py, "rotation_euler"), rotation)?;
        scene_master_collection(py)?
            .getattr(intern!(py, "objects"))?
            .call_method1(intern!(py, "link"), (bound,))?;
        Ok(object)
    }

    fn add_bones(&self, access: SessionAccess<'_, '_>, bones: &[BoneSpec]) -> Result<()> {
        let py = access.raw_python();
        let mut existing_names = HashSet::new();
        let existing = self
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

        self.set_mode(access, Object_mode::Edit)?;
        let result = build_bones(self, py, bones);
        // Always leave Edit Mode. `finish_with_cleanup` preserves both a partial-mutation error and
        // a mode-exit error when Blender reports both.
        let exited = self.set_mode(access, Object_mode::Object);
        finish_with_cleanup(result, exited)
    }

    fn bones(&self, access: SessionAccess<'_, '_>) -> Result<Vec<Bone>> {
        let py = access.raw_python();
        let bones = self
            .bind(py)
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "bones"))?;
        let mut out = Vec::new();
        for bone in bones.try_iter()? {
            out.push(bone?.extract::<Bone>()?);
        }
        Ok(out)
    }

    fn bone(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<Option<Bone>> {
        let py = access.raw_python();
        get_opt(
            &self
                .bind(py)
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "bones"))?,
            py,
            name,
        )
    }

    fn bone_parent(&self, access: SessionAccess<'_, '_>, bone: &Bone) -> Result<Option<Bone>> {
        let py = access.raw_python();
        let parent = bone.bind(py).getattr(intern!(py, "parent"))?;
        if parent.is_none() {
            Ok(None)
        } else {
            Ok(Some(parent.extract::<Bone>()?))
        }
    }

    fn pose_bone(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<Option<PoseBone>> {
        let py = access.raw_python();
        let bones = self
            .bind(py)
            .getattr(intern!(py, "pose"))?
            .getattr(intern!(py, "bones"))?;
        crate::utils::pyx::get_opt(&bones, py, name)
    }

    fn pose_bones(&self, access: SessionAccess<'_, '_>) -> Result<Vec<PoseBone>> {
        let py = access.raw_python();
        let bones = self
            .bind(py)
            .getattr(intern!(py, "pose"))?
            .getattr(intern!(py, "bones"))?;
        let mut out = Vec::new();
        for pose_bone in bones.try_iter()? {
            out.push(pose_bone?.extract::<PoseBone>()?);
        }
        Ok(out)
    }

    fn vertex_group_list(&self, access: SessionAccess<'_, '_>) -> Result<Vec<VertexGroup>> {
        let py = access.raw_python();
        let groups = self.bind(py).getattr(intern!(py, "vertex_groups"))?;
        let mut out = Vec::new();
        for group in groups.try_iter()? {
            out.push(group?.extract::<VertexGroup>()?);
        }
        Ok(out)
    }

    fn shape_keys(&self, access: SessionAccess<'_, '_>) -> Result<Vec<ShapeKey>> {
        let py = access.raw_python();
        let shape_keys = self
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
}

#[cfg(test)]
mod tests {
    use super::KeyframeTransformOutcome;

    #[test]
    fn keyframe_transform_outcome_preserves_false_channels() {
        let outcome = KeyframeTransformOutcome {
            location: true,
            rotation_euler: false,
            scale: true,
        };
        assert!(!outcome.all_inserted());
        assert!(outcome.location);
        assert!(!outcome.rotation_euler);
        assert!(outcome.scale);
    }
}
