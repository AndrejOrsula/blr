//! Blender-specific dynamic `bpy.context` member manifest (Tier 2).
//!
//! The ~101 members listed here are populated by Blender's context system per editor area and
//! mode, and are therefore frequently *absent* from the RNA `Context` type (they cannot be
//! generated from the schema). Each accessor is fallible and **never panics**: a missing member
//! resolves to `None` / an empty `Vec`. The common, frequently-used members are typed to their
//! `blr_sys` element type; the long tail is stubbed to the raw `Bound<PyAny>` until element types
//! are pinned (`// TODO(port):`).
use crate::result::Result;
use blr_sys::bpy::types::{Bone, Camera, Curve, EditBone, Light, Material, Mesh, Object, PoseBone, World};
use pyo3::{exceptions::PyAttributeError, intern, prelude::*};

/// Resolves `bpy.context.<name>`, mapping both Python `None` and a missing attribute to `None`.
fn ctx_attr<'py>(py: Python<'py>, name: &str) -> Result<Option<Bound<'py, PyAny>>> {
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

/// Typed singular accessor returning `Option<T>`.
macro_rules! ctx_opt {
    ($fn:ident, $ty:ty, $key:literal) => {
        #[doc = concat!("`bpy.context.", $key, "` as `Option<", stringify!($ty), ">` (absent -> `None`).")]
        pub fn $fn(py: Python) -> Result<Option<$ty>> {
            match ctx_attr(py, $key)? {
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
        pub fn $fn(py: Python) -> Result<Vec<$ty>> {
            match ctx_attr(py, $key)? {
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

/// Long-tail stub returning the raw Python handle until an element type is pinned.
macro_rules! ctx_stub {
    ($fn:ident, $key:literal) => {
        // TODO(port): element type not yet pinned; returns the raw Python handle.
        #[doc = concat!("`bpy.context.", $key, "` (raw handle; element type not yet pinned).")]
        pub fn $fn(py: Python<'_>) -> Result<Option<Bound<'_, PyAny>>> {
            ctx_attr(py, $key)
        }
    };
}

// --- Common typed members (objects) ---
ctx_opt!(active_object, Object, "active_object");
ctx_opt!(object, Object, "object");
ctx_opt!(edit_object, Object, "edit_object");
ctx_opt!(sculpt_object, Object, "sculpt_object");
ctx_opt!(vertex_paint_object, Object, "vertex_paint_object");
ctx_opt!(weight_paint_object, Object, "weight_paint_object");
ctx_opt!(image_paint_object, Object, "image_paint_object");
ctx_opt!(particle_edit_object, Object, "particle_edit_object");
ctx_opt!(pose_object, Object, "pose_object");

ctx_vec!(selected_objects, Object, "selected_objects");
ctx_vec!(selected_editable_objects, Object, "selected_editable_objects");
ctx_vec!(visible_objects, Object, "visible_objects");
ctx_vec!(selectable_objects, Object, "selectable_objects");
ctx_vec!(editable_objects, Object, "editable_objects");
ctx_vec!(objects_in_mode, Object, "objects_in_mode");
ctx_vec!(objects_in_mode_unique_data, Object, "objects_in_mode_unique_data");

// --- Common typed members (data-blocks) ---
ctx_opt!(mesh, Mesh, "mesh");
ctx_opt!(curve, Curve, "curve");
ctx_opt!(material, Material, "material");
ctx_opt!(world, World, "world");
ctx_opt!(light, Light, "light");
ctx_opt!(camera, Camera, "camera");

// --- Common typed members (bones) ---
ctx_opt!(active_bone, Bone, "active_bone");
ctx_opt!(edit_bone, EditBone, "edit_bone");
ctx_opt!(pose_bone, PoseBone, "pose_bone");
ctx_opt!(active_pose_bone, PoseBone, "active_pose_bone");

// --- Long tail (raw handles; element types not yet pinned) ---
ctx_stub!(texture_slot, "texture_slot");
ctx_stub!(armature, "armature");
ctx_stub!(lattice, "lattice");
ctx_stub!(meta_ball, "meta_ball");
ctx_stub!(speaker, "speaker");
ctx_stub!(lightprobe, "lightprobe");
ctx_stub!(material_slot, "material_slot");
ctx_stub!(texture, "texture");
ctx_stub!(texture_user, "texture_user");
ctx_stub!(texture_user_property, "texture_user_property");
ctx_stub!(bone, "bone");
ctx_stub!(particle_system, "particle_system");
ctx_stub!(particle_system_editable, "particle_system_editable");
ctx_stub!(particle_settings, "particle_settings");
ctx_stub!(cloth, "cloth");
ctx_stub!(soft_body, "soft_body");
ctx_stub!(fluid, "fluid");
ctx_stub!(collision, "collision");
ctx_stub!(brush, "brush");
ctx_stub!(dynamic_paint, "dynamic_paint");
ctx_stub!(line_style, "line_style");
ctx_stub!(gpencil, "gpencil");
ctx_stub!(grease_pencil, "grease_pencil");
ctx_stub!(curves, "curves");
ctx_stub!(volume, "volume");
ctx_stub!(edit_movieclip, "edit_movieclip");
ctx_stub!(active_file, "active_file");
ctx_stub!(id, "id");
ctx_stub!(edit_image, "edit_image");
ctx_stub!(edit_mask, "edit_mask");
ctx_stub!(active_node, "active_node");
ctx_stub!(active_bone_collection, "active_bone_collection");
ctx_stub!(active_operator, "active_operator");
ctx_stub!(active_action, "active_action");
ctx_stub!(active_sequence_strip, "active_sequence_strip");
ctx_stub!(active_nla_track, "active_nla_track");
ctx_stub!(active_nla_strip, "active_nla_strip");
ctx_stub!(active_editable_fcurve, "active_editable_fcurve");
ctx_stub!(active_annotation_layer, "active_annotation_layer");
ctx_stub!(active_gpencil_layer, "active_gpencil_layer");
ctx_stub!(active_gpencil_frame, "active_gpencil_frame");
ctx_stub!(gpencil_data, "gpencil_data");
ctx_stub!(gpencil_data_owner, "gpencil_data_owner");
ctx_stub!(annotation_data, "annotation_data");
ctx_stub!(annotation_data_owner, "annotation_data_owner");
ctx_stub!(edit_text, "edit_text");
ctx_stub!(ui_list, "ui_list");
ctx_stub!(asset_file_handle, "asset_file_handle");
ctx_stub!(asset_library_reference, "asset_library_reference");
ctx_stub!(property, "property");

// --- Long-tail plurals (raw element handles) ---
/// Resolves a plural dynamic member to a `Vec` of raw Python handles (absent -> empty).
macro_rules! ctx_vec_stub {
    ($fn:ident, $key:literal) => {
        // TODO(port): element type not yet pinned; returns raw Python handles.
        #[doc = concat!("`bpy.context.", $key, "` (raw element handles; element type not yet pinned).")]
        pub fn $fn(py: Python<'_>) -> Result<Vec<Bound<'_, PyAny>>> {
            match ctx_attr(py, $key)? {
                Some(value) => {
                    let mut out = Vec::new();
                    for item in value.try_iter()? {
                        out.push(item?);
                    }
                    Ok(out)
                }
                None => Ok(Vec::new()),
            }
        }
    };
}

ctx_vec_stub!(visible_bones, "visible_bones");
ctx_vec_stub!(editable_bones, "editable_bones");
ctx_vec_stub!(selected_bones, "selected_bones");
ctx_vec_stub!(selected_editable_bones, "selected_editable_bones");
ctx_vec_stub!(visible_pose_bones, "visible_pose_bones");
ctx_vec_stub!(selected_pose_bones, "selected_pose_bones");
ctx_vec_stub!(selected_pose_bones_from_active_object, "selected_pose_bones_from_active_object");
ctx_vec_stub!(selected_nodes, "selected_nodes");
ctx_vec_stub!(selected_sequences, "selected_sequences");
ctx_vec_stub!(selected_editable_sequences, "selected_editable_sequences");
ctx_vec_stub!(sequences, "sequences");
ctx_vec_stub!(selected_nla_strips, "selected_nla_strips");
ctx_vec_stub!(selected_movieclip_tracks, "selected_movieclip_tracks");
ctx_vec_stub!(visible_gpencil_layers, "visible_gpencil_layers");
ctx_vec_stub!(editable_gpencil_layers, "editable_gpencil_layers");
ctx_vec_stub!(editable_gpencil_strokes, "editable_gpencil_strokes");
ctx_vec_stub!(selected_visible_actions, "selected_visible_actions");
ctx_vec_stub!(selected_editable_actions, "selected_editable_actions");
ctx_vec_stub!(visible_fcurves, "visible_fcurves");
ctx_vec_stub!(editable_fcurves, "editable_fcurves");
ctx_vec_stub!(selected_visible_fcurves, "selected_visible_fcurves");
ctx_vec_stub!(selected_editable_fcurves, "selected_editable_fcurves");
ctx_vec_stub!(selected_editable_keyframes, "selected_editable_keyframes");
ctx_vec_stub!(selected_files, "selected_files");
ctx_vec_stub!(selected_ids, "selected_ids");
ctx_vec_stub!(selected_asset_files, "selected_asset_files");
