//! Utilities for exporting models and scenes.
//!
//! The exporter structs derive `IntoBuilder`, whose generated `builder()`/`configure()`
//! methods cannot carry doc comments; this module-scoped allow waives `missing_docs`
//! enforcement here. The structs, fields, and format enums are still documented.
#![allow(missing_docs)]

use crate::{bpy, enums::DirectionXYZ, error::BlError, macros::enum_wrap_inner_fn, result::Result};
use builder_derive_more::IntoBuilder;
use derive_builder::Builder;
use pyo3::{intern, prelude::*, types::PyDict};
use std::{
    convert::From,
    fmt::Debug,
    path::{Path, PathBuf},
};

/// Builds a keyword dict from the named operator-level fields of `self`.
macro_rules! to_kwargs {
    ($self:ident, $py:ident, [$($field:ident),* $(,)?]) => {{
        let dict = ::pyo3::types::PyDict::new($py);
        $( dict.set_item(::pyo3::intern!($py, stringify!($field)), $self.$field.clone())?; )*
        ::std::result::Result::<_, BlError>::Ok(dict)
    }};
}

/// Common interface for all Blender export formats.
///
/// Each concrete exporter implements this trait, which is then used by [`BlendExporter`] and
/// [`crate::BlendProject`] to dispatch to the correct Blender operator.
pub trait BlendExport: Sized {
    /// File extensions recognized by this exporter (lowercase, without the leading dot).
    const EXTENSIONS: &'static [&'static str];

    /// Returns the canonical file extension for this exporter (e.g. `"abc"`, `"fbx"`).
    fn extension(&self) -> &str;

    /// The `(bpy.ops module, operator)` pair, or an error for formats with no Blender 5.2 operator.
    fn operator(&self) -> Result<(&'static str, &'static str)>;

    /// Builds the operator keyword arguments (operator-level fields only; `filepath` is appended
    /// by [`export`](Self::export)).
    fn to_kwargs<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyDict>>;

    /// Exports the current scene to `filepath` using this exporter's configuration.
    ///
    /// If `filepath` has no extension, the canonical extension is appended automatically.
    fn export(self, filepath: impl AsRef<Path>) -> Result<PathBuf> {
        let filepath = self.check_export_filepath(filepath)?;
        let (module, operator) = self.operator()?;

        Python::attach(|py| -> Result<()> {
            let kwargs = self.to_kwargs(py)?;
            kwargs.set_item(intern!(py, "filepath"), filepath.as_path())?;
            bpy::ops_call(py, module, operator, &kwargs)?;
            Ok(())
        })?;

        Ok(filepath)
    }

    /// Validates and normalises `filepath`; called internally by [`export`](Self::export).
    ///
    /// Returns an error if the path is empty, is a directory, or has an unrecognised extension.
    /// If the path has no extension the canonical one is appended.
    fn check_export_filepath(&self, filepath: impl AsRef<Path>) -> Result<PathBuf> {
        let filepath = filepath.as_ref();

        if filepath.as_os_str().is_empty() {
            return Err(BlError::ValueError("Filepath cannot be empty".to_string()));
        }

        if filepath.is_dir() {
            return Err(BlError::ValueError(format!(
                "Filepath cannot be a directory: '{}'",
                filepath.display()
            )));
        }

        match filepath.extension() {
            Some(ext) => {
                let ext = ext.to_str().ok_or_else(|| {
                    BlError::ValueError(format!(
                        "File extension is not valid UTF-8: '{}'",
                        filepath.display()
                    ))
                })?;
                if Self::EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(ext)) {
                    Ok(filepath.into())
                } else {
                    Err(BlError::ValueError(format!(
                        "Invalid file extension (expected: '{expected_ext}', actual: '{ext}')",
                        expected_ext = self.extension(),
                    )))
                }
            }
            None => Ok(filepath.with_extension(self.extension())),
        }
    }
}

/// Type-erased exporter; wraps one of the concrete `*Exporter` types.
///
/// Construct via [`BlendExporter::from_filepath_extension`] to auto-select the right format, or
/// construct a variant directly to configure specific options.
pub enum BlendExporter {
    /// Alembic exporter.
    Abc(AbcExporter),
    /// COLLADA exporter (unsupported in Blender 5.2).
    Dae(DaeExporter),
    /// FBX exporter.
    Fbx(FbxExporter),
    /// glTF 2.0 exporter (`.gltf` or `.glb`).
    Gltf(GltfExporter),
    /// Wavefront OBJ exporter.
    Obj(ObjExporter),
    /// Stanford PLY exporter.
    Ply(PlyExporter),
    /// STL exporter.
    Stl(StlExporter),
    /// Universal Scene Description exporter.
    Usd(UsdExporter),
    /// X3D exporter (unsupported in Blender 5.2).
    X3d(X3dExporter),
}

impl BlendExporter {
    /// Constructs a default exporter for `filepath` based on its file extension.
    ///
    /// Returns an error if the extension is missing or does not map to a supported format.
    pub fn from_filepath_extension(filepath: impl AsRef<Path>) -> Result<Self> {
        let filepath = filepath.as_ref();
        match filepath.extension() {
            Some(extension) => {
                let ext = extension.to_ascii_lowercase();
                let Some(ext) = ext.to_str() else {
                    return Err(BlError::ValueError(format!(
                        "File extension is not valid UTF-8: '{}'",
                        filepath.display()
                    )));
                };
                match ext {
                    ext if AbcExporter::EXTENSIONS.contains(&ext) => {
                        Ok(Self::Abc(AbcExporter::default()))
                    }
                    ext if DaeExporter::EXTENSIONS.contains(&ext) => {
                        Ok(Self::Dae(DaeExporter::default()))
                    }
                    ext if FbxExporter::EXTENSIONS.contains(&ext) => {
                        Ok(Self::Fbx(FbxExporter::default()))
                    }
                    ext if GltfExporter::EXTENSIONS.contains(&ext) => Ok(Self::Gltf(match ext {
                        "gltf" => GltfExporter::builder()
                            .export_format("GLTF_EMBEDDED")
                            .build(),
                        "glb" => GltfExporter::builder().export_format("GLB").build(),
                        _ => unreachable!(),
                    })),
                    ext if ObjExporter::EXTENSIONS.contains(&ext) => {
                        Ok(Self::Obj(ObjExporter::default()))
                    }
                    ext if PlyExporter::EXTENSIONS.contains(&ext) => {
                        Ok(Self::Ply(PlyExporter::default()))
                    }
                    ext if StlExporter::EXTENSIONS.contains(&ext) => {
                        Ok(Self::Stl(StlExporter::default()))
                    }
                    ext if UsdExporter::EXTENSIONS.contains(&ext) => {
                        Ok(Self::Usd(UsdExporter::default()))
                    }
                    ext if X3dExporter::EXTENSIONS.contains(&ext) => {
                        Ok(Self::X3d(X3dExporter::default()))
                    }
                    _ => Err(BlError::ValueError(format!(
                        "Invalid file extension for exporting from Blender: '{ext}'"
                    ))),
                }
            }
            None => Err(BlError::ValueError(format!(
                "Export format cannot be determined from filepath: '{}'",
                filepath.display()
            ))),
        }
    }

    enum_wrap_inner_fn! {
        {
            /// Returns the canonical file extension for this export format (e.g. `"abc"`, `"fbx"`).
            pub fn extension(&self) -> &str
        }
        for [
            Self::Abc, Self::Dae, Self::Fbx, Self::Gltf, Self::Obj,
            Self::Ply, Self::Stl, Self::Usd, Self::X3d,
        ]
    }

    enum_wrap_inner_fn! {
        {
            /// Exports the scene to `filepath`, dispatching to the wrapped exporter.
            pub fn export(self, filepath: impl AsRef<Path>) -> Result<PathBuf>
        }
        for [
            Self::Abc, Self::Dae, Self::Fbx, Self::Gltf, Self::Obj,
            Self::Ply, Self::Stl, Self::Usd, Self::X3d,
        ]
    }
}

/// <https://docs.blender.org/api/latest/bpy.ops.wm.html>
#[allow(missing_docs)] // `IntoBuilder` generates `builder()` which cannot be documented in source
#[derive(Debug, Clone, Builder, IntoBuilder)]
#[builder(default, build_fn(private, name = "fallible_build", error = "BlError"))]
pub struct AbcExporter {
    /// First frame to export; pass `i32::MIN` to inherit the scene start frame.
    pub start: i32,
    /// Last frame to export; pass `i32::MAX` to inherit the scene end frame.
    pub end: i32,
    /// Transform samples per frame (subframe precision for object transforms).
    pub xsamples: u32,
    /// Geometry samples per frame (subframe precision for deforming meshes).
    pub gsamples: u32,
    /// Shutter-open fraction of a frame (motion-blur start, relative to frame).
    pub sh_open: f32,
    /// Shutter-close fraction of a frame (motion-blur end, relative to frame).
    pub sh_close: f32,
    /// Export only selected objects.
    pub selected: bool,
    /// Flatten the hierarchy into a single layer (write all objects at root level).
    pub flatten: bool,
    /// Export UV coordinates.
    pub uvs: bool,
    /// Optimise UV coordinates by packing them before export.
    pub packuv: bool,
    /// Export vertex/face normals.
    pub normals: bool,
    /// Export vertex colors.
    pub vcolors: bool,
    /// Export original (undeformed) coordinates.
    pub orcos: bool,
    /// Export face sets.
    pub face_sets: bool,
    /// Use the Alembic subdivision schema for subdivision surfaces.
    pub subdiv_schema: bool,
    /// Apply subdivision modifiers before export.
    pub apply_subdiv: bool,
    /// Export curves and NURBS as triangulated meshes.
    pub curves_as_mesh: bool,
    /// Use Alembic object instancing.
    pub use_instancing: bool,
    /// Scale factor applied to all exported geometry.
    pub global_scale: f32,
    /// Triangulate meshes before export.
    pub triangulate: bool,
    /// Quad triangulation method (matches `bmesh.ops.triangulate quad_method` values).
    #[builder(setter(into))]
    pub quad_method: String,
    /// N-gon triangulation method (matches `bmesh.ops.triangulate ngon_method` values).
    #[builder(setter(into))]
    pub ngon_method: String,
    /// Export hair particle systems.
    pub export_hair: bool,
    /// Export particle systems.
    pub export_particles: bool,
    /// Export custom (ID) properties.
    pub export_custom_properties: bool,
    /// Run the export as a background job.
    pub as_background_job: bool,
    /// Dependency-graph evaluation mode; `"RENDER"` or `"VIEWPORT"`.
    #[builder(setter(into))]
    pub evaluation_mode: String,
    /// Initialise the export frame range from the scene range.
    pub init_scene_frame_range: bool,
}

impl AbcExporterBuilder {
    /// Builds an [`AbcExporter`] from the current builder state.
    #[must_use]
    pub fn build(&self) -> AbcExporter {
        self.fallible_build().unwrap_or_else(|_| unreachable!())
    }
}

impl Default for AbcExporter {
    fn default() -> Self {
        Self {
            start: -2_147_483_648,
            end: -2_147_483_648,
            xsamples: 1,
            gsamples: 1,
            sh_open: 0.0,
            sh_close: 1.0,
            selected: false,
            flatten: false,
            uvs: true,
            packuv: true,
            normals: true,
            vcolors: false,
            orcos: true,
            face_sets: false,
            subdiv_schema: false,
            apply_subdiv: false,
            curves_as_mesh: false,
            use_instancing: true,
            global_scale: 1.0,
            triangulate: false,
            quad_method: "SHORTEST_DIAGONAL".to_string(),
            ngon_method: "BEAUTY".to_string(),
            export_hair: true,
            export_particles: true,
            export_custom_properties: true,
            as_background_job: false,
            evaluation_mode: "RENDER".to_string(),
            init_scene_frame_range: true,
        }
    }
}

impl BlendExport for AbcExporter {
    const EXTENSIONS: &'static [&'static str] = &["abc"];

    fn extension(&self) -> &str {
        Self::EXTENSIONS[0]
    }

    fn operator(&self) -> Result<(&'static str, &'static str)> {
        Ok(("wm", "alembic_export"))
    }

    fn to_kwargs<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyDict>> {
        to_kwargs!(
            self,
            py,
            [
                start,
                end,
                xsamples,
                gsamples,
                sh_open,
                sh_close,
                selected,
                flatten,
                uvs,
                packuv,
                normals,
                vcolors,
                orcos,
                face_sets,
                subdiv_schema,
                apply_subdiv,
                curves_as_mesh,
                use_instancing,
                global_scale,
                triangulate,
                quad_method,
                ngon_method,
                export_hair,
                export_particles,
                export_custom_properties,
                as_background_job,
                evaluation_mode,
                init_scene_frame_range,
            ]
        )
    }
}

/// <https://docs.blender.org/api/latest/bpy.ops.wm.html>
#[allow(missing_docs)] // `IntoBuilder` generates `builder()` which cannot be documented in source
#[derive(Debug, Clone, Builder, IntoBuilder)]
#[builder(default, build_fn(private, name = "fallible_build", error = "BlError"))]
pub struct DaeExporter {
    /// Active COLLADA export UI section.
    #[builder(setter(into))]
    pub prop_bc_export_ui_section: String,
    /// Apply mesh modifiers before export.
    pub apply_modifiers: bool,
    /// Mesh type ID for export.
    pub export_mesh_type: u32,
    /// Mesh type selection string (`"view"` or `"render"`).
    #[builder(setter(into))]
    pub export_mesh_type_selection: String,
    /// Forward axis for the exported coordinate system.
    pub export_global_forward_selection: DirectionXYZ,
    /// Up axis for the exported coordinate system.
    pub export_global_up_selection: DirectionXYZ,
    /// Apply the axis orientation to exported geometry.
    pub apply_global_orientation: bool,
    /// Export only selected objects.
    pub selected: bool,
    /// Include children of selected objects.
    pub include_children: bool,
    /// Include armatures.
    pub include_armatures: bool,
    /// Include shape keys.
    pub include_shapekeys: bool,
    /// Export only deform bones.
    pub deform_bones_only: bool,
    /// Include animations.
    pub include_animations: bool,
    /// Include all actions, not just the active one.
    pub include_all_actions: bool,
    /// Animation type: `"sample"` (baked) or `"keys"` (keyframed).
    #[builder(setter(into))]
    pub export_animation_type_selection: String,
    /// Frame sampling rate for baked animations.
    pub sampling_rate: u32,
    /// Preserve smooth interpolation on exported animation curves.
    pub keep_smooth_curves: bool,
    /// Export only actual keyframe times (no baked samples between them).
    pub keep_keyframes: bool,
    /// Export constant-valued curves.
    pub keep_flat_curves: bool,
    /// Export only the active UV map.
    pub active_uv_only: bool,
    /// Copy textures next to the exported file.
    pub use_texture_copies: bool,
    /// Triangulate meshes before export.
    pub triangulate: bool,
    /// Use object instantiation.
    pub use_object_instantiation: bool,
    /// Use the Blender COLLADA profile.
    pub use_blender_profile: bool,
    /// Sort exported objects by name.
    pub sort_by_name: bool,
    /// Object transformation type ID.
    pub export_object_transformation_type: u32,
    /// Object transformation representation: `"matrix"` or `"decomposed"`.
    #[builder(setter(into))]
    pub export_object_transformation_type_selection: String,
    /// Animation transformation type ID.
    pub export_animation_transformation_type: u32,
    /// Animation transformation representation: `"matrix"` or `"decomposed"`.
    #[builder(setter(into))]
    pub export_animation_transformation_type_selection: String,
    /// Export for OpenSim.
    pub open_sim: bool,
    /// Limit floating-point precision to 6 decimal places.
    pub limit_precision: bool,
    /// Export bind-pose information.
    pub keep_bind_info: bool,
}

impl DaeExporterBuilder {
    /// Builds a [`DaeExporter`] from the current builder state.
    #[must_use]
    pub fn build(&self) -> DaeExporter {
        self.fallible_build().unwrap_or_else(|_| unreachable!())
    }
}

impl Default for DaeExporter {
    fn default() -> Self {
        Self {
            prop_bc_export_ui_section: "main".to_string(),
            apply_modifiers: true,
            export_mesh_type: 0,
            export_mesh_type_selection: "view".to_string(),
            export_global_forward_selection: DirectionXYZ::PosY,
            export_global_up_selection: DirectionXYZ::PosZ,
            apply_global_orientation: false,
            selected: false,
            include_children: false,
            include_armatures: false,
            include_shapekeys: false,
            deform_bones_only: false,
            include_animations: true,
            include_all_actions: true,
            export_animation_type_selection: "sample".to_string(),
            sampling_rate: 1,
            keep_smooth_curves: false,
            keep_keyframes: false,
            keep_flat_curves: false,
            active_uv_only: false,
            use_texture_copies: true,
            triangulate: true,
            use_object_instantiation: true,
            use_blender_profile: true,
            sort_by_name: false,
            export_object_transformation_type: 0,
            export_object_transformation_type_selection: "matrix".to_string(),
            export_animation_transformation_type: 0,
            export_animation_transformation_type_selection: "matrix".to_string(),
            open_sim: false,
            limit_precision: false,
            keep_bind_info: false,
        }
    }
}

impl BlendExport for DaeExporter {
    const EXTENSIONS: &'static [&'static str] = &["dae"];

    fn extension(&self) -> &str {
        Self::EXTENSIONS[0]
    }

    fn operator(&self) -> Result<(&'static str, &'static str)> {
        // TODO(port): COLLADA (.dae) export was removed in Blender 5.2 (no operator exists).
        Err(BlError::ValueError(
            "COLLADA (.dae) export is not supported in Blender 5.2".to_string(),
        ))
    }

    fn to_kwargs<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyDict>> {
        Ok(PyDict::new(py))
    }
}

/// <https://docs.blender.org/api/latest/bpy.ops.export_scene.html>
#[allow(missing_docs)] // `IntoBuilder` generates `builder()` which cannot be documented in source
#[derive(Debug, Clone, Builder, IntoBuilder)]
#[builder(default, build_fn(private, name = "fallible_build", error = "BlError"))]
pub struct FbxExporter {
    /// Export only the selection.
    pub use_selection: bool,
    /// Export only visible objects.
    pub use_visible: bool,
    /// Export only objects in the active collection.
    pub use_active_collection: bool,
    /// Global scale factor.
    pub global_scale: f32,
    /// Apply the scene unit scale to exported geometry.
    pub apply_unit_scale: bool,
    /// Scale options (`"FBX_SCALE_NONE"`, `"FBX_SCALE_UNITS"`, etc.).
    #[builder(setter(into))]
    pub apply_scale_options: String,
    /// Apply a space transform to make the FBX axis match Blender.
    pub use_space_transform: bool,
    /// Bake the space transform into the FBX data.
    pub bake_space_transform: bool,
    /// Object types to export (`"MESH"`, `"ARMATURE"`, `"CAMERA"`, etc.).
    #[builder(setter(into))]
    pub object_types: std::collections::HashSet<String>,
    /// Apply mesh modifiers before export.
    pub use_mesh_modifiers: bool,
    /// Use render-level modifier settings.
    pub use_mesh_modifiers_render: bool,
    /// Mesh smoothing export mode (`"OFF"`, `"FACE"`, `"EDGE"`).
    #[builder(setter(into))]
    pub mesh_smooth_type: String,
    /// Vertex-color layer type to export (`"SRGB"`, `"LINEAR"`).
    #[builder(setter(into))]
    pub colors_type: String,
    /// Export the active vertex-color layer first.
    pub prioritize_active_color: bool,
    /// Export subdivision surface modifiers.
    pub use_subsurf: bool,
    /// Export loose mesh edges.
    pub use_mesh_edges: bool,
    /// Export tangent and binormal vectors.
    pub use_tspace: bool,
    /// Triangulate meshes before export.
    pub use_triangles: bool,
    /// Export custom properties.
    pub use_custom_props: bool,
    /// Append a leaf bone to each bone chain.
    pub add_leaf_bones: bool,
    /// Primary bone axis.
    pub primary_bone_axis: DirectionXYZ,
    /// Secondary bone axis.
    pub secondary_bone_axis: DirectionXYZ,
    /// Export only deform bones.
    pub use_armature_deform_only: bool,
    /// FBX node type for armatures (`"NULL"`, `"ROOT"`, `"LIMBNODE"`).
    #[builder(setter(into))]
    pub armature_nodetype: String,
    /// Bake (sample) animations on export.
    pub bake_anim: bool,
    /// Bake all bones, not just deform bones.
    pub bake_anim_use_all_bones: bool,
    /// Bake from NLA strips.
    pub bake_anim_use_nla_strips: bool,
    /// Bake from all actions.
    pub bake_anim_use_all_actions: bool,
    /// Force keys at the start and end of each baked range.
    pub bake_anim_force_startend_keying: bool,
    /// Frame step for baked animation sampling.
    pub bake_anim_step: f32,
    /// Simplification factor for baked animation curves (0 = none, 1 = max).
    pub bake_anim_simplify_factor: f32,
    /// How to write paths in the file (`"AUTO"`, `"ABSOLUTE"`, etc.).
    #[builder(setter(into))]
    pub path_mode: String,
    /// Copy and embed textures into the FBX file.
    pub embed_textures: bool,
    /// Batch export mode (`"OFF"`, `"SCENE"`, `"COLLECTION"`, etc.).
    #[builder(setter(into))]
    pub batch_mode: String,
    /// Write each batch item into its own directory.
    pub use_batch_own_dir: bool,
    /// Write file metadata (author, copyright).
    pub use_metadata: bool,
    /// Forward axis for the exported coordinate system.
    pub axis_forward: DirectionXYZ,
    /// Up axis for the exported coordinate system.
    pub axis_up: DirectionXYZ,
}

impl FbxExporterBuilder {
    /// Builds an [`FbxExporter`] from the current builder state.
    #[must_use]
    pub fn build(&self) -> FbxExporter {
        self.fallible_build().unwrap_or_else(|_| unreachable!())
    }
}

impl Default for FbxExporter {
    fn default() -> Self {
        Self {
            use_selection: false,
            use_visible: false,
            use_active_collection: false,
            global_scale: 1.0,
            apply_unit_scale: true,
            apply_scale_options: "FBX_SCALE_NONE".to_string(),
            use_space_transform: true,
            bake_space_transform: false,
            object_types: std::collections::HashSet::from_iter([
                "ARMATURE".to_string(),
                "CAMERA".to_string(),
                "EMPTY".to_string(),
                "LIGHT".to_string(),
                "MESH".to_string(),
                "OTHER".to_string(),
            ]),
            use_mesh_modifiers: true,
            use_mesh_modifiers_render: true,
            mesh_smooth_type: "OFF".to_string(),
            colors_type: "SRGB".to_string(),
            prioritize_active_color: false,
            use_subsurf: false,
            use_mesh_edges: false,
            use_tspace: false,
            use_triangles: false,
            use_custom_props: false,
            add_leaf_bones: true,
            primary_bone_axis: DirectionXYZ::PosY,
            secondary_bone_axis: DirectionXYZ::PosX,
            use_armature_deform_only: false,
            armature_nodetype: "NULL".to_string(),
            bake_anim: true,
            bake_anim_use_all_bones: true,
            bake_anim_use_nla_strips: true,
            bake_anim_use_all_actions: true,
            bake_anim_force_startend_keying: true,
            bake_anim_step: 1.0,
            bake_anim_simplify_factor: 1.0,
            path_mode: "AUTO".to_string(),
            embed_textures: false,
            batch_mode: "OFF".to_string(),
            use_batch_own_dir: true,
            use_metadata: true,
            axis_forward: DirectionXYZ::PosY,
            axis_up: DirectionXYZ::PosZ,
        }
    }
}

impl BlendExport for FbxExporter {
    const EXTENSIONS: &'static [&'static str] = &["fbx"];

    fn extension(&self) -> &str {
        Self::EXTENSIONS[0]
    }

    fn operator(&self) -> Result<(&'static str, &'static str)> {
        Ok(("export_scene", "fbx"))
    }

    fn to_kwargs<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyDict>> {
        to_kwargs!(
            self,
            py,
            [
                use_selection,
                use_visible,
                use_active_collection,
                global_scale,
                apply_unit_scale,
                apply_scale_options,
                use_space_transform,
                bake_space_transform,
                object_types,
                use_mesh_modifiers,
                use_mesh_modifiers_render,
                mesh_smooth_type,
                colors_type,
                prioritize_active_color,
                use_subsurf,
                use_mesh_edges,
                use_tspace,
                use_triangles,
                use_custom_props,
                add_leaf_bones,
                primary_bone_axis,
                secondary_bone_axis,
                use_armature_deform_only,
                armature_nodetype,
                bake_anim,
                bake_anim_use_all_bones,
                bake_anim_use_nla_strips,
                bake_anim_use_all_actions,
                bake_anim_force_startend_keying,
                bake_anim_step,
                bake_anim_simplify_factor,
                path_mode,
                embed_textures,
                batch_mode,
                use_batch_own_dir,
                use_metadata,
                axis_forward,
                axis_up,
            ]
        )
    }
}

/// <https://docs.blender.org/api/latest/bpy.ops.export_scene.html>
#[allow(missing_docs)] // `IntoBuilder` generates `builder()` which cannot be documented in source
#[derive(Debug, Clone, Builder, IntoBuilder)]
#[builder(default, build_fn(private, name = "fallible_build", error = "BlError"))]
pub struct GltfExporter {
    /// Lighting mode for PBR conversion (`"SPEC"`, `"COMPAT"`, `"RAW"`).
    #[builder(setter(into))]
    pub export_import_convert_lighting_mode: String,
    /// Unique identifier for the glTF generator entry.
    #[builder(setter(into))]
    pub gltf_export_id: String,
    /// Output format: `"GLB"` (binary) or `"GLTF_EMBEDDED"` (JSON with embedded data).
    #[builder(setter(into))]
    pub export_format: String,
    /// Active UI tab at export time (internal; no effect on output).
    #[builder(setter(into))]
    pub ui_tab: String,
    /// Copyright string embedded in the glTF asset metadata.
    #[builder(setter(into))]
    pub export_copyright: String,
    /// Texture image format (`"AUTO"`, `"JPEG"`, `"WEBP"`, `"PNG"`).
    #[builder(setter(into))]
    pub export_image_format: String,
    /// Subdirectory (relative to the export path) for texture files.
    #[builder(setter(into))]
    pub export_texture_dir: String,
    /// JPEG quality for texture compression (0–100).
    pub export_jpeg_quality: u32,
    /// Keep original image files instead of re-encoding them.
    pub export_keep_originals: bool,
    /// Export UV texture coordinates.
    pub export_texcoords: bool,
    /// Export vertex normals.
    pub export_normals: bool,
    /// Enable Draco mesh compression.
    pub export_draco_mesh_compression_enable: bool,
    /// Draco compression level (0–10).
    pub export_draco_mesh_compression_level: u32,
    /// Draco position quantization bits.
    pub export_draco_position_quantization: u32,
    /// Draco normal quantization bits.
    pub export_draco_normal_quantization: u32,
    /// Draco UV quantization bits.
    pub export_draco_texcoord_quantization: u32,
    /// Draco color quantization bits.
    pub export_draco_color_quantization: u32,
    /// Draco generic quantization bits.
    pub export_draco_generic_quantization: u32,
    /// Export tangent vectors.
    pub export_tangents: bool,
    /// Material export mode (`"EXPORT"`, `"PLACEHOLDER"`, `"NONE"`).
    #[builder(setter(into))]
    pub export_materials: String,
    /// Export original PBR specular instead of converting to metallic-roughness.
    pub export_original_specular: bool,
    /// Vertex-color export mode (`"MATERIAL"`, `"ACTIVE"`, `"NONE"`).
    #[builder(setter(into))]
    pub export_vertex_color: String,
    /// Export mesh attributes.
    pub export_attributes: bool,
    /// Export loose mesh edges.
    pub use_mesh_edges: bool,
    /// Export loose mesh vertices.
    pub use_mesh_vertices: bool,
    /// Export cameras.
    pub export_cameras: bool,
    /// Export only selected objects.
    pub use_selection: bool,
    /// Export only visible objects.
    pub use_visible: bool,
    /// Export only renderable objects.
    pub use_renderable: bool,
    /// Export the active collection and all nested collections.
    pub use_active_collection_with_nested: bool,
    /// Export only the active collection.
    pub use_active_collection: bool,
    /// Export the active scene only.
    pub use_active_scene: bool,
    /// Export custom properties as glTF extras.
    pub export_extras: bool,
    /// Export with Y-up convention (glTF standard).
    pub export_yup: bool,
    /// Apply transforms before export.
    pub export_apply: bool,
    /// Export animations.
    pub export_animations: bool,
    /// Limit animation export to the scene frame range.
    pub export_frame_range: bool,
    /// Frame step for animation sampling.
    pub export_frame_step: u32,
    /// Force sampling of all animated values even if keyframed.
    pub export_force_sampling: bool,
    /// Animation export mode (`"ACTIONS"`, `"ACTIVE_ACTIONS"`, `"NLA_TRACKS"`, `"SCENE"`).
    #[builder(setter(into))]
    pub export_animation_mode: String,
    /// Name for the merged animation when exporting NLA strips.
    #[builder(setter(into))]
    pub export_nla_strips_merged_animation_name: String,
    /// Export deform bones only.
    pub export_def_bones: bool,
    /// Flatten bone hierarchy in the exported skin.
    pub export_hierarchy_flatten_bones: bool,
    /// Optimise animation size by removing redundant keyframes.
    pub export_optimize_animation_size: bool,
    /// Keep armature animation even after optimisation.
    pub export_optimize_animation_keep_anim_armature: bool,
    /// Keep object animation even after optimisation.
    pub export_optimize_animation_keep_anim_object: bool,
    /// Behaviour for negative frames (`"SLIDE"` shifts to frame 0, `"CLIP"` drops them).
    #[builder(setter(into))]
    pub export_negative_frame: String,
    /// Slide the animation start to frame 0.
    pub export_anim_slide_to_zero: bool,
    /// Bake animation before export.
    pub export_bake_animation: bool,
    /// Merge all animation data onto a single armature.
    pub export_anim_single_armature: bool,
    /// Reset pose bones to their rest pose before baking.
    pub export_reset_pose_bones: bool,
    /// Export the object at its current frame position rather than rest pose.
    pub export_current_frame: bool,
    /// Export the armature in its rest position.
    pub export_rest_position_armature: bool,
    /// Split scene animations per object.
    pub export_anim_scene_split_object: bool,
    /// Export skin (armature) data.
    pub export_skins: bool,
    /// Export all bone influences, not just the top 4.
    pub export_all_influences: bool,
    /// Export shape key (morph target) data.
    pub export_morph: bool,
    /// Export normals for morph targets.
    pub export_morph_normal: bool,
    /// Export tangents for morph targets.
    pub export_morph_tangent: bool,
    /// Export shape key animation.
    pub export_morph_animation: bool,
    /// Reset shape key data to zero after export.
    pub export_morph_reset_sk_data: bool,
    /// Export lights using the `KHR_lights_punctual` extension.
    pub export_lights: bool,
    /// Export NLA strips as separate animations.
    pub export_nla_strips: bool,
    /// Persist the export settings to the blend file.
    pub will_save_settings: bool,
}

impl GltfExporterBuilder {
    /// Builds a [`GltfExporter`] from the current builder state.
    #[must_use]
    pub fn build(&self) -> GltfExporter {
        self.fallible_build().unwrap_or_else(|_| unreachable!())
    }
}

impl Default for GltfExporter {
    fn default() -> Self {
        Self {
            export_import_convert_lighting_mode: "SPEC".to_string(),
            gltf_export_id: String::new(),
            export_format: "GLB".to_string(),
            ui_tab: "GENERAL".to_string(),
            export_copyright: String::new(),
            export_image_format: "AUTO".to_string(),
            export_texture_dir: String::new(),
            export_jpeg_quality: 75,
            export_keep_originals: false,
            export_texcoords: true,
            export_normals: true,
            export_draco_mesh_compression_enable: false,
            export_draco_mesh_compression_level: 6,
            export_draco_position_quantization: 14,
            export_draco_normal_quantization: 10,
            export_draco_texcoord_quantization: 12,
            export_draco_color_quantization: 10,
            export_draco_generic_quantization: 12,
            export_tangents: false,
            export_materials: "EXPORT".to_string(),
            export_original_specular: false,
            export_vertex_color: "MATERIAL".to_string(),
            export_attributes: false,
            use_mesh_edges: false,
            use_mesh_vertices: false,
            export_cameras: false,
            use_selection: false,
            use_visible: false,
            use_renderable: false,
            use_active_collection_with_nested: true,
            use_active_collection: false,
            use_active_scene: false,
            export_extras: false,
            export_yup: true,
            export_apply: true,
            export_animations: true,
            export_frame_range: false,
            export_frame_step: 1,
            export_force_sampling: true,
            export_animation_mode: "ACTIONS".to_string(),
            export_nla_strips_merged_animation_name: "Animation".to_string(),
            export_def_bones: false,
            export_hierarchy_flatten_bones: false,
            export_optimize_animation_size: true,
            export_optimize_animation_keep_anim_armature: true,
            export_optimize_animation_keep_anim_object: false,
            export_negative_frame: "SLIDE".to_string(),
            export_anim_slide_to_zero: false,
            export_bake_animation: false,
            export_anim_single_armature: true,
            export_reset_pose_bones: true,
            export_current_frame: false,
            export_rest_position_armature: true,
            export_anim_scene_split_object: true,
            export_skins: true,
            export_all_influences: false,
            export_morph: true,
            export_morph_normal: true,
            export_morph_tangent: false,
            export_morph_animation: true,
            export_morph_reset_sk_data: true,
            export_lights: false,
            export_nla_strips: true,
            will_save_settings: false,
        }
    }
}

impl BlendExport for GltfExporter {
    const EXTENSIONS: &'static [&'static str] = &["gltf", "glb"];

    fn extension(&self) -> &str {
        match self.export_format.to_uppercase().as_str() {
            "GLB" => "glb",
            _ => "gltf",
        }
    }

    fn operator(&self) -> Result<(&'static str, &'static str)> {
        Ok(("export_scene", "gltf"))
    }

    fn to_kwargs<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyDict>> {
        to_kwargs!(
            self,
            py,
            [
                export_import_convert_lighting_mode,
                gltf_export_id,
                export_format,
                ui_tab,
                export_copyright,
                export_image_format,
                export_texture_dir,
                export_jpeg_quality,
                export_keep_originals,
                export_texcoords,
                export_normals,
                export_draco_mesh_compression_enable,
                export_draco_mesh_compression_level,
                export_draco_position_quantization,
                export_draco_normal_quantization,
                export_draco_texcoord_quantization,
                export_draco_color_quantization,
                export_draco_generic_quantization,
                export_tangents,
                export_materials,
                export_original_specular,
                export_vertex_color,
                export_attributes,
                use_mesh_edges,
                use_mesh_vertices,
                export_cameras,
                use_selection,
                use_visible,
                use_renderable,
                use_active_collection_with_nested,
                use_active_collection,
                use_active_scene,
                export_extras,
                export_yup,
                export_apply,
                export_animations,
                export_frame_range,
                export_frame_step,
                export_force_sampling,
                export_animation_mode,
                export_nla_strips_merged_animation_name,
                export_def_bones,
                export_hierarchy_flatten_bones,
                export_optimize_animation_size,
                export_optimize_animation_keep_anim_armature,
                export_optimize_animation_keep_anim_object,
                export_negative_frame,
                export_anim_slide_to_zero,
                export_bake_animation,
                export_anim_single_armature,
                export_reset_pose_bones,
                export_current_frame,
                export_rest_position_armature,
                export_anim_scene_split_object,
                export_skins,
                export_all_influences,
                export_morph,
                export_morph_normal,
                export_morph_tangent,
                export_morph_animation,
                export_morph_reset_sk_data,
                export_lights,
                export_nla_strips,
                will_save_settings,
            ]
        )
    }
}

/// <https://docs.blender.org/api/latest/bpy.ops.export_scene.html>
#[allow(missing_docs)] // `IntoBuilder` generates `builder()` which cannot be documented in source
#[derive(Debug, Clone, Builder, IntoBuilder)]
#[builder(default, build_fn(private, name = "fallible_build", error = "BlError"))]
pub struct ObjExporter {
    /// Export only selected objects.
    pub export_selected_objects: bool,
    /// Export animation (one OBJ file per frame).
    pub export_animation: bool,
    /// First frame of the animation export range.
    pub start_frame: i32,
    /// Last frame of the animation export range.
    pub end_frame: i32,
    /// Apply mesh modifiers before export.
    pub apply_modifiers: bool,
    /// Apply the object transform to the exported geometry.
    pub apply_transform: bool,
    /// Dependency-graph evaluation mode (`"DAG_EVAL_RENDER"` or `"DAG_EVAL_VIEWPORT"`).
    #[builder(setter(into))]
    pub export_eval_mode: String,
    /// Export UV texture coordinates.
    pub export_uv: bool,
    /// Export vertex normals.
    pub export_normals: bool,
    /// Export vertex colors.
    pub export_colors: bool,
    /// Export materials and write a companion `.mtl` file.
    pub export_materials: bool,
    /// Write PBR extension properties to the `.mtl` file.
    pub export_pbr_extensions: bool,
    /// How to write texture paths in the `.mtl` file.
    #[builder(setter(into))]
    pub path_mode: String,
    /// Triangulate meshes before export.
    pub export_triangulated_mesh: bool,
    /// Export NURBS curves as OBJ NURBS.
    pub export_curves_as_nurbs: bool,
    /// Write object group records.
    pub export_object_groups: bool,
    /// Write per-material group records.
    pub export_material_groups: bool,
    /// Write vertex group records.
    pub export_vertex_groups: bool,
    /// Write smooth-group records.
    pub export_smooth_groups: bool,
    /// Use bitflags to encode smooth groups.
    pub smooth_group_bitflags: bool,
    /// Global scale factor.
    pub global_scale: f32,
    /// Forward axis for the exported coordinate system.
    pub forward_axis: DirectionXYZ,
    /// Up axis for the exported coordinate system.
    pub up_axis: DirectionXYZ,
}

impl ObjExporterBuilder {
    /// Builds an [`ObjExporter`] from the current builder state.
    #[must_use]
    pub fn build(&self) -> ObjExporter {
        self.fallible_build().unwrap_or_else(|_| unreachable!())
    }
}

impl Default for ObjExporter {
    fn default() -> Self {
        Self {
            export_selected_objects: false,
            export_animation: false,
            start_frame: -2_147_483_648,
            end_frame: 2_147_483_647,
            apply_modifiers: true,
            apply_transform: false,
            export_eval_mode: "DAG_EVAL_VIEWPORT".to_string(),
            export_uv: true,
            export_normals: true,
            export_colors: false,
            export_materials: true,
            export_pbr_extensions: false,
            path_mode: "AUTO".to_string(),
            export_triangulated_mesh: false,
            export_curves_as_nurbs: false,
            export_object_groups: false,
            export_material_groups: false,
            export_vertex_groups: false,
            export_smooth_groups: false,
            smooth_group_bitflags: false,
            global_scale: 1.0,
            forward_axis: DirectionXYZ::PosY,
            up_axis: DirectionXYZ::PosZ,
        }
    }
}

impl BlendExport for ObjExporter {
    const EXTENSIONS: &'static [&'static str] = &["obj"];

    fn extension(&self) -> &str {
        Self::EXTENSIONS[0]
    }

    fn operator(&self) -> Result<(&'static str, &'static str)> {
        Ok(("wm", "obj_export"))
    }

    fn to_kwargs<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyDict>> {
        let dict = to_kwargs!(
            self,
            py,
            [
                export_selected_objects,
                export_animation,
                start_frame,
                end_frame,
                apply_modifiers,
                apply_transform,
                export_eval_mode,
                export_uv,
                export_normals,
                export_colors,
                export_materials,
                export_pbr_extensions,
                path_mode,
                export_triangulated_mesh,
                export_curves_as_nurbs,
                export_object_groups,
                export_material_groups,
                export_vertex_groups,
                export_smooth_groups,
                smooth_group_bitflags,
                global_scale,
            ]
        )?;
        dict.set_item(
            intern!(py, "forward_axis"),
            self.forward_axis.as_axis_enum(),
        )?;
        dict.set_item(intern!(py, "up_axis"), self.up_axis.as_axis_enum())?;
        Ok(dict)
    }
}

/// <https://docs.blender.org/api/latest/bpy.ops.export_mesh.html>
#[allow(missing_docs)] // `IntoBuilder` generates `builder()` which cannot be documented in source
#[derive(Debug, Clone, Builder, IntoBuilder)]
#[builder(default, build_fn(private, name = "fallible_build", error = "BlError"))]
pub struct PlyExporter {
    /// Write in ASCII format; binary format is used when `false`.
    pub ascii_format: bool,
    /// Export only selected objects.
    pub export_selected_objects: bool,
    /// Apply mesh modifiers before export.
    pub apply_modifiers: bool,
    /// Export UV texture coordinates.
    pub export_uv: bool,
    /// Export vertex normals.
    pub export_normals: bool,
    /// Vertex-color layer to export (`"SRGB"`, `"LINEAR"`, `"NONE"`).
    #[builder(setter(into))]
    pub export_colors: String,
    /// Export custom mesh attributes.
    pub export_attributes: bool,
    /// Triangulate meshes before export.
    pub export_triangulated_mesh: bool,
    /// Global scale factor.
    pub global_scale: f32,
    /// Forward axis for the exported coordinate system.
    pub forward_axis: DirectionXYZ,
    /// Up axis for the exported coordinate system.
    pub up_axis: DirectionXYZ,
}

impl PlyExporterBuilder {
    /// Builds a [`PlyExporter`] from the current builder state.
    #[must_use]
    pub fn build(&self) -> PlyExporter {
        self.fallible_build().unwrap_or_else(|_| unreachable!())
    }
}

impl Default for PlyExporter {
    fn default() -> Self {
        Self {
            ascii_format: false,
            export_selected_objects: false,
            apply_modifiers: true,
            export_uv: true,
            export_normals: true,
            export_colors: "SRGB".to_string(),
            export_attributes: true,
            export_triangulated_mesh: false,
            global_scale: 1.0,
            forward_axis: DirectionXYZ::PosY,
            up_axis: DirectionXYZ::PosZ,
        }
    }
}

impl BlendExport for PlyExporter {
    const EXTENSIONS: &'static [&'static str] = &["ply"];

    fn extension(&self) -> &str {
        Self::EXTENSIONS[0]
    }

    fn operator(&self) -> Result<(&'static str, &'static str)> {
        Ok(("wm", "ply_export"))
    }

    fn to_kwargs<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyDict>> {
        let dict = to_kwargs!(
            self,
            py,
            [
                ascii_format,
                export_selected_objects,
                apply_modifiers,
                export_uv,
                export_normals,
                export_colors,
                export_attributes,
                export_triangulated_mesh,
                global_scale,
            ]
        )?;
        dict.set_item(
            intern!(py, "forward_axis"),
            self.forward_axis.as_axis_enum(),
        )?;
        dict.set_item(intern!(py, "up_axis"), self.up_axis.as_axis_enum())?;
        Ok(dict)
    }
}

/// <https://docs.blender.org/api/latest/bpy.ops.export_mesh.html>
#[allow(missing_docs)] // `IntoBuilder` generates `builder()` which cannot be documented in source
#[derive(Debug, Clone, Builder, IntoBuilder)]
#[builder(default, build_fn(private, name = "fallible_build", error = "BlError"))]
pub struct StlExporter {
    /// Export only selected objects.
    pub export_selected_objects: bool,
    /// Global scale factor.
    pub global_scale: f32,
    /// Apply the scene unit scale to geometry before export.
    pub use_scene_unit: bool,
    /// Write in ASCII format; binary STL is used when `false`.
    pub ascii_format: bool,
    /// Write each object to a separate file.
    pub use_batch: bool,
    /// Apply mesh modifiers before export.
    pub apply_modifiers: bool,
    /// Dependency-graph evaluation mode (`"DAG_EVAL_RENDER"` or `"DAG_EVAL_VIEWPORT"`).
    #[builder(setter(into))]
    pub evaluation_mode: String,
    /// Forward axis for the exported coordinate system.
    pub forward_axis: DirectionXYZ,
    /// Up axis for the exported coordinate system.
    pub up_axis: DirectionXYZ,
}

impl StlExporterBuilder {
    /// Builds an [`StlExporter`] from the current builder state.
    #[must_use]
    pub fn build(&self) -> StlExporter {
        self.fallible_build().unwrap_or_else(|_| unreachable!())
    }
}

impl Default for StlExporter {
    fn default() -> Self {
        Self {
            export_selected_objects: false,
            global_scale: 1.0,
            use_scene_unit: false,
            ascii_format: false,
            use_batch: false,
            apply_modifiers: true,
            evaluation_mode: "DAG_EVAL_VIEWPORT".to_string(),
            forward_axis: DirectionXYZ::PosY,
            up_axis: DirectionXYZ::PosZ,
        }
    }
}

impl BlendExport for StlExporter {
    const EXTENSIONS: &'static [&'static str] = &["stl"];

    fn extension(&self) -> &str {
        Self::EXTENSIONS[0]
    }

    fn operator(&self) -> Result<(&'static str, &'static str)> {
        Ok(("wm", "stl_export"))
    }

    fn to_kwargs<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyDict>> {
        let dict = to_kwargs!(
            self,
            py,
            [
                export_selected_objects,
                global_scale,
                use_scene_unit,
                ascii_format,
                use_batch,
                apply_modifiers,
                evaluation_mode,
            ]
        )?;
        dict.set_item(
            intern!(py, "forward_axis"),
            self.forward_axis.as_axis_enum(),
        )?;
        dict.set_item(intern!(py, "up_axis"), self.up_axis.as_axis_enum())?;
        Ok(dict)
    }
}

/// <https://docs.blender.org/api/latest/bpy.ops.wm.html>
#[allow(missing_docs)] // `IntoBuilder` generates `builder()` which cannot be documented in source
#[derive(Debug, Clone, Builder, IntoBuilder)]
#[builder(default, build_fn(private, name = "fallible_build", error = "BlError"))]
pub struct UsdExporter {
    /// Export only selected objects.
    pub selected_objects_only: bool,
    /// Export animation.
    pub export_animation: bool,
    /// Export hair (particle systems as curves).
    pub export_hair: bool,
    /// Export UV maps.
    pub export_uvmaps: bool,
    /// Export vertex normals.
    pub export_normals: bool,
    /// Export materials.
    pub export_materials: bool,
    /// Use USD instance proxies for instanced objects.
    pub use_instancing: bool,
    /// Dependency-graph evaluation mode (`"RENDER"` or `"VIEWPORT"`).
    #[builder(setter(into))]
    pub evaluation_mode: String,
    /// Generate a `UsdPreviewSurface` from each material.
    pub generate_preview_surface: bool,
    /// Texture export mode (`"NEW"`, `"COPY"`, `"REFERENCE"`).
    #[builder(setter(into))]
    pub export_textures_mode: String,
    /// Overwrite existing texture files.
    pub overwrite_textures: bool,
    /// USD prim path for the root of the exported hierarchy (empty = default).
    #[builder(setter(into))]
    pub root_prim_path: String,
}

impl UsdExporterBuilder {
    /// Builds a [`UsdExporter`] from the current builder state.
    #[must_use]
    pub fn build(&self) -> UsdExporter {
        self.fallible_build().unwrap_or_else(|_| unreachable!())
    }
}

impl Default for UsdExporter {
    fn default() -> Self {
        Self {
            selected_objects_only: false,
            export_animation: false,
            export_hair: false,
            export_uvmaps: true,
            export_normals: true,
            export_materials: true,
            use_instancing: false,
            evaluation_mode: "RENDER".to_string(),
            generate_preview_surface: true,
            export_textures_mode: "NEW".to_string(),
            overwrite_textures: false,
            root_prim_path: String::new(),
        }
    }
}

impl BlendExport for UsdExporter {
    const EXTENSIONS: &'static [&'static str] = &["usd", "usda", "usdc", "usdz"];

    fn extension(&self) -> &str {
        Self::EXTENSIONS[0]
    }

    fn operator(&self) -> Result<(&'static str, &'static str)> {
        Ok(("wm", "usd_export"))
    }

    fn to_kwargs<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyDict>> {
        to_kwargs!(
            self,
            py,
            [
                selected_objects_only,
                export_animation,
                export_hair,
                export_uvmaps,
                export_normals,
                export_materials,
                use_instancing,
                evaluation_mode,
                generate_preview_surface,
                export_textures_mode,
                overwrite_textures,
                root_prim_path,
            ]
        )
    }
}

/// <https://docs.blender.org/api/latest/bpy.ops.export_scene.html>
#[allow(missing_docs)] // `IntoBuilder` generates `builder()` which cannot be documented in source
#[derive(Debug, Clone, Builder, IntoBuilder)]
#[builder(default, build_fn(private, name = "fallible_build", error = "BlError"))]
pub struct X3dExporter {
    /// Export only selected objects.
    pub use_selection: bool,
    /// Apply mesh modifiers before export.
    pub use_mesh_modifiers: bool,
    /// Triangulate meshes before export.
    pub use_triangulate: bool,
    /// Export vertex normals.
    pub use_normals: bool,
    /// Compress the output file (X3DZ format).
    pub use_compress: bool,
    /// Write the scene hierarchy.
    pub use_hierarchy: bool,
    /// Decorate node names with type prefixes.
    pub name_decorations: bool,
    /// Use the H3D profile.
    pub use_h3d: bool,
    /// Global scale factor.
    pub global_scale: f32,
    /// How to write paths in the exported file.
    #[builder(setter(into))]
    pub path_mode: String,
    /// Forward axis for the exported coordinate system.
    pub axis_forward: DirectionXYZ,
    /// Up axis for the exported coordinate system.
    pub axis_up: DirectionXYZ,
}

impl X3dExporterBuilder {
    /// Builds an [`X3dExporter`] from the current builder state.
    #[must_use]
    pub fn build(&self) -> X3dExporter {
        self.fallible_build().unwrap_or_else(|_| unreachable!())
    }
}

impl Default for X3dExporter {
    fn default() -> Self {
        Self {
            use_selection: false,
            use_mesh_modifiers: true,
            use_triangulate: false,
            use_normals: false,
            use_compress: false,
            use_hierarchy: true,
            name_decorations: true,
            use_h3d: false,
            global_scale: 1.0,
            path_mode: "AUTO".to_string(),
            axis_forward: DirectionXYZ::PosY,
            axis_up: DirectionXYZ::PosZ,
        }
    }
}

impl BlendExport for X3dExporter {
    const EXTENSIONS: &'static [&'static str] = &["x3d"];

    fn extension(&self) -> &str {
        Self::EXTENSIONS[0]
    }

    fn operator(&self) -> Result<(&'static str, &'static str)> {
        // TODO(port): X3D export was removed in Blender 5.2 (no operator exists).
        Err(BlError::ValueError(
            "X3D (.x3d) export is not supported in Blender 5.2".to_string(),
        ))
    }

    fn to_kwargs<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyDict>> {
        Ok(PyDict::new(py))
    }
}
