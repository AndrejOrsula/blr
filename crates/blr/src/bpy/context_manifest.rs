//! Blender-specific dynamic `bpy.context` member manifest (Tier 2).
//!
//! These ~98 members are populated by Blender's context system per editor area and mode, so they
//! are *absent* from the RNA `Context` type and cannot be generated from the schema. Each accessor
//! is fallible and **never panics**: a missing member resolves to `None` / an empty `Vec`.
//!
//! Membership and element types are pinned to **Blender 5.2** from two authoritative sources:
//! `source/blender/editors/screen/screen_context.cc` (`screen_context_dir[]`, the runtime member
//! list) and `doc/python_api/sphinx_doc_gen.py` (`context_type_map`, the member -> RNA-type map).
//! Every member is typed to its `blr_sys` element type; only `property` (declared `AnyType | str |
//! int`) stays a raw `Bound<PyAny>` handle.
//!
//! Pinned 5.2 deltas vs. earlier Blender: the sequencer `Sequence` was renamed `Strip`
//! (`active_strip`/`strips`/`selected_strips`/`selected_editable_strips`/`sequencer_scene`), and
//! the legacy per-layer/-frame/-stroke Grease Pencil v2 context members were removed. The surviving
//! grease-pencil members are `grease_pencil`, the Properties-editor `gpencil`, and the annotation
//! members (`annotation_data` is still `bGPdata`-backed, hence typed `GreasePencil`, per Blender's
//! `context_type_map`). The maintenance and parity gap is tracked in the repository audit.
use crate::foundation::result::Result;
use blr_sys::bpy::types::{
    Action, AnnotationLayer, Armature, AssetLibraryReference, AssetRepresentation, Bone, Brush,
    Camera, ClothModifier, CollisionModifier, Curve, Curves, DynamicPaintModifier, EditBone,
    FCurve, FileSelectEntry, FluidModifier, FreestyleLineStyle, GreasePencil, ID, Image, Keyframe,
    Lattice, Light, LightProbe, Mask, Material, MaterialSlot, Mesh, MetaBall, MovieClip,
    MovieTrackingTrack, NlaStrip, NlaTrack, Node, Object, Operator, ParticleSettings,
    ParticleSystem, PointCloud, PoseBone, Property, Scene, SoftBodyModifier, Speaker, Strip,
    StripModifier, Text, Texture, TextureSlot, UIList, Volume, World,
};
use pyo3::exceptions::PyAttributeError;
use pyo3::intern;
use pyo3::prelude::{Bound, PyAny, Python};
use pyo3::types::{PyAnyMethods, PyString};

/// Resolves `bpy.context.<name>`, mapping both Python `None` and a missing attribute to `None`.
///
/// `name` must be an interned [`PyString`] (use `intern!(py, "…")` at the call site) to avoid
/// allocating a transient Python string object on every invocation.
fn context_attribute<'py>(
    py: Python<'py>,
    name: &Bound<'py, PyString>,
) -> Result<Option<Bound<'py, PyAny>>> {
    let context = py
        .import(intern!(py, "bpy"))?
        .getattr(intern!(py, "context"))?;
    match context.getattr(name) {
        Ok(value) if value.is_none() => Ok(None),
        Ok(value) => Ok(Some(value)),
        Err(err) if err.is_instance_of::<PyAttributeError>(py) => Ok(None),
        Err(err) => Err(err.into()),
    }
}

/// Typed singular accessor returning `Option<T>` (absent -> `None`).
macro_rules! ctx_opt {
    ($fn:ident, $ty:ty, $key:literal) => {
        #[doc = concat!("`bpy.context.", $key, "` as `Option<", stringify!($ty), ">` (absent -> `None`).")]
        ///
        /// # Errors
        ///
        /// Propagates the Python error if `bpy` cannot be imported, if reading the member raises
        /// anything other than `AttributeError`, or if the value cannot be extracted as the
        /// expected element type.
        pub fn $fn(py: Python<'_>) -> Result<Option<$ty>> {
            match context_attribute(py, intern!(py, $key))? {
                Some(value) => Ok(Some(value.extract::<$ty>()?)),
                None => Ok(None),
            }
        }
    };
}

/// Typed plural accessor returning `Vec<T>` (absent -> empty).
macro_rules! ctx_vec {
    ($fn:ident, $ty:ty, $key:literal) => {
        #[doc = concat!("`bpy.context.", $key, "` as `Vec<", stringify!($ty), ">` (absent -> empty).")]
        ///
        /// # Errors
        ///
        /// Propagates the Python error if `bpy` cannot be imported, if reading the member raises
        /// anything other than `AttributeError`, if the value is not iterable, or if an item cannot
        /// be extracted as the expected element type.
        pub fn $fn(py: Python<'_>) -> Result<Vec<$ty>> {
            match context_attribute(py, intern!(py, $key))? {
                Some(value) => {
                    let mut out = Vec::new();
                    for item in value.try_iter()? {
                        out.push(item?.extract::<$ty>()?);
                    }
                    Ok(out)
                }
                None => Ok(Vec::new()),
            }
        }
    };
}

/// Raw-handle accessor for a member whose declared type is polymorphic (no single newtype fits).
macro_rules! ctx_stub {
    ($fn:ident, $key:literal) => {
        #[doc = concat!("`bpy.context.", $key, "` as a raw `Bound<PyAny>` (polymorphic type; absent -> `None`).")]
        ///
        /// # Errors
        ///
        /// Propagates the Python error if `bpy` cannot be imported or if reading the member raises
        /// anything other than `AttributeError`.
        pub fn $fn(py: Python<'_>) -> Result<Option<Bound<'_, PyAny>>> {
            context_attribute(py, intern!(py, $key))
        }
    };
}

// --- Objects (singular) ---
ctx_opt!(active_object, Object, "active_object");
ctx_opt!(object, Object, "object");
ctx_opt!(edit_object, Object, "edit_object");
ctx_opt!(sculpt_object, Object, "sculpt_object");
ctx_opt!(vertex_paint_object, Object, "vertex_paint_object");
ctx_opt!(weight_paint_object, Object, "weight_paint_object");
ctx_opt!(image_paint_object, Object, "image_paint_object");
ctx_opt!(particle_edit_object, Object, "particle_edit_object");
ctx_opt!(pose_object, Object, "pose_object");

// --- Objects (plural) ---
ctx_vec!(selected_objects, Object, "selected_objects");
ctx_vec!(
    selected_editable_objects,
    Object,
    "selected_editable_objects"
);
ctx_vec!(visible_objects, Object, "visible_objects");
ctx_vec!(selectable_objects, Object, "selectable_objects");
ctx_vec!(editable_objects, Object, "editable_objects");
ctx_vec!(objects_in_mode, Object, "objects_in_mode");
ctx_vec!(
    objects_in_mode_unique_data,
    Object,
    "objects_in_mode_unique_data"
);

// --- Object data-blocks ---
ctx_opt!(mesh, Mesh, "mesh");
ctx_opt!(curve, Curve, "curve");
ctx_opt!(curves, Curves, "curves");
ctx_opt!(meta_ball, MetaBall, "meta_ball");
ctx_opt!(lattice, Lattice, "lattice");
ctx_opt!(light, Light, "light");
ctx_opt!(lightprobe, LightProbe, "lightprobe");
ctx_opt!(camera, Camera, "camera");
ctx_opt!(speaker, Speaker, "speaker");
ctx_opt!(armature, Armature, "armature");
ctx_opt!(volume, Volume, "volume");
ctx_opt!(pointcloud, PointCloud, "pointcloud");

// --- Materials / textures / particles ---
ctx_opt!(material, Material, "material");
ctx_opt!(material_slot, MaterialSlot, "material_slot");
ctx_opt!(world, World, "world");
ctx_opt!(texture, Texture, "texture");
ctx_opt!(texture_slot, TextureSlot, "texture_slot");
ctx_opt!(brush, Brush, "brush");
ctx_opt!(line_style, FreestyleLineStyle, "line_style");
ctx_opt!(particle_system, ParticleSystem, "particle_system");
ctx_opt!(
    particle_system_editable,
    ParticleSystem,
    "particle_system_editable"
);
ctx_opt!(particle_settings, ParticleSettings, "particle_settings");

// --- Physics modifiers ---
ctx_opt!(cloth, ClothModifier, "cloth");
ctx_opt!(collision, CollisionModifier, "collision");
ctx_opt!(dynamic_paint, DynamicPaintModifier, "dynamic_paint");
ctx_opt!(fluid, FluidModifier, "fluid");
ctx_opt!(soft_body, SoftBodyModifier, "soft_body");

// --- Bones (singular). `active_bone` is polymorphic in 5.2 (`EditBone` in armature edit mode,
// `Bone` otherwise), so it is exposed as a raw handle the caller can downcast; the mode-specific
// `edit_bone`/`bone` accessors below stay typed. ---
ctx_stub!(active_bone, "active_bone");
ctx_opt!(edit_bone, EditBone, "edit_bone");
ctx_opt!(bone, Bone, "bone");
ctx_opt!(pose_bone, PoseBone, "pose_bone");
ctx_opt!(active_pose_bone, PoseBone, "active_pose_bone");

// --- Bones (plural) ---
ctx_vec!(selected_bones, EditBone, "selected_bones");
ctx_vec!(selected_editable_bones, EditBone, "selected_editable_bones");
ctx_vec!(editable_bones, EditBone, "editable_bones");
ctx_vec!(visible_bones, EditBone, "visible_bones");
ctx_vec!(selected_pose_bones, PoseBone, "selected_pose_bones");
ctx_vec!(
    selected_pose_bones_from_active_object,
    PoseBone,
    "selected_pose_bones_from_active_object"
);
ctx_vec!(visible_pose_bones, PoseBone, "visible_pose_bones");

// --- Nodes ---
ctx_opt!(active_node, Node, "active_node");
ctx_opt!(texture_node, Node, "texture_node");
ctx_vec!(selected_nodes, Node, "selected_nodes");

// --- Sequencer strips (Blender 5.2 renamed `Sequence` -> `Strip`) ---
ctx_opt!(active_strip, Strip, "active_strip");
ctx_opt!(strip, Strip, "strip");
ctx_opt!(strip_modifier, StripModifier, "strip_modifier");
ctx_opt!(sequencer_scene, Scene, "sequencer_scene");
ctx_vec!(strips, Strip, "strips");
ctx_vec!(selected_strips, Strip, "selected_strips");
ctx_vec!(selected_editable_strips, Strip, "selected_editable_strips");

// --- NLA ---
ctx_opt!(active_nla_track, NlaTrack, "active_nla_track");
ctx_opt!(active_nla_strip, NlaStrip, "active_nla_strip");
ctx_vec!(selected_nla_strips, NlaStrip, "selected_nla_strips");

// --- Actions / F-Curves / keyframes ---
ctx_opt!(active_action, Action, "active_action");
ctx_opt!(active_editable_fcurve, FCurve, "active_editable_fcurve");
ctx_vec!(selected_visible_actions, Action, "selected_visible_actions");
ctx_vec!(
    selected_editable_actions,
    Action,
    "selected_editable_actions"
);
ctx_vec!(visible_fcurves, FCurve, "visible_fcurves");
ctx_vec!(editable_fcurves, FCurve, "editable_fcurves");
ctx_vec!(selected_visible_fcurves, FCurve, "selected_visible_fcurves");
ctx_vec!(
    selected_editable_fcurves,
    FCurve,
    "selected_editable_fcurves"
);
ctx_vec!(
    selected_editable_keyframes,
    Keyframe,
    "selected_editable_keyframes"
);

// --- Grease Pencil v3 + legacy annotations ---
ctx_opt!(grease_pencil, GreasePencil, "grease_pencil");
ctx_opt!(gpencil, GreasePencil, "gpencil");
ctx_opt!(annotation_data, GreasePencil, "annotation_data");
ctx_opt!(annotation_data_owner, ID, "annotation_data_owner");
ctx_opt!(
    active_annotation_layer,
    AnnotationLayer,
    "active_annotation_layer"
);

// --- Editor edit-targets ---
ctx_opt!(edit_image, Image, "edit_image");
ctx_opt!(edit_mask, Mask, "edit_mask");
ctx_opt!(edit_movieclip, MovieClip, "edit_movieclip");
ctx_opt!(edit_text, Text, "edit_text");

// --- Assets / files / IDs ---
ctx_opt!(active_file, FileSelectEntry, "active_file");
ctx_opt!(
    asset_library_reference,
    AssetLibraryReference,
    "asset_library_reference"
);
ctx_vec!(selected_assets, AssetRepresentation, "selected_assets");
ctx_vec!(selected_files, FileSelectEntry, "selected_files");
ctx_vec!(selected_ids, ID, "selected_ids");
ctx_vec!(
    selected_movieclip_tracks,
    MovieTrackingTrack,
    "selected_movieclip_tracks"
);

// --- Misc IDs / UI ---
ctx_opt!(id, ID, "id");
ctx_opt!(texture_user, ID, "texture_user");
ctx_opt!(texture_user_property, Property, "texture_user_property");
ctx_opt!(ui_list, UIList, "ui_list");
ctx_opt!(active_operator, Operator, "active_operator");

// --- Polymorphic (raw handle: `AnyType | str | int`) ---
ctx_stub!(property, "property");
