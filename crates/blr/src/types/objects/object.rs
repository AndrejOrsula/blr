//! Ergonomics for the generated [`Object`] newtype.
//!
//! The per-subtype object newtypes and the `Object` -> subtype downcasts are provided by
//! `blr_sys` (generic `PyObjectBase::downcast::<T>()`). The hand layer keeps only the workflow
//! ergonomics that survive the migration, rebased onto `blr_sys` + the [`crate::math`] layer and
//! standardized on `f64`. Operators are omitted from the reduced generated surface, so calls go
//! through `bpy::ops_call` with keyword dictionaries.
mod animation;
mod armature_ops;
mod context;
/// `BLR-PERF-04` measurement seam; compiled only under `--cfg blr_perf_probe`.
#[cfg(blr_perf_probe)]
#[doc(hidden)]
pub use context::perf_probe as context_perf_probe;
mod data;
mod lifecycle;
mod modifiers;
mod snapshot;
mod transform;

use crate::runtime::SessionAccess;
use crate::types::armature::BoneSpec;
use crate::types::nodes::{GeometryNodeTree, NodesModifier};
use crate::types::objects::mesh_geometry::{
    EvaluatedMesh, MeshCoordinateSpace, MeshSnapshot, MeshSnapshotOptions,
};
use crate::{
    enums::{OriginCenter, OriginType},
    result::Result,
};
use blr_sys::bpy::types::{
    Bone, Camera, Collection, Constraint, Constraint_type, Depsgraph, Light, Light_type, Material,
    Modifier, Modifier_type, Object, Object_mode, Object_rotation_mode, Object_type, PoseBone,
    ShapeKey, VertexGroup,
};
use nalgebra::UnitQuaternion;

/// Clears all document-owned object caches during a document transition.
///
/// Safe collection membership changes use [`clear_mode_contexts_only`] or the identity-based
/// invalidation helper below for mode state; evaluated-mesh invalidation is a separate graph-wide
/// operation after a mutation dispatch.
pub(crate) fn clear_mode_contexts() {
    context::clear_mode_contexts();
    crate::types::objects::mesh_geometry::clear_document_cache();
}

/// Clears only receiver-mode snapshots, preserving evaluated-mesh reservations.
pub(crate) fn clear_mode_contexts_only() {
    context::clear_mode_contexts();
}

/// Invalidates mode snapshots by an identity captured before an object mutation dispatch. This
/// avoids touching a Python wrapper again when Blender has already removed or invalidated it.
pub(crate) fn invalidate_mode_context_identity(document_epoch: u64, session_uid: i64) {
    context::clear_mode_context_for_object(context::ObjectToken {
        document_epoch,
        session_uid,
    });
}

/// Per-channel result of [`ObjectExt::keyframe_transform`]'s location, Euler-rotation, and scale
/// writes.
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
    /// Returns `true` only when Blender reported insertion for all three Euler-transform channels.
    #[must_use]
    pub const fn all_inserted(self) -> bool {
        self.location && self.rotation_euler && self.scale
    }
}

/// Per-channel insertion results for the object's observed active rotation mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModeAwareKeyframeTransformOutcome {
    /// Rotation mode read before any insertion; the method does not change or key this mode.
    pub rotation_mode: Object_rotation_mode,
    /// Whether Blender inserted the location keyframe.
    pub location: bool,
    /// Whether Blender inserted the rotation keyframe on the path selected by `rotation_mode`.
    pub rotation: bool,
    /// Whether Blender inserted the scale keyframe.
    pub scale: bool,
}

/// Selects original mesh data or modifier-evaluated geometry for an owned snapshot.
#[derive(Clone, Copy, Debug)]
pub enum MeshSnapshotSource<'a> {
    /// Read the object's original mesh data. World coordinates use the current view layer's
    /// evaluated object transform, including constraints, after synchronization.
    Original,
    /// Update this dependency graph, then copy a scoped evaluated-mesh temporary.
    Evaluated(&'a Depsgraph),
}

impl ModeAwareKeyframeTransformOutcome {
    /// Returns `true` when Blender reported insertion for all three transform channels.
    #[must_use]
    pub const fn all_inserted(self) -> bool {
        self.location && self.rotation && self.scale
    }
}

/// Ergonomic extension methods for the generated [`Object`] newtype.
///
/// Bring this trait into scope to call the constructors and transform helpers, e.g.
/// `use blr::types::ObjectExt;` then `Object::new_mesh(access, [0.0; 3], [0.0; 3])`. Operator-backed
/// object constructors validate finite, Blender-range location and rotation components before
/// changing interaction mode or dispatching the creation operator; invalid transforms return
/// [`crate::BlError::ValueError`] without changing Blender context or creating data.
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

    /// Makes this object the active object in the current view layer. The setter is read back by
    /// RNA identity; a dispatch or readback failure is [`crate::BlError::PartialMutation`] once
    /// the active-object write has been attempted. A different receiver is rejected while
    /// another receiver owns a deferred non-Object context.
    fn set_active(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Removes this object from `bpy.data.objects` with `do_unlink = true`. Membership and removal
    /// are checked by RNA identity; a dispatch/readback failure is [`crate::BlError::PartialMutation`].
    /// The object's referenced mode snapshots and all evaluated-mesh reservations are invalidated
    /// after dispatch because dependency-graph descendants may have changed. Raw Python removal
    /// remains an escape tier and cannot update those safe caches.
    fn delete(self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Returns this object's [`Object_type`] (MESH, CAMERA, LIGHT, …).
    fn object_type(&self, access: SessionAccess<'_, '_>) -> Result<Object_type>;

    /// Adds `translation` to this object's `location`. For an unparented object (what every
    /// `new_*` constructor produces) this is a world-space delta; for a parented object `location`
    /// is expressed in the parent's frame, so the delta is applied there, not in world space.
    fn translate(&self, access: SessionAccess<'_, '_>, translation: [f64; 3]) -> Result<()>;
    /// Converts the current rotation to XYZ Euler mode, then adds `rotation` component-wise in
    /// radians. This is not quaternion composition; use [`Self::rotate_quaternion`] for that.
    fn rotate_euler(&self, access: SessionAccess<'_, '_>, rotation: [f64; 3]) -> Result<()>;
    /// Composes `rotation` onto this object's current quaternion rotation as `current * rotation`,
    /// applying the increment in the object's local frame.
    fn rotate_quaternion(
        &self,
        access: SessionAccess<'_, '_>,
        rotation: UnitQuaternion<f64>,
    ) -> Result<()>;
    /// Component-multiplies this object's current scale by `size`.
    fn resize(&self, access: SessionAccess<'_, '_>, size: [f64; 3]) -> Result<()>;

    /// Sets this object's interaction mode (e.g. `OBJECT`, `EDIT`) after resolving it in the
    /// current view layer. Selection and active-object state are restored by exact session-UID;
    /// an operator/readback disagreement or cleanup failure is reported as
    /// [`crate::BlError::PartialMutation`]. A second receiver is rejected while another receiver
    /// has a deferred non-Object context. Once `object.mode_set` is dispatched, including when
    /// Blender reports an error without changing the mode, outstanding
    /// evaluated-mesh reservations are invalidated because the dependency-graph resync does not
    /// promise evaluated-pointer stability.
    fn set_mode(&self, access: SessionAccess<'_, '_>, mode: Object_mode) -> Result<()>;
    /// Sets the origin of this object via the `object.origin_set` operator. Operator failure is
    /// conservatively reported as [`crate::BlError::PartialMutation`]; a successful operator
    /// followed by override/context cleanup failure is reported the same way. A second receiver
    /// is rejected while another receiver owns a deferred non-Object context.
    fn set_origin(
        &self,
        access: SessionAccess<'_, '_>,
        r#type: OriginType,
        center: OriginCenter,
    ) -> Result<()>;
    /// If an object is active and not already in Object mode, forces it back to Object mode.
    fn force_object_mode(access: SessionAccess<'_, '_>) -> Result<()>;

    /// Adds a modifier of the given type and returns the newly created modifier. A dispatched
    /// stack mutation invalidates outstanding evaluated-mesh reservations.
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
    /// Removes the given modifier from this object's modifier stack. A dispatched stack mutation
    /// invalidates outstanding evaluated-mesh reservations.
    fn remove_modifier(&self, access: SessionAccess<'_, '_>, modifier: &Modifier) -> Result<()>;
    /// Removes every modifier from this object's modifier stack.
    fn clear_modifiers(&self, access: SessionAccess<'_, '_>) -> Result<()>;

    /// The object's final evaluated mesh (modifiers + geometry-nodes applied) as an owned temporary.
    ///
    /// The returned [`EvaluatedMesh`] retains the evaluated object and Blender's `to_mesh` result
    /// privately. Read geometry through its session-gated [`MeshGeometryExt`](crate::MeshGeometryExt)
    /// methods and call [`EvaluatedMesh::close`] when finished. Obtain `depsgraph` from
    /// [`crate::bpy::evaluated_depsgraph_get`]. If `to_mesh` fails after invocation begins, the
    /// evaluated object receives one best-effort `to_mesh_clear` attempt; a cleanup failure is
    /// preserved alongside the primary failure. Only one temporary may be outstanding for an
    /// evaluated object in one document epoch; nested acquisition fails before `to_mesh`. Returns
    /// [`crate::BlError::ValueError`] if the evaluated object's data is not a mesh or its slot is
    /// already occupied/uncertain. Any graph mutation made while the reservation is outstanding
    /// invalidates it; stale geometry reads are rejected before Python access and stale cleanup
    /// never clears a replacement temporary.
    fn evaluated_mesh(
        &self,
        access: SessionAccess<'_, '_>,
        depsgraph: &Depsgraph,
    ) -> Result<EvaluatedMesh>;

    /// Runs `f` with an opaque, owned evaluated-mesh temporary, then always attempts to free it.
    ///
    /// The callback cannot access the generated [`crate::Mesh`] or retain the wrapper beyond this call.
    /// Callback errors and cleanup errors are preserved structurally; a callback panic is resumed
    /// after cleanup has been attempted. Cleanup is attempted at most once, including when
    /// `to_mesh_clear` reports an error; a failed clear leaves the evaluated-object slot uncertain
    /// until document lifecycle invalidation.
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

    /// Copies original or evaluated mesh data into owned buffers in the requested coordinates.
    ///
    /// Evaluated sources synchronize the supplied dependency graph before acquiring a temporary;
    /// original world reads synchronize the current view layer and use its evaluated transform.
    /// Synchronization invalidates previous evaluated-mesh reservations. Original local reads
    /// require no graph update. Original meshes in Edit Mode are rejected.
    ///
    /// World output rejects nonfinite, non-affine or singular transforms. Normals use normalized
    /// inverse transpose; reflected geometry preserves index order and sets [`MeshSnapshot::mirrored`].
    /// Attributes retain their stored coordinates. Evaluated cleanup runs on every read/error path,
    /// preserving paired errors. No Python handle is retained in a successful result.
    fn mesh_snapshot(
        &self,
        access: SessionAccess<'_, '_>,
        source: MeshSnapshotSource<'_>,
        space: MeshCoordinateSpace,
        options: &MeshSnapshotOptions,
    ) -> Result<MeshSnapshot>;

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
    /// `"rotation_quaternion"`, `"rotation_axis_angle"`, or `"scale"`) at `frame` (or the
    /// current frame when `None`). The caller selects the rotation channel explicitly to match
    /// the object's `rotation_mode`. Returns whether a keyframe was inserted.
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
    /// Keyframes the Euler transform channels (`location`, `rotation_euler`, `scale`) at `frame`
    /// (or the current frame when `None`) and reports each Blender insertion result. This helper
    /// is Euler-only: it does not inspect `rotation_mode` or key `rotation_quaternion` and
    /// `rotation_axis_angle`. For those active rotation modes, call [`Self::insert_keyframe`] with
    /// `"rotation_quaternion"` or `"rotation_axis_angle"` explicitly, plus `location` and
    /// `scale` if those channels are needed. Calls are sequential: a failure returns
    /// [`crate::BlError::PartialMutation`] with the number of preceding successful calls and the
    /// underlying error; the failing insertion may also have changed Blender state.
    fn keyframe_transform(
        &self,
        access: SessionAccess<'_, '_>,
        frame: Option<i32>,
    ) -> Result<KeyframeTransformOutcome>;

    /// Keyframes location, the active rotation representation, then scale without changing mode.
    ///
    /// Reads and validates all selected stored values before insertion. Nonfinite components,
    /// zero quaternions and nonzero-angle rotations with a zero axis are rejected; a zero-angle
    /// zero-axis rotation is accepted as identity. Valid nonunit values and quaternion signs are
    /// recorded verbatim. Existing curves on other rotation paths remain unchanged.
    ///
    /// `frame` selects the integer insertion destination; it does not evaluate the object at that
    /// frame. `None` uses the current frame. Blender controls interpolation, with no shortest-path
    /// quaternion guarantee. Each dispatched insertion invalidates evaluated-mesh reservations.
    /// A failure is [`crate::BlError::PartialMutation`] with the preceding successful-call count
    /// and underlying error; earlier keys can remain. A returned `false` is a completed call.
    fn keyframe_transform_for_rotation_mode(
        &self,
        access: SessionAccess<'_, '_>,
        frame: Option<i32>,
    ) -> Result<ModeAwareKeyframeTransformOutcome>;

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
    /// at `location` with XYZ Euler `rotation`, then synchronizes the active view layer. A
    /// post-link synchronization failure is [`crate::BlError::PartialMutation`]. Add bones with
    /// [`add_bones`](Self::add_bones).
    fn new_armature(
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Self>;

    /// Builds this armature's bones in one Edit-Mode session, then exits in `OBJECT` mode when
    /// `bones` is non-empty. An empty slice is a no-op and preserves the current mode. Names,
    /// finite coordinates, lengths,
    /// collisions, and the complete parent graph are validated before entering Edit Mode, so a
    /// validation error leaves the armature untouched. Blender writes are still not transactional:
    /// an unexpected runtime failure returns [`crate::BlError::PartialMutation`] with the number of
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

impl ObjectExt for Object {
    fn new_camera(
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Object> {
        lifecycle::new_camera(access, location, rotation)
    }

    fn new_empty(
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Object> {
        lifecycle::new_empty(access, location, rotation)
    }

    fn new_light(
        access: SessionAccess<'_, '_>,
        r#type: Light_type,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Object> {
        lifecycle::new_light(access, r#type, location, rotation)
    }

    fn new_mesh(
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Object> {
        lifecycle::new_mesh(access, location, rotation)
    }

    fn new_pointcloud(
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Object> {
        lifecycle::new_pointcloud(access, location, rotation)
    }

    fn new_text(
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Object> {
        lifecycle::new_text(access, location, rotation)
    }

    fn new_volume(
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Object> {
        lifecycle::new_volume(access, location, rotation)
    }

    fn from_name(access: SessionAccess<'_, '_>, name: &str) -> Result<Object> {
        lifecycle::from_name(access, name)
    }

    fn try_from_active(access: SessionAccess<'_, '_>) -> Result<Option<Object>> {
        lifecycle::try_from_active(access)
    }

    fn set_active(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        context::set_active(self, access)
    }

    fn delete(self, access: SessionAccess<'_, '_>) -> Result<()> {
        lifecycle::delete(self, access)
    }

    fn object_type(&self, access: SessionAccess<'_, '_>) -> Result<Object_type> {
        lifecycle::object_type(self, access)
    }

    fn translate(&self, access: SessionAccess<'_, '_>, translation: [f64; 3]) -> Result<()> {
        transform::translate(self, access, translation)
    }

    fn rotate_euler(&self, access: SessionAccess<'_, '_>, rotation: [f64; 3]) -> Result<()> {
        transform::rotate_euler(self, access, rotation)
    }

    fn rotate_quaternion(
        &self,
        access: SessionAccess<'_, '_>,
        rotation: UnitQuaternion<f64>,
    ) -> Result<()> {
        transform::rotate_quaternion(self, access, rotation)
    }

    fn resize(&self, access: SessionAccess<'_, '_>, size: [f64; 3]) -> Result<()> {
        transform::resize(self, access, size)
    }

    fn set_mode(&self, access: SessionAccess<'_, '_>, mode: Object_mode) -> Result<()> {
        context::set_mode(self, access, mode)
    }

    fn set_origin(
        &self,
        access: SessionAccess<'_, '_>,
        r#type: OriginType,
        center: OriginCenter,
    ) -> Result<()> {
        context::set_origin(self, access, r#type, center)
    }

    fn force_object_mode(access: SessionAccess<'_, '_>) -> Result<()> {
        context::force_object_mode(access)
    }

    fn add_modifier(
        &self,
        access: SessionAccess<'_, '_>,
        modifier_type: Modifier_type,
    ) -> Result<Modifier> {
        modifiers::add_modifier(self, access, modifier_type)
    }

    fn add_geometry_nodes(
        &self,
        access: SessionAccess<'_, '_>,
        tree: &GeometryNodeTree,
    ) -> Result<NodesModifier> {
        modifiers::add_geometry_nodes(self, access, tree)
    }

    fn remove_modifier(&self, access: SessionAccess<'_, '_>, modifier: &Modifier) -> Result<()> {
        modifiers::remove_modifier(self, access, modifier)
    }

    fn clear_modifiers(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        modifiers::clear_modifiers(self, access)
    }

    fn evaluated_mesh(
        &self,
        access: SessionAccess<'_, '_>,
        depsgraph: &Depsgraph,
    ) -> Result<EvaluatedMesh> {
        modifiers::evaluated_mesh(self, access, depsgraph)
    }

    fn with_evaluated_mesh<R>(
        &self,
        access: SessionAccess<'_, '_>,
        depsgraph: &Depsgraph,
        preserve_all_data_layers: bool,
        f: impl FnOnce(SessionAccess<'_, '_>, &EvaluatedMesh) -> Result<R>,
    ) -> Result<R> {
        modifiers::with_evaluated_mesh(self, access, depsgraph, preserve_all_data_layers, f)
    }

    fn mesh_snapshot(
        &self,
        access: SessionAccess<'_, '_>,
        source: MeshSnapshotSource<'_>,
        space: MeshCoordinateSpace,
        options: &MeshSnapshotOptions,
    ) -> Result<MeshSnapshot> {
        snapshot::mesh_snapshot(self, access, source, space, options)
    }

    fn parent_to(
        &self,
        access: SessionAccess<'_, '_>,
        parent: &Object,
        keep_transform: bool,
    ) -> Result<()> {
        transform::parent_to(self, access, parent, keep_transform)
    }

    fn clear_parent(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        transform::clear_parent(self, access)
    }

    fn add_constraint(
        &self,
        access: SessionAccess<'_, '_>,
        constraint_type: Constraint_type,
    ) -> Result<Constraint> {
        data::add_constraint(self, access, constraint_type)
    }

    fn remove_constraint(
        &self,
        access: SessionAccess<'_, '_>,
        constraint: &Constraint,
    ) -> Result<()> {
        data::remove_constraint(self, access, constraint)
    }

    fn clear_constraints(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        data::clear_constraints(self, access)
    }

    fn add_vertex_group(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<VertexGroup> {
        data::add_vertex_group(self, access, name)
    }

    fn vertex_group(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
    ) -> Result<Option<VertexGroup>> {
        data::vertex_group(self, access, name)
    }

    fn remove_vertex_group(
        &self,
        access: SessionAccess<'_, '_>,
        group: &VertexGroup,
    ) -> Result<()> {
        data::remove_vertex_group(self, access, group)
    }

    fn clear_vertex_groups(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        data::clear_vertex_groups(self, access)
    }

    fn add_shape_key(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        from_mix: bool,
    ) -> Result<ShapeKey> {
        data::add_shape_key(self, access, name, from_mix)
    }

    fn shape_key(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<Option<ShapeKey>> {
        data::shape_key(self, access, name)
    }

    fn remove_shape_key(&self, access: SessionAccess<'_, '_>, key: &ShapeKey) -> Result<()> {
        data::remove_shape_key(self, access, key)
    }

    fn clear_shape_keys(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        data::clear_shape_keys(self, access)
    }

    fn add_material(&self, access: SessionAccess<'_, '_>, material: &Material) -> Result<()> {
        data::add_material(self, access, material)
    }

    fn insert_keyframe(
        &self,
        access: SessionAccess<'_, '_>,
        data_path: &str,
        frame: Option<i32>,
    ) -> Result<bool> {
        animation::insert_keyframe(self, access, data_path, frame)
    }

    fn delete_keyframe(
        &self,
        access: SessionAccess<'_, '_>,
        data_path: &str,
        frame: Option<i32>,
    ) -> Result<bool> {
        animation::delete_keyframe(self, access, data_path, frame)
    }

    fn keyframe_transform(
        &self,
        access: SessionAccess<'_, '_>,
        frame: Option<i32>,
    ) -> Result<KeyframeTransformOutcome> {
        animation::keyframe_transform(self, access, frame)
    }

    fn keyframe_transform_for_rotation_mode(
        &self,
        access: SessionAccess<'_, '_>,
        frame: Option<i32>,
    ) -> Result<ModeAwareKeyframeTransformOutcome> {
        animation::keyframe_transform_for_rotation_mode(self, access, frame)
    }

    fn camera_data(&self, access: SessionAccess<'_, '_>) -> Result<Camera> {
        lifecycle::camera_data(self, access)
    }

    fn light_data(&self, access: SessionAccess<'_, '_>) -> Result<Light> {
        lifecycle::light_data(self, access)
    }

    fn new_collection_instance(
        access: SessionAccess<'_, '_>,
        collection: &Collection,
        location: [f64; 3],
    ) -> Result<Object> {
        lifecycle::new_collection_instance(access, collection, location)
    }

    fn new_armature(
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Object> {
        lifecycle::new_armature(access, location, rotation)
    }

    fn add_bones(&self, access: SessionAccess<'_, '_>, bones: &[BoneSpec]) -> Result<()> {
        armature_ops::add_bones(self, access, bones)
    }

    fn bones(&self, access: SessionAccess<'_, '_>) -> Result<Vec<Bone>> {
        armature_ops::bones(self, access)
    }

    fn bone(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<Option<Bone>> {
        armature_ops::bone(self, access, name)
    }

    fn bone_parent(&self, access: SessionAccess<'_, '_>, bone: &Bone) -> Result<Option<Bone>> {
        armature_ops::bone_parent(bone, access)
    }

    fn pose_bone(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<Option<PoseBone>> {
        armature_ops::pose_bone(self, access, name)
    }

    fn pose_bones(&self, access: SessionAccess<'_, '_>) -> Result<Vec<PoseBone>> {
        armature_ops::pose_bones(self, access)
    }

    fn vertex_group_list(&self, access: SessionAccess<'_, '_>) -> Result<Vec<VertexGroup>> {
        data::vertex_group_list(self, access)
    }

    fn shape_keys(&self, access: SessionAccess<'_, '_>) -> Result<Vec<ShapeKey>> {
        data::shape_keys(self, access)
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
