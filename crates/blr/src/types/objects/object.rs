//! Ergonomics for the generated [`Object`] newtype.
//!
//! The per-subtype object newtypes and the `Object` -> subtype downcasts are provided by
//! `blr_sys` (generic `PyObjectBase::downcast::<T>()`). The hand layer keeps only the workflow
//! ergonomics that survive the migration, rebased onto `blr_sys` + the [`crate::math`] layer and
//! standardized on `f64`. Operator calls go through `bpy::ops_call` (keyword dict) because the
//! generated operators are all-positional/all-required.
use crate::types::armature::{is_zero_length, BoneSpec};
use crate::types::nodes::{GeometryNodeTree, NodesModifier};
use crate::types::objects::modifier::ModifierExt;
use crate::utils::pyx::{finish_with_cleanup, get_opt, scene_master_collection};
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
    PoseBone, ShapeKey, VertexGroup, ViewLayerMethods,
};
use blr_sys::PyObjectBase;
use blr_sys::PyTypeMarker;
use nalgebra::UnitQuaternion;
use pyo3::{intern, prelude::*, types::PyDict};

/// Returns the active object, erroring if there is none.
fn active_object_required(py: Python) -> Result<Object> {
    bpy::context_manifest::active_object(py)?
        .ok_or_else(|| BlError::ValueError("There is no active object".to_string()))
}

/// Builds `bones` on `object`'s armature data — assumes the object is already in Edit mode.
/// Two passes: create every bone (head/tail/roll), then wire parents by name (order-independent).
/// Returns [`BlError::ValueError`] if a spec's parent names no bone in the armature.
fn build_bones(object: &Object, py: Python, bones: &[BoneSpec]) -> Result<()> {
    let edit_bones = object
        .bind(py)
        .getattr(intern!(py, "data"))?
        .getattr(intern!(py, "edit_bones"))?;
    for spec in bones {
        let edit_bone = edit_bones.call_method1(intern!(py, "new"), (spec.name.as_str(),))?;
        edit_bone.setattr(intern!(py, "head"), spec.head)?;
        edit_bone.setattr(intern!(py, "tail"), spec.tail)?;
        edit_bone.setattr(intern!(py, "roll"), spec.roll)?;
    }
    for spec in bones {
        if let Some(parent_name) = &spec.parent {
            let parent_bone =
                edit_bones.call_method1(intern!(py, "get"), (parent_name.as_str(),))?;
            if parent_bone.is_none() {
                return Err(BlError::ValueError(format!(
                    "bone {:?} references unknown parent {:?}",
                    spec.name, parent_name
                )));
            }
            let child_bone = edit_bones.call_method1(intern!(py, "get"), (spec.name.as_str(),))?;
            child_bone.setattr(intern!(py, "parent"), &parent_bone)?;
        }
    }
    Ok(())
}

/// Ergonomic extension methods for the generated [`Object`] newtype.
///
/// Bring this trait into scope to call the constructors and transform helpers, e.g.
/// `use blr::types::ObjectExt;` then `Object::new_mesh(py, [0.0; 3], [0.0; 3])`.
pub trait ObjectExt: Sized {
    /// Creates a new camera object at the given world-space location and Euler rotation, leaving it active.
    fn new_camera(py: Python, location: [f64; 3], rotation: [f64; 3]) -> Result<Self>;
    /// Creates a new plain-axes empty object at the given world-space location and Euler rotation.
    fn new_empty(py: Python, location: [f64; 3], rotation: [f64; 3]) -> Result<Self>;
    /// Creates a new light object of the given [`Light_type`] at the given location and Euler rotation.
    fn new_light(
        py: Python,
        r#type: Light_type,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Self>;
    /// Creates a new empty mesh object at the given world-space location and Euler rotation.
    fn new_mesh(py: Python, location: [f64; 3], rotation: [f64; 3]) -> Result<Self>;
    /// Creates a new randomly-populated point-cloud object at the given world-space location and
    /// Euler rotation. Uses `object.pointcloud_random_add` (always available in Blender 5.2),
    /// which seeds the cloud with a small set of random points; the cloud is **not** empty.
    fn new_pointcloud(py: Python, location: [f64; 3], rotation: [f64; 3]) -> Result<Self>;
    /// Creates a new text object at the given world-space location and Euler rotation.
    fn new_text(py: Python, location: [f64; 3], rotation: [f64; 3]) -> Result<Self>;
    /// Creates a new volume object at the given world-space location and Euler rotation.
    fn new_volume(py: Python, location: [f64; 3], rotation: [f64; 3]) -> Result<Self>;

    /// Looks up an object by name in `bpy.data.objects`, erroring if no such object exists.
    fn from_name(py: Python, name: &str) -> Result<Object>;
    /// Returns the currently active object, or `None` if there is none.
    fn try_from_active(py: Python) -> Result<Option<Object>>;

    /// Makes this object the active object in the current view layer.
    fn set_active(&self, py: Python) -> Result<()>;
    /// Removes this object from `bpy.data.objects` with `do_unlink = true`.
    fn delete(self, py: Python) -> Result<()>;
    /// Returns this object's [`Object_type`] (MESH, CAMERA, LIGHT, …).
    fn object_type(&self, py: Python) -> Result<Object_type>;

    /// Adds `translation` to this object's `location`. For an unparented object (what every
    /// `new_*` constructor produces) this is a world-space delta; for a parented object `location`
    /// is expressed in the parent's frame, so the delta is applied there, not in world space.
    fn translate(&self, py: Python, translation: [f64; 3]) -> Result<()>;
    /// Adds an XYZ Euler rotation (radians) to this object's current rotation.
    fn rotate_euler(&self, py: Python, rotation: [f64; 3]) -> Result<()>;
    /// Composes `rotation` onto this object's current quaternion rotation.
    fn rotate_quaternion(&self, py: Python, rotation: UnitQuaternion<f64>) -> Result<()>;
    /// Component-multiplies this object's current scale by `size`.
    fn resize(&self, py: Python, size: [f64; 3]) -> Result<()>;

    /// Sets this object's interaction mode (e.g. `OBJECT`, `EDIT`).
    fn set_mode(&self, py: Python, mode: Object_mode) -> Result<()>;
    /// Sets the origin of this object via the `object.origin_set` operator.
    fn set_origin(&self, py: Python, r#type: OriginType, center: OriginCenter) -> Result<()>;
    /// If an object is active and not already in Object mode, forces it back to Object mode.
    fn force_object_mode(py: Python) -> Result<()>;

    /// Adds a modifier of the given type and returns the newly created modifier.
    fn add_modifier(&self, py: Python, modifier_type: Modifier_type) -> Result<Modifier>;
    /// Adds a geometry-nodes (`NODES`) modifier driven by `tree` and returns it typed.
    fn add_geometry_nodes(&self, py: Python, tree: &GeometryNodeTree) -> Result<NodesModifier>;
    /// Removes the given modifier from this object's modifier stack.
    fn remove_modifier(&self, py: Python, modifier: &Modifier) -> Result<()>;
    /// Removes every modifier from this object's modifier stack.
    fn clear_modifiers(&self, py: Python) -> Result<()>;

    /// The object's final evaluated mesh (modifiers + geometry-nodes applied), as a
    /// dependency-graph-owned VIEW. Read-only and valid only until the depsgraph next
    /// re-evaluates — do not modify or store it. Obtain `depsgraph` from
    /// [`crate::bpy::evaluated_depsgraph_get`]. Returns [`BlError::ValueError`] if the evaluated
    /// object's data is not a mesh.
    fn evaluated_mesh(&self, py: Python, depsgraph: &Depsgraph) -> Result<Mesh>;

    /// Runs `f` with an OWNED evaluated-mesh snapshot, then always frees it (`to_mesh` →
    /// `f` → `to_mesh_clear`, the clear running even if `f` errors — the closure's error takes
    /// precedence over a clear error). The owned copy survives re-evaluation within the closure
    /// and works for curve/text/geometry-nodes objects that evaluate to a mesh.
    fn with_evaluated_mesh<R>(
        &self,
        py: Python,
        depsgraph: &Depsgraph,
        preserve_all_data_layers: bool,
        f: impl FnOnce(Python, &Mesh) -> Result<R>,
    ) -> Result<R>;

    /// Parents this object to `parent`. With `keep_transform`, the object keeps its current world
    /// transform (Blender's `matrix_parent_inverse` is set to the parent's inverse world matrix).
    fn parent_to(&self, py: Python, parent: &Object, keep_transform: bool) -> Result<()>;
    /// Clears this object's parent (sets `parent` to `None`).
    fn clear_parent(&self, py: Python) -> Result<()>;

    /// Adds a constraint of the given type to this object and returns it.
    fn add_constraint(&self, py: Python, constraint_type: Constraint_type) -> Result<Constraint>;
    /// Removes the given constraint from this object.
    fn remove_constraint(&self, py: Python, constraint: &Constraint) -> Result<()>;
    /// Removes every constraint from this object.
    fn clear_constraints(&self, py: Python) -> Result<()>;
    /// Creates a new, empty vertex group named `name` (`obj.vertex_groups.new(name=name)`).
    /// Always creates a new group (Blender appends `.001` on a duplicate name); use
    /// [`vertex_group`](Self::vertex_group) to fetch an existing one.
    fn add_vertex_group(&self, py: Python, name: &str) -> Result<VertexGroup>;

    /// Returns this object's vertex group named `name`, or `None` if there is none such.
    fn vertex_group(&self, py: Python, name: &str) -> Result<Option<VertexGroup>>;

    /// Removes `group` from this object (`obj.vertex_groups.remove(group)`).
    fn remove_vertex_group(&self, py: Python, group: &VertexGroup) -> Result<()>;

    /// Removes all vertex groups from this object (`obj.vertex_groups.clear()`).
    fn clear_vertex_groups(&self, py: Python) -> Result<()>;

    /// Adds a shape key named `name` (`obj.shape_key_add`). With `from_mix = false` the key copies
    /// the base mesh; the first key added is the reference ("Basis"). Returns the new key.
    fn add_shape_key(&self, py: Python, name: &str, from_mix: bool) -> Result<ShapeKey>;

    /// Returns this object's shape key named `name`, or `None` if the mesh has no shape keys or
    /// none of that name. Expects a mesh object; on a data-less object (e.g. an empty) the
    /// missing `data.shape_keys` surfaces as an error rather than `None`.
    fn shape_key(&self, py: Python, name: &str) -> Result<Option<ShapeKey>>;

    /// Removes `key` from this object (`obj.shape_key_remove(key)`).
    fn remove_shape_key(&self, py: Python, key: &ShapeKey) -> Result<()>;

    /// Removes all shape keys from this object (`obj.shape_key_clear()`).
    fn clear_shape_keys(&self, py: Python) -> Result<()>;

    /// Appends a material to this object's data, creating a new material slot.
    fn add_material(&self, py: Python, material: &Material) -> Result<()>;

    /// Inserts a keyframe on the given RNA `data_path` (e.g. `"location"`, `"rotation_euler"`,
    /// `"scale"`) at `frame` (or the current frame when `None`). Returns whether a keyframe was
    /// inserted.
    fn insert_keyframe(&self, py: Python, data_path: &str, frame: Option<i32>) -> Result<bool>;
    /// Deletes the keyframe on the given RNA `data_path` at `frame` (or the current frame when
    /// `None`). Returns whether a keyframe was deleted.
    fn delete_keyframe(&self, py: Python, data_path: &str, frame: Option<i32>) -> Result<bool>;
    /// Keyframes the full transform (`location`, `rotation_euler`, `scale`) at `frame` (or the
    /// current frame when `None`); convenient for recording pose trajectories. Assumes the
    /// default Euler rotation mode.
    fn keyframe_transform(&self, py: Python, frame: Option<i32>) -> Result<()>;

    /// Returns this object's [`Camera`] data-block, erroring if the object is not a camera.
    fn camera_data(&self, py: Python) -> Result<Camera>;
    /// Returns this object's [`Light`] data-block, erroring if the object is not a light.
    fn light_data(&self, py: Python) -> Result<Light>;

    /// Creates an Empty that instances `collection` (a collection instance — the collection's
    /// contents rendered at `location` as one linked duplicate), linked into the active scene
    /// collection. Sets `instance_type = "COLLECTION"` and `instance_collection = collection`.
    fn new_collection_instance(
        py: Python,
        collection: &Collection,
        location: [f64; 3],
    ) -> Result<Self>;

    /// Creates an empty armature object (`bpy.data.armatures.new` + `objects.new`, scene-linked)
    /// at `location` with XYZ Euler `rotation`. Add bones with [`add_bones`](Self::add_bones).
    fn new_armature(py: Python, location: [f64; 3], rotation: [f64; 3]) -> Result<Self>;

    /// Builds this armature's bones from `bones` in a single edit-mode session (enter Edit, create
    /// and parent by name, always return to Object mode — committing to the rest bones). Returns
    /// [`BlError::ValueError`] if a spec's `parent` names no bone. Bones are created before parents
    /// are resolved, so any created before a parent error remain committed (the build is additive,
    /// not atomic).
    fn add_bones(&self, py: Python, bones: &[BoneSpec]) -> Result<()>;

    /// This armature's rest bones (`object.data.bones`).
    fn bones(&self, py: Python) -> Result<Vec<Bone>>;

    /// A rest bone by name, or `None` if there is none such (`object.data.bones.get`).
    fn bone(&self, py: Python, name: &str) -> Result<Option<Bone>>;

    /// The `bone`'s parent bone, or `None` if it is a root bone (`bone.parent`, `None`-safe —
    /// unlike the generated `BoneMethods::parent`, which errors on a root).
    fn bone_parent(&self, py: Python, bone: &Bone) -> Result<Option<Bone>>;

    /// This object's pose bone named `name`, or `None` if there is none such
    /// (`object.pose.bones.get`). Pose bones carry the pose transform; the rest bones are `bone`.
    /// Expects an armature object; on a non-armature the missing `pose` surfaces as an error.
    fn pose_bone(&self, py: Python, name: &str) -> Result<Option<PoseBone>>;

    /// This object's pose bones (`object.pose.bones`).
    fn pose_bones(&self, py: Python) -> Result<Vec<PoseBone>>;

    /// This object's vertex groups as an owned `Vec` (`object.vertex_groups`).
    ///
    /// Named `vertex_group_list` (not `vertex_groups`) to avoid shadowing the generated
    /// `ObjectMethods::vertex_groups` accessor when both traits are in scope via the prelude.
    fn vertex_group_list(&self, py: Python) -> Result<Vec<VertexGroup>>;

    /// This object's shape keys (`object.data.shape_keys.key_blocks`); empty if the mesh has none.
    fn shape_keys(&self, py: Python) -> Result<Vec<ShapeKey>>;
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

impl ObjectExt for Object {
    fn new_camera(py: Python, location: [f64; 3], rotation: [f64; 3]) -> Result<Object> {
        Self::force_object_mode(py)?;
        let kwargs = transform_kwargs(py, location, rotation)?;
        kwargs.set_item(intern!(py, "enter_editmode"), false)?;
        bpy::ops_call(py, "object", "camera_add", &kwargs)?;
        active_object_required(py)
    }

    fn new_empty(py: Python, location: [f64; 3], rotation: [f64; 3]) -> Result<Object> {
        Self::force_object_mode(py)?;
        let kwargs = transform_kwargs(py, location, rotation)?;
        kwargs.set_item(intern!(py, "type"), "PLAIN_AXES")?;
        kwargs.set_item(intern!(py, "radius"), 1.0_f64)?;
        bpy::ops_call(py, "object", "empty_add", &kwargs)?;
        active_object_required(py)
    }

    fn new_light(
        py: Python,
        r#type: Light_type,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Object> {
        Self::force_object_mode(py)?;
        let kwargs = transform_kwargs(py, location, rotation)?;
        kwargs.set_item(intern!(py, "type"), r#type.as_py_name())?;
        kwargs.set_item(intern!(py, "radius"), 1.0_f64)?;
        bpy::ops_call(py, "object", "light_add", &kwargs)?;
        active_object_required(py)
    }

    fn new_mesh(py: Python, location: [f64; 3], rotation: [f64; 3]) -> Result<Object> {
        Self::force_object_mode(py)?;
        let kwargs = transform_kwargs(py, location, rotation)?;
        kwargs.set_item(intern!(py, "type"), Object_type::Mesh.as_py_name())?;
        kwargs.set_item(intern!(py, "radius"), 1.0_f64)?;
        kwargs.set_item(intern!(py, "enter_editmode"), false)?;
        bpy::ops_call(py, "object", "add", &kwargs)?;
        active_object_required(py)
    }

    fn new_pointcloud(py: Python, location: [f64; 3], rotation: [f64; 3]) -> Result<Object> {
        Self::force_object_mode(py)?;
        let kwargs = transform_kwargs(py, location, rotation)?;
        // `object.pointcloud_add` only registers when the experimental point-cloud preference is
        // enabled; `object.pointcloud_random_add` is the always-available operator in Blender 5.2
        // and takes the same align/location/rotation/scale arguments.
        bpy::ops_call(py, "object", "pointcloud_random_add", &kwargs)?;
        active_object_required(py)
    }

    fn new_text(py: Python, location: [f64; 3], rotation: [f64; 3]) -> Result<Object> {
        Self::force_object_mode(py)?;
        let kwargs = transform_kwargs(py, location, rotation)?;
        kwargs.set_item(intern!(py, "radius"), 1.0_f64)?;
        kwargs.set_item(intern!(py, "enter_editmode"), false)?;
        bpy::ops_call(py, "object", "text_add", &kwargs)?;
        active_object_required(py)
    }

    fn new_volume(py: Python, location: [f64; 3], rotation: [f64; 3]) -> Result<Object> {
        Self::force_object_mode(py)?;
        let kwargs = transform_kwargs(py, location, rotation)?;
        bpy::ops_call(py, "object", "volume_add", &kwargs)?;
        active_object_required(py)
    }

    fn from_name(py: Python, name: &str) -> Result<Object> {
        bpy::data(py)?
            .objects(py)?
            .get_by_key(py, name)?
            .ok_or_else(|| BlError::ValueError(format!("There is no object named '{name}'")))
    }

    fn try_from_active(py: Python) -> Result<Option<Object>> {
        bpy::context_manifest::active_object(py)
    }

    fn set_active(&self, py: Python) -> Result<()> {
        let view_layer = bpy::context::view_layer(py)?.ok_or_else(|| {
            BlError::ValueError("There is no view layer in the current context".to_string())
        })?;
        view_layer
            .objects(py)?
            .bind(py)
            .setattr(intern!(py, "active"), self.bind(py))?;
        Ok(())
    }

    fn delete(self, py: Python) -> Result<()> {
        let objects = bpy::data(py)?.objects(py)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "do_unlink"), true)?;
        objects
            .bind(py)
            .call_method(intern!(py, "remove"), (self.bind(py),), Some(&kwargs))?;
        Ok(())
    }

    fn object_type(&self, py: Python) -> Result<Object_type> {
        Ok(self.r#type(py)?)
    }

    fn translate(&self, py: Python, translation: [f64; 3]) -> Result<()> {
        let location = math::vec3_from(self.location(py)?) + math::vec3_from(translation);
        self.set_location(py, &math::vec3_to(&location))?;
        Ok(())
    }

    fn rotate_euler(&self, py: Python, rotation: [f64; 3]) -> Result<()> {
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

    fn rotate_quaternion(&self, py: Python, rotation: UnitQuaternion<f64>) -> Result<()> {
        // Switch to QUATERNION mode first so Blender actually honours the write; on the default
        // Euler XYZ mode the `rotation_quaternion` write is silently ignored.
        self.set_rotation_mode(py, &Object_rotation_mode::Quaternion)?;
        let current = math::quat_from_wxyz(self.rotation_quaternion(py)?);
        let result = current * rotation;
        self.set_rotation_quaternion(py, &math::quat_to_wxyz(&result))?;
        Ok(())
    }

    fn resize(&self, py: Python, size: [f64; 3]) -> Result<()> {
        let scale = math::vec3_from(self.scale(py)?).component_mul(&math::vec3_from(size));
        self.set_scale(py, &math::vec3_to(&scale))?;
        Ok(())
    }

    fn set_mode(&self, py: Python, mode: Object_mode) -> Result<()> {
        self.set_active(py)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "mode"), mode.as_py_name())?;
        kwargs.set_item(intern!(py, "toggle"), false)?;
        bpy::ops_call(py, "object", "mode_set", &kwargs)?;
        Ok(())
    }

    fn set_origin(&self, py: Python, r#type: OriginType, center: OriginCenter) -> Result<()> {
        self.set_active(py)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "type"), r#type)?;
        kwargs.set_item(intern!(py, "center"), center)?;
        bpy::ops_call(py, "object", "origin_set", &kwargs)?;
        Ok(())
    }

    fn force_object_mode(py: Python) -> Result<()> {
        if let Some(object) = Self::try_from_active(py)? {
            object.set_mode(py, Object_mode::Object)?;
        }
        Ok(())
    }

    fn add_modifier(&self, py: Python, modifier_type: Modifier_type) -> Result<Modifier> {
        self.set_active(py)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "type"), modifier_type.as_py_name())?;
        bpy::ops_call(py, "object", "modifier_add", &kwargs)?;
        // `object.modifier_add` appends to the active object's stack; the new modifier is the last.
        self.modifiers(py)?
            .iter(py)?
            .pop()
            .ok_or_else(|| BlError::ValueError("modifier_add did not add a modifier".to_string()))
    }

    fn add_geometry_nodes(&self, py: Python, tree: &GeometryNodeTree) -> Result<NodesModifier> {
        let modifier = self.add_modifier(py, Modifier_type::Nodes)?.as_nodes(py)?;
        let tree: &blr_sys::bpy::types::NodeTree = tree.as_ref();
        modifier.set_node_group(py, Some(tree.clone_ref(py)))?;
        Ok(modifier)
    }

    fn remove_modifier(&self, py: Python, modifier: &Modifier) -> Result<()> {
        self.set_active(py)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "modifier"), modifier.name(py)?)?;
        bpy::ops_call(py, "object", "modifier_remove", &kwargs)?;
        Ok(())
    }

    fn clear_modifiers(&self, py: Python) -> Result<()> {
        self.set_active(py)?;
        for modifier in self.modifiers(py)?.iter(py)? {
            let kwargs = PyDict::new(py);
            kwargs.set_item(intern!(py, "modifier"), modifier.name(py)?)?;
            bpy::ops_call(py, "object", "modifier_remove", &kwargs)?;
        }
        Ok(())
    }

    fn evaluated_mesh(&self, py: Python, depsgraph: &Depsgraph) -> Result<Mesh> {
        let evaluated = self.evaluated_get(py, depsgraph)?.downcast::<Object>(py)?;
        evaluated
            .bind(py)
            .getattr(intern!(py, "data"))?
            .extract::<Mesh>()
            .map_err(|_| BlError::ValueError("evaluated object data is not a mesh".to_string()))
    }

    fn with_evaluated_mesh<R>(
        &self,
        py: Python,
        depsgraph: &Depsgraph,
        preserve_all_data_layers: bool,
        f: impl FnOnce(Python, &Mesh) -> Result<R>,
    ) -> Result<R> {
        // `to_mesh` must be called on the *evaluated* object: on the original object it returns a
        // copy of the base (un-evaluated) mesh, so modifiers / geometry-nodes would be missing.
        // The temporary mesh is owned by whichever object created it, so `to_mesh_clear` is called
        // on that same evaluated object.
        let evaluated = self.evaluated_get(py, depsgraph)?.downcast::<Object>(py)?;
        // Bypass the generated `to_mesh`: Blender 5.2 made both `preserve_all_data_layers` and
        // `depsgraph` keyword-only, so the generated positional call raises `TypeError`.
        let kwargs = PyDict::new(py);
        kwargs.set_item(
            intern!(py, "preserve_all_data_layers"),
            preserve_all_data_layers,
        )?;
        kwargs.set_item(intern!(py, "depsgraph"), depsgraph.bind(py))?;
        let mesh: Mesh = evaluated
            .bind(py)
            .call_method(intern!(py, "to_mesh"), (), Some(&kwargs))?
            .extract()?;
        let out = f(py, &mesh);
        // Always free the temporary mesh; a closure error outranks a clear error.
        let cleared = evaluated.to_mesh_clear(py).map(|_| ()).map_err(Into::into);
        finish_with_cleanup(out, cleared)
    }

    fn parent_to(&self, py: Python, parent: &Object, keep_transform: bool) -> Result<()> {
        let child = self.bind(py);
        child.setattr(intern!(py, "parent"), parent.bind(py))?;
        if keep_transform {
            // Keep the world transform: matrix_parent_inverse = parent.matrix_world.inverted().
            let inverse = parent
                .bind(py)
                .getattr(intern!(py, "matrix_world"))?
                .call_method0(intern!(py, "inverted"))?;
            child.setattr(intern!(py, "matrix_parent_inverse"), inverse)?;
        }
        Ok(())
    }

    fn clear_parent(&self, py: Python) -> Result<()> {
        self.bind(py).setattr(intern!(py, "parent"), py.None())?;
        Ok(())
    }

    fn add_constraint(&self, py: Python, constraint_type: Constraint_type) -> Result<Constraint> {
        // No `object.constraint_remove` operator exists, so constraints are managed entirely via
        // the `object.constraints` collection data-API (whose `new` returns the new constraint).
        let constraint = self
            .bind(py)
            .getattr(intern!(py, "constraints"))?
            .call_method1(intern!(py, "new"), (constraint_type.as_py_name(),))?;
        Ok(constraint.extract()?)
    }

    fn remove_constraint(&self, py: Python, constraint: &Constraint) -> Result<()> {
        self.bind(py)
            .getattr(intern!(py, "constraints"))?
            .call_method1(intern!(py, "remove"), (constraint.bind(py),))?;
        Ok(())
    }

    fn clear_constraints(&self, py: Python) -> Result<()> {
        self.bind(py)
            .getattr(intern!(py, "constraints"))?
            .call_method0(intern!(py, "clear"))?;
        Ok(())
    }

    fn add_vertex_group(&self, py: Python, name: &str) -> Result<VertexGroup> {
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

    fn vertex_group(&self, py: Python, name: &str) -> Result<Option<VertexGroup>> {
        get_opt(
            &self.bind(py).getattr(intern!(py, "vertex_groups"))?,
            py,
            name,
        )
    }

    fn remove_vertex_group(&self, py: Python, group: &VertexGroup) -> Result<()> {
        self.bind(py)
            .getattr(intern!(py, "vertex_groups"))?
            .call_method1(intern!(py, "remove"), (group.bind(py),))?;
        Ok(())
    }

    fn clear_vertex_groups(&self, py: Python) -> Result<()> {
        self.bind(py)
            .getattr(intern!(py, "vertex_groups"))?
            .call_method0(intern!(py, "clear"))?;
        Ok(())
    }

    fn add_shape_key(&self, py: Python, name: &str, from_mix: bool) -> Result<ShapeKey> {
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

    fn shape_key(&self, py: Python, name: &str) -> Result<Option<ShapeKey>> {
        let shape_keys = self
            .bind(py)
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "shape_keys"))?;
        if shape_keys.is_none() {
            return Ok(None);
        }
        get_opt(&shape_keys.getattr(intern!(py, "key_blocks"))?, py, name)
    }

    fn remove_shape_key(&self, py: Python, key: &ShapeKey) -> Result<()> {
        self.shape_key_remove(py, key)?;
        Ok(())
    }

    fn clear_shape_keys(&self, py: Python) -> Result<()> {
        self.shape_key_clear(py)?;
        Ok(())
    }

    fn add_material(&self, py: Python, material: &Material) -> Result<()> {
        // Append onto `object.data.materials` (the data-block's material collection) so a new
        // slot is created; `active_material` would only overwrite the active slot.
        self.bind(py)
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "materials"))?
            .call_method1(intern!(py, "append"), (material.bind(py),))?;
        Ok(())
    }

    fn insert_keyframe(&self, py: Python, data_path: &str, frame: Option<i32>) -> Result<bool> {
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

    fn delete_keyframe(&self, py: Python, data_path: &str, frame: Option<i32>) -> Result<bool> {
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

    fn keyframe_transform(&self, py: Python, frame: Option<i32>) -> Result<()> {
        for data_path in ["location", "rotation_euler", "scale"] {
            self.insert_keyframe(py, data_path, frame)?;
        }
        Ok(())
    }

    fn camera_data(&self, py: Python) -> Result<Camera> {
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

    fn light_data(&self, py: Python) -> Result<Light> {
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
        py: Python,
        collection: &Collection,
        location: [f64; 3],
    ) -> Result<Object> {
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

    fn new_armature(py: Python, location: [f64; 3], rotation: [f64; 3]) -> Result<Object> {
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

    fn add_bones(&self, py: Python, bones: &[BoneSpec]) -> Result<()> {
        // Validate ALL specs before touching the armature so a bad spec leaves it untouched.
        for spec in bones {
            if is_zero_length(spec) {
                return Err(BlError::ValueError(format!(
                    "bone {:?} has zero length (head == tail); Blender would silently delete it",
                    spec.name
                )));
            }
        }
        // `set_mode` makes the object active first, so no explicit `set_active` is needed.
        self.set_mode(py, Object_mode::Edit)?;
        let result = build_bones(self, py, bones);
        // Always return to Object mode (committing the edit bones); the build error wins.
        let exited = self.set_mode(py, Object_mode::Object);
        finish_with_cleanup(result, exited)
    }

    fn bones(&self, py: Python) -> Result<Vec<Bone>> {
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

    fn bone(&self, py: Python, name: &str) -> Result<Option<Bone>> {
        get_opt(
            &self
                .bind(py)
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "bones"))?,
            py,
            name,
        )
    }

    fn bone_parent(&self, py: Python, bone: &Bone) -> Result<Option<Bone>> {
        let parent = bone.bind(py).getattr(intern!(py, "parent"))?;
        if parent.is_none() {
            Ok(None)
        } else {
            Ok(Some(parent.extract::<Bone>()?))
        }
    }

    fn pose_bone(&self, py: Python, name: &str) -> Result<Option<PoseBone>> {
        let bones = self
            .bind(py)
            .getattr(intern!(py, "pose"))?
            .getattr(intern!(py, "bones"))?;
        crate::utils::pyx::get_opt(&bones, py, name)
    }

    fn pose_bones(&self, py: Python) -> Result<Vec<PoseBone>> {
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

    fn vertex_group_list(&self, py: Python) -> Result<Vec<VertexGroup>> {
        let groups = self.bind(py).getattr(intern!(py, "vertex_groups"))?;
        let mut out = Vec::new();
        for group in groups.try_iter()? {
            out.push(group?.extract::<VertexGroup>()?);
        }
        Ok(out)
    }

    fn shape_keys(&self, py: Python) -> Result<Vec<ShapeKey>> {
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
