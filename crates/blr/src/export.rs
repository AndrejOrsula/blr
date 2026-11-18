//! Utilities for exporting models and scenes.

use crate::domain::{OperatorArguments, OperatorId, OperatorRequest};
use crate::enums::{
    AlembicNgonMethod, AlembicQuadMethod, AxisEnum, DependencyGraphEvaluationMode, DirectionXYZ,
    ExportPathMode, FbxApplyScaleMode, FbxArmatureNodeType, FbxBatchMode, FbxMeshSmoothMode,
    FbxObjectType, GltfAnimationMode, GltfFormat, GltfImageFormat, GltfLightingMode,
    GltfMaterialMode, GltfNegativeFrameMode, GltfUiTab, GltfVertexColorMode, SceneEvaluationMode,
    UsdTextureExportMode, VertexColorMode,
};
use crate::error::BlError;
use crate::macros::{enum_wrap_inner_fn, into_builder, operator_config};
use crate::result::Result;
use crate::runtime::{BlenderOperatorExecutor, OperatorExecutor, SessionAccess};
use crate::{bpy, error};
use derive_builder::Builder;
use pyo3::prelude::{Bound, Python};
use pyo3::types::PyDict;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// A validated export: the effective output path and the operator request that writes it.
#[derive(Clone, Debug, PartialEq)]
pub struct ExportRequest {
    /// The normalized path the export writes; the request carries it as its `filepath` argument.
    pub filepath: PathBuf,
    /// The wire-neutral operator request.
    pub request: OperatorRequest,
}

/// Common interface for all Blender export formats.
///
/// Each concrete exporter implements this trait, which is then used by [`BlendExporter`] and
/// [`crate::BlendProject`] to dispatch to the correct Blender operator.
///
/// Custom 0.2 implementations provide a typed [`OperatorId`] from [`operator`](Self::operator)
/// and wire-neutral [`OperatorArguments`] from
/// [`operator_arguments`](Self::operator_arguments). This replaces the 0.1 operator tuple and
/// direct `to_kwargs` requirements; [`to_kwargs_raw`](Self::to_kwargs_raw) remains the raw bridge.
pub trait BlendExport: Sized {
    /// File extensions recognized by this exporter (lowercase, without the leading dot).
    const EXTENSIONS: &'static [&'static str];

    /// Returns the canonical file extension for this exporter (e.g. `"abc"`, `"fbx"`).
    fn extension(&self) -> &str;

    /// The Blender operator identity, or an error for formats with no Blender 5.2 operator.
    ///
    /// # Errors
    ///
    /// Returns an error, [`BlError::ValueError`] for the built-in exporters, when the format has
    /// no Blender 5.2 operator (COLLADA and X3D).
    fn operator(&self) -> Result<OperatorId>;

    /// Builds wire-neutral operator arguments (operator-level fields only; `filepath` is appended
    /// by [`operator_request`](Self::operator_request)).
    fn operator_arguments(&self) -> OperatorArguments;

    /// Validates configuration constraints that cannot be represented by field types.
    ///
    /// Finite Blender enum fields are typed and need no runtime validation. The default accepts
    /// configurations with no additional constraints; concrete exporters override this for
    /// remaining numeric or cross-field checks. Builders and request creation share this check.
    ///
    /// # Errors
    ///
    /// Returns an error when the configuration violates a constraint that its field types cannot
    /// express. The default implementation never fails.
    fn validate(&self) -> Result<()> {
        Ok(())
    }

    /// Converts this configuration to raw Python kwargs using the production wire adapter.
    ///
    /// Prefer [`operator_arguments`](Self::operator_arguments) or
    /// [`operator_request`](Self::operator_request) in domain and test code. This compatibility
    /// bridge keeps direct kwargs inspection available at the explicitly raw `PyO3` edge.
    ///
    /// # Errors
    ///
    /// Returns an error if [`validate`](Self::validate) rejects the configuration, if a path
    /// argument is not valid UTF-8 ([`BlError::ValueError`]), or if inserting a value into the
    /// Python dictionary raises.
    fn to_kwargs_raw<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyDict>> {
        self.validate()?;
        bpy::arguments_to_kwargs(py, &self.operator_arguments())
    }

    /// Validates and normalizes `filepath`, returning its effective path with an inspectable,
    /// wire-neutral operator request.
    ///
    /// # Errors
    ///
    /// Returns an error if [`validate`](Self::validate) rejects the configuration, if
    /// [`check_export_filepath`](Self::check_export_filepath) rejects `filepath`, or if the format
    /// has no Blender 5.2 [`operator`](Self::operator).
    fn operator_request(&self, filepath: impl AsRef<Path>) -> Result<ExportRequest> {
        self.validate()?;
        let filepath = self.check_export_filepath(filepath)?;
        let mut arguments = self.operator_arguments();
        let _ = arguments.insert("filepath", filepath.clone());
        Ok(ExportRequest {
            request: OperatorRequest::new(self.operator()?, arguments),
            filepath,
        })
    }

    /// Exports through an injected executor.
    ///
    /// This is the extension seam for recording, policy, test, and alternate runtime adapters.
    /// Configuration, filepath, and production-adapter preflight failures are ordinary errors.
    /// Once an executor may have attempted the operator, adapter and rejected-status failures
    /// are reported as [`BlError::PartialMutation`] because the output state is uncertain.
    ///
    /// # Errors
    ///
    /// Returns [`operator_request`](Self::operator_request) errors and preflight adapter errors
    /// unchanged. Adapter failures after dispatch, and outcomes other than `FINISHED`, are
    /// returned as [`BlError::PartialMutation`].
    fn export_with(
        &self,
        executor: &mut dyn OperatorExecutor,
        filepath: impl AsRef<Path>,
    ) -> Result<PathBuf> {
        let ExportRequest { filepath, request } = self.operator_request(filepath)?;
        let operator = request.operator();
        let span = tracing::info_span!(
            "blr.asset.export",
            bpy_module = operator.module(),
            bpy_operator = operator.name(),
        );
        let _entered = span.enter();
        let outcome = executor
            .execute(&request)
            .map_err(|error| error::operator_execution_error("asset export", error))?;
        outcome
            .require_finished()
            .map_err(|error| BlError::PartialMutation {
                operation: "asset export",
                completed_steps: 0,
                source: Box::new(BlError::OperatorOutcome(error)),
            })?;
        tracing::info!(statuses = ?outcome.statuses(), "asset export completed");
        Ok(filepath)
    }

    /// Exports the current scene to `filepath` using this exporter's configuration.
    ///
    /// If `filepath` has no extension, the canonical extension is appended automatically.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`export_with`](Self::export_with) using the production
    /// Blender executor; Python exceptions raised by the `bpy` export operator are propagated.
    fn export(&self, access: SessionAccess<'_, '_>, filepath: impl AsRef<Path>) -> Result<PathBuf> {
        let mut executor = BlenderOperatorExecutor::new(access);
        self.export_with(&mut executor, filepath)
    }

    /// Validates and normalises `filepath`; called internally by [`export`](Self::export).
    ///
    /// If the path has no extension the canonical one is appended.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if the path is empty, is a directory, or has an extension
    /// that is not valid UTF-8 or not in [`EXTENSIONS`](Self::EXTENSIONS).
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
                // Family membership (not an exact match against `self.extension()`): formats like
                // USD select an ASCII/binary/zip sub-format *from* the extension, so every
                // extension in `EXTENSIONS` is a legitimate target for the same exporter.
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
#[derive(Clone, Debug)]
#[non_exhaustive]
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
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if the extension is missing, is not valid UTF-8, does not
    /// map to an export format, or names a format with no Blender 5.2 exporter (COLLADA, X3D).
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
                    ext if DaeExporter::EXTENSIONS.contains(&ext) => Err(BlError::ValueError(
                        "COLLADA export is unavailable in Blender 5.2".to_owned(),
                    )),
                    ext if FbxExporter::EXTENSIONS.contains(&ext) => {
                        Ok(Self::Fbx(FbxExporter::default()))
                    }
                    ext if GltfExporter::EXTENSIONS.contains(&ext) => {
                        let exporter = match ext {
                            "gltf" => GltfExporter::builder()
                                .export_format(GltfFormat::Separate)
                                .build()?,
                            "glb" => GltfExporter::builder()
                                .export_format(GltfFormat::Glb)
                                .build()?,
                            _ => {
                                return Err(BlError::ValueError(format!(
                                    "Invalid glTF export extension: '{ext}'"
                                )));
                            }
                        };
                        Ok(Self::Gltf(exporter))
                    }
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
                    ext if X3dExporter::EXTENSIONS.contains(&ext) => Err(BlError::ValueError(
                        "X3D export is unavailable in Blender 5.2".to_owned(),
                    )),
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
            /// Validates `filepath` and builds a wire-neutral request for the wrapped exporter.
            ///
            /// # Errors
            ///
            /// Returns the wrapped exporter's [`BlendExport::operator_request`] error unchanged.
            pub fn operator_request(
                &self,
                filepath: impl AsRef<Path>
            ) -> Result<ExportRequest>
        }
        for [
            Self::Abc, Self::Dae, Self::Fbx, Self::Gltf, Self::Obj,
            Self::Ply, Self::Stl, Self::Usd, Self::X3d,
        ]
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
            ///
            /// # Errors
            ///
            /// Returns the wrapped exporter's [`BlendExport::export`] error unchanged.
            pub fn export(
                &self,
                access: SessionAccess<'_, '_>,
                filepath: impl AsRef<Path>
            ) -> Result<PathBuf>
        }
        for [
            Self::Abc, Self::Dae, Self::Fbx, Self::Gltf, Self::Obj,
            Self::Ply, Self::Stl, Self::Usd, Self::X3d,
        ]
    }

    enum_wrap_inner_fn! {
        {
            /// Exports through `executor`, dispatching to the wrapped exporter.
            ///
            /// # Errors
            ///
            /// Returns the wrapped exporter's [`BlendExport::export_with`] error unchanged.
            pub fn export_with(
                &self,
                executor: &mut dyn OperatorExecutor,
                filepath: impl AsRef<Path>
            ) -> Result<PathBuf>
        }
        for [
            Self::Abc, Self::Dae, Self::Fbx, Self::Gltf, Self::Obj,
            Self::Ply, Self::Stl, Self::Usd, Self::X3d,
        ]
    }
}

operator_config! {
#[into_builder(AbcExporterBuilder)]
/// <https://docs.blender.org/api/latest/bpy.ops.wm.html>
#[derive(Debug, Clone, Builder)]
#[builder(default, build_fn(private, name = "fallible_build", error = "BlError"))]
pub struct AbcExporter {
    /// First frame to export; pass `i32::MIN` to inherit the scene start frame.
    pub start: i32,
    /// Last frame to export; pass `i32::MIN` to inherit the scene end frame (Blender's
    /// `alembic_export` uses the same `INT_MIN` sentinel for both frame bounds, which is why
    /// [`AbcExporter::default`] leaves both at `i32::MIN`).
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
    /// Quad triangulation method.
    pub quad_method: AlembicQuadMethod,
    /// N-gon triangulation method.
    pub ngon_method: AlembicNgonMethod,
    /// Export hair particle systems.
    pub export_hair: bool,
    /// Export particle systems.
    pub export_particles: bool,
    /// Export custom (ID) properties.
    pub export_custom_properties: bool,
    /// Run the export as a background job.
    pub as_background_job: bool,
    /// Scene evaluation mode.
    pub evaluation_mode: SceneEvaluationMode,
    /// Initialise the export frame range from the scene range.
    pub init_scene_frame_range: bool,
}
}

impl AbcExporterBuilder {
    /// Builds an [`AbcExporter`] from the current builder state.
    ///
    /// # Errors
    ///
    /// Returns an error if the generated builder cannot fill a field or if
    /// [`BlendExport::validate`] rejects the configuration.
    pub fn build(&self) -> Result<AbcExporter> {
        let exporter = self.fallible_build()?;
        exporter.validate()?;
        Ok(exporter)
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
            quad_method: AlembicQuadMethod::ShortestDiagonal,
            ngon_method: AlembicNgonMethod::Beauty,
            export_hair: true,
            export_particles: true,
            export_custom_properties: true,
            as_background_job: false,
            evaluation_mode: SceneEvaluationMode::Render,
            init_scene_frame_range: true,
        }
    }
}

impl BlendExport for AbcExporter {
    const EXTENSIONS: &'static [&'static str] = &["abc"];

    fn extension(&self) -> &str {
        Self::EXTENSIONS[0]
    }

    fn operator(&self) -> Result<OperatorId> {
        Ok(OperatorId::new("wm", "alembic_export"))
    }

    fn operator_arguments(&self) -> OperatorArguments {
        self.build_arguments()
    }
}

into_builder! {
#[into_builder(DaeExporterBuilder)]
/// <https://docs.blender.org/api/latest/bpy.ops.wm.html>
#[derive(Debug, Clone, Builder)]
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
    /// Export for `OpenSim`.
    pub open_sim: bool,
    /// Limit floating-point precision to 6 decimal places.
    pub limit_precision: bool,
    /// Export bind-pose information.
    pub keep_bind_info: bool,
}
}

impl DaeExporterBuilder {
    /// Builds a [`DaeExporter`] from the current builder state.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::BuilderUninitializedFieldError`] if the generated builder cannot fill a
    /// field; every field falls back to the exporter's [`Default`] value.
    pub fn build(&self) -> Result<DaeExporter> {
        self.fallible_build()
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

    fn operator(&self) -> Result<OperatorId> {
        // Legacy compatibility: COLLADA (.dae) export was removed in Blender 5.2 (no operator exists).
        Err(BlError::ValueError(
            "COLLADA (.dae) export is not supported in Blender 5.2".to_string(),
        ))
    }

    fn operator_arguments(&self) -> OperatorArguments {
        // COLLADA has no Blender 5.2 operator (`operator()` errors before this is
        // reached), so no operator kwargs exist to emit. The legacy 2.x COLLADA fields
        // are intentionally not serialized for an operator that no longer exists.
        OperatorArguments::new()
    }
}

operator_config! {
#[into_builder(FbxExporterBuilder)]
/// <https://docs.blender.org/api/latest/bpy.ops.export_scene.html>
#[derive(Debug, Clone, Builder)]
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
    /// Scale application policy.
    pub apply_scale_options: FbxApplyScaleMode,
    /// Apply a space transform to make the FBX axis match Blender.
    pub use_space_transform: bool,
    /// Bake the space transform into the FBX data.
    pub bake_space_transform: bool,
    /// Object types to export.
    pub object_types: HashSet<FbxObjectType>,
    /// Apply mesh modifiers before export.
    pub use_mesh_modifiers: bool,
    /// Use render-level modifier settings.
    pub use_mesh_modifiers_render: bool,
    /// Mesh smoothing export mode.
    pub mesh_smooth_type: FbxMeshSmoothMode,
    /// Vertex-color layer type to export.
    pub colors_type: VertexColorMode,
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
    /// FBX node type for armatures.
    pub armature_nodetype: FbxArmatureNodeType,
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
    /// How to write paths in the file.
    pub path_mode: ExportPathMode,
    /// Copy and embed textures into the FBX file.
    pub embed_textures: bool,
    /// Batch export mode.
    pub batch_mode: FbxBatchMode,
    /// Write each batch item into its own directory.
    pub use_batch_own_dir: bool,
    /// Write file metadata (author, copyright).
    pub use_metadata: bool,
    /// Forward axis for the exported coordinate system.
    pub axis_forward: DirectionXYZ,
    /// Up axis for the exported coordinate system.
    pub axis_up: DirectionXYZ,
}
}

impl FbxExporterBuilder {
    /// Builds an [`FbxExporter`] from the current builder state.
    ///
    /// # Errors
    ///
    /// Returns an error if the generated builder cannot fill a field or if
    /// [`BlendExport::validate`] rejects the configuration.
    pub fn build(&self) -> Result<FbxExporter> {
        let exporter = self.fallible_build()?;
        exporter.validate()?;
        Ok(exporter)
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
            apply_scale_options: FbxApplyScaleMode::None,
            use_space_transform: true,
            bake_space_transform: false,
            object_types: HashSet::from_iter([
                FbxObjectType::Armature,
                FbxObjectType::Camera,
                FbxObjectType::Empty,
                FbxObjectType::Light,
                FbxObjectType::Mesh,
                FbxObjectType::Other,
            ]),
            use_mesh_modifiers: true,
            use_mesh_modifiers_render: true,
            mesh_smooth_type: FbxMeshSmoothMode::Off,
            colors_type: VertexColorMode::Srgb,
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
            armature_nodetype: FbxArmatureNodeType::Null,
            bake_anim: true,
            bake_anim_use_all_bones: true,
            bake_anim_use_nla_strips: true,
            bake_anim_use_all_actions: true,
            bake_anim_force_startend_keying: true,
            bake_anim_step: 1.0,
            bake_anim_simplify_factor: 1.0,
            path_mode: ExportPathMode::Auto,
            embed_textures: false,
            batch_mode: FbxBatchMode::Off,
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

    fn operator(&self) -> Result<OperatorId> {
        Ok(OperatorId::new("export_scene", "fbx"))
    }

    fn operator_arguments(&self) -> OperatorArguments {
        self.build_arguments()
    }
}

operator_config! {
#[into_builder(GltfExporterBuilder)]
/// <https://docs.blender.org/api/latest/bpy.ops.export_scene.html>
#[derive(Debug, Clone, Builder)]
#[builder(default, build_fn(private, name = "fallible_build", error = "BlError"))]
pub struct GltfExporter {
    /// Lighting mode for PBR conversion.
    pub export_import_convert_lighting_mode: GltfLightingMode,
    /// Unique identifier for the glTF generator entry.
    #[builder(setter(into))]
    pub gltf_export_id: String,
    /// Output container format: [`GltfFormat::Glb`] or [`GltfFormat::Separate`].
    pub export_format: GltfFormat,
    /// Active UI tab at export time (internal; no effect on output).
    pub ui_tab: GltfUiTab,
    /// Copyright string embedded in the glTF asset metadata.
    #[builder(setter(into))]
    pub export_copyright: String,
    /// Texture image format.
    pub export_image_format: GltfImageFormat,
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
    /// Material export mode.
    pub export_materials: GltfMaterialMode,
    /// Export original PBR specular instead of converting to metallic-roughness.
    pub export_original_specular: bool,
    /// Vertex-color export mode.
    pub export_vertex_color: GltfVertexColorMode,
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
    /// Animation export mode.
    pub export_animation_mode: GltfAnimationMode,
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
    /// Behaviour for negative frames.
    pub export_negative_frame: GltfNegativeFrameMode,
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
}

impl GltfExporterBuilder {
    /// Builds a [`GltfExporter`] from the current builder state.
    ///
    /// # Errors
    ///
    /// Returns an error if the generated builder cannot fill a field or if
    /// [`BlendExport::validate`] rejects the configuration.
    pub fn build(&self) -> Result<GltfExporter> {
        let exporter = self.fallible_build()?;
        exporter.validate()?;
        Ok(exporter)
    }
}

impl Default for GltfExporter {
    fn default() -> Self {
        Self {
            export_import_convert_lighting_mode: GltfLightingMode::Spec,
            gltf_export_id: String::new(),
            export_format: GltfFormat::Glb,
            ui_tab: GltfUiTab::General,
            export_copyright: String::new(),
            export_image_format: GltfImageFormat::Auto,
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
            export_materials: GltfMaterialMode::Export,
            export_original_specular: false,
            export_vertex_color: GltfVertexColorMode::Material,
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
            export_animation_mode: GltfAnimationMode::Actions,
            export_nla_strips_merged_animation_name: "Animation".to_string(),
            export_def_bones: false,
            export_hierarchy_flatten_bones: false,
            export_optimize_animation_size: true,
            export_optimize_animation_keep_anim_armature: true,
            export_optimize_animation_keep_anim_object: false,
            export_negative_frame: GltfNegativeFrameMode::Slide,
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
        match self.export_format {
            GltfFormat::Glb => "glb",
            GltfFormat::Separate => "gltf",
        }
    }

    /// glTF is unusual: the `export_format` field — not the path — decides the on-disk container,
    /// and Blender forces the matching extension. Validate as usual, but normalize the extension to
    /// the format-canonical one so the returned path names the file Blender actually writes: a
    /// GLB-configured exporter handed `model.gltf` yields — and writes — `model.glb`, instead of
    /// returning `model.gltf` while Blender writes `model.glb`.
    fn check_export_filepath(&self, filepath: impl AsRef<Path>) -> Result<PathBuf> {
        self.validate()?;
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
        if let Some(ext) = filepath.extension() {
            let ext = ext.to_str().ok_or_else(|| {
                BlError::ValueError(format!(
                    "File extension is not valid UTF-8: '{}'",
                    filepath.display()
                ))
            })?;
            if !Self::EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(ext)) {
                return Err(BlError::ValueError(format!(
                    "Invalid file extension (expected: '{expected_ext}', actual: '{ext}')",
                    expected_ext = self.extension(),
                )));
            }
        }
        Ok(filepath.with_extension(self.extension()))
    }

    fn operator(&self) -> Result<OperatorId> {
        Ok(OperatorId::new("export_scene", "gltf"))
    }

    fn operator_arguments(&self) -> OperatorArguments {
        self.build_arguments()
    }
}

operator_config! {
#[into_builder(ObjExporterBuilder)]
/// <https://docs.blender.org/api/latest/bpy.ops.export_scene.html>
#[derive(Debug, Clone, Builder)]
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
    /// Dependency-graph evaluation mode.
    pub export_eval_mode: DependencyGraphEvaluationMode,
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
    pub path_mode: ExportPathMode,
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
    #[builder(setter(into))]
    pub forward_axis: AxisEnum,
    /// Up axis for the exported coordinate system.
    #[builder(setter(into))]
    pub up_axis: AxisEnum,
}
}

impl ObjExporterBuilder {
    /// Builds an [`ObjExporter`] from the current builder state.
    ///
    /// # Errors
    ///
    /// Returns an error if the generated builder cannot fill a field or if
    /// [`BlendExport::validate`] rejects the configuration.
    pub fn build(&self) -> Result<ObjExporter> {
        let exporter = self.fallible_build()?;
        exporter.validate()?;
        Ok(exporter)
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
            export_eval_mode: DependencyGraphEvaluationMode::Viewport,
            export_uv: true,
            export_normals: true,
            export_colors: false,
            export_materials: true,
            export_pbr_extensions: false,
            path_mode: ExportPathMode::Auto,
            export_triangulated_mesh: false,
            export_curves_as_nurbs: false,
            export_object_groups: false,
            export_material_groups: false,
            export_vertex_groups: false,
            export_smooth_groups: false,
            smooth_group_bitflags: false,
            global_scale: 1.0,
            forward_axis: AxisEnum(DirectionXYZ::PosY),
            up_axis: AxisEnum(DirectionXYZ::PosZ),
        }
    }
}

impl BlendExport for ObjExporter {
    const EXTENSIONS: &'static [&'static str] = &["obj"];

    fn extension(&self) -> &str {
        Self::EXTENSIONS[0]
    }

    fn operator(&self) -> Result<OperatorId> {
        Ok(OperatorId::new("wm", "obj_export"))
    }

    fn operator_arguments(&self) -> OperatorArguments {
        self.build_arguments()
    }
}

operator_config! {
#[into_builder(PlyExporterBuilder)]
/// <https://docs.blender.org/api/latest/bpy.ops.export_mesh.html>
#[derive(Debug, Clone, Builder)]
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
    /// Vertex-color layer encoding.
    pub export_colors: VertexColorMode,
    /// Export custom mesh attributes.
    pub export_attributes: bool,
    /// Triangulate meshes before export.
    pub export_triangulated_mesh: bool,
    /// Global scale factor.
    pub global_scale: f32,
    /// Forward axis for the exported coordinate system.
    #[builder(setter(into))]
    pub forward_axis: AxisEnum,
    /// Up axis for the exported coordinate system.
    #[builder(setter(into))]
    pub up_axis: AxisEnum,
}
}

impl PlyExporterBuilder {
    /// Builds a [`PlyExporter`] from the current builder state.
    ///
    /// # Errors
    ///
    /// Returns an error if the generated builder cannot fill a field or if
    /// [`BlendExport::validate`] rejects the configuration.
    pub fn build(&self) -> Result<PlyExporter> {
        let exporter = self.fallible_build()?;
        exporter.validate()?;
        Ok(exporter)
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
            export_colors: VertexColorMode::Srgb,
            export_attributes: true,
            export_triangulated_mesh: false,
            global_scale: 1.0,
            forward_axis: AxisEnum(DirectionXYZ::PosY),
            up_axis: AxisEnum(DirectionXYZ::PosZ),
        }
    }
}

impl BlendExport for PlyExporter {
    const EXTENSIONS: &'static [&'static str] = &["ply"];

    fn extension(&self) -> &str {
        Self::EXTENSIONS[0]
    }

    fn operator(&self) -> Result<OperatorId> {
        Ok(OperatorId::new("wm", "ply_export"))
    }

    fn operator_arguments(&self) -> OperatorArguments {
        self.build_arguments()
    }
}

operator_config! {
#[into_builder(StlExporterBuilder)]
/// <https://docs.blender.org/api/latest/bpy.ops.export_mesh.html>
#[derive(Debug, Clone, Builder)]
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
    /// Dependency-graph evaluation mode.
    pub evaluation_mode: DependencyGraphEvaluationMode,
    /// Forward axis for the exported coordinate system.
    #[builder(setter(into))]
    pub forward_axis: AxisEnum,
    /// Up axis for the exported coordinate system.
    #[builder(setter(into))]
    pub up_axis: AxisEnum,
}
}

impl StlExporterBuilder {
    /// Builds an [`StlExporter`] from the current builder state.
    ///
    /// # Errors
    ///
    /// Returns an error if the generated builder cannot fill a field or if
    /// [`BlendExport::validate`] rejects the configuration.
    pub fn build(&self) -> Result<StlExporter> {
        let exporter = self.fallible_build()?;
        exporter.validate()?;
        Ok(exporter)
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
            evaluation_mode: DependencyGraphEvaluationMode::Viewport,
            forward_axis: AxisEnum(DirectionXYZ::PosY),
            up_axis: AxisEnum(DirectionXYZ::PosZ),
        }
    }
}

impl BlendExport for StlExporter {
    const EXTENSIONS: &'static [&'static str] = &["stl"];

    fn extension(&self) -> &str {
        Self::EXTENSIONS[0]
    }

    fn operator(&self) -> Result<OperatorId> {
        Ok(OperatorId::new("wm", "stl_export"))
    }

    fn operator_arguments(&self) -> OperatorArguments {
        self.build_arguments()
    }
}

operator_config! {
#[into_builder(UsdExporterBuilder)]
/// <https://docs.blender.org/api/latest/bpy.ops.wm.html>
#[derive(Debug, Clone, Builder)]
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
    /// Scene evaluation mode.
    pub evaluation_mode: SceneEvaluationMode,
    /// Generate a `UsdPreviewSurface` from each material.
    pub generate_preview_surface: bool,
    /// Texture export mode.
    pub export_textures_mode: UsdTextureExportMode,
    /// Overwrite existing texture files.
    pub overwrite_textures: bool,
    /// USD prim path for the root of the exported hierarchy (empty = default).
    #[builder(setter(into))]
    pub root_prim_path: String,
}
}

impl UsdExporterBuilder {
    /// Builds a [`UsdExporter`] from the current builder state.
    ///
    /// # Errors
    ///
    /// Returns an error if the generated builder cannot fill a field or if
    /// [`BlendExport::validate`] rejects the configuration.
    pub fn build(&self) -> Result<UsdExporter> {
        let exporter = self.fallible_build()?;
        exporter.validate()?;
        Ok(exporter)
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
            evaluation_mode: SceneEvaluationMode::Render,
            generate_preview_surface: true,
            export_textures_mode: UsdTextureExportMode::New,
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

    fn operator(&self) -> Result<OperatorId> {
        Ok(OperatorId::new("wm", "usd_export"))
    }

    fn operator_arguments(&self) -> OperatorArguments {
        self.build_arguments()
    }
}

into_builder! {
#[into_builder(X3dExporterBuilder)]
/// <https://docs.blender.org/api/latest/bpy.ops.export_scene.html>
#[derive(Debug, Clone, Builder)]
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
}

impl X3dExporterBuilder {
    /// Builds an [`X3dExporter`] from the current builder state.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::BuilderUninitializedFieldError`] if the generated builder cannot fill a
    /// field; every field falls back to the exporter's [`Default`] value.
    pub fn build(&self) -> Result<X3dExporter> {
        self.fallible_build()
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

    fn operator(&self) -> Result<OperatorId> {
        // Legacy compatibility: X3D export was removed in Blender 5.2 (no operator exists).
        Err(BlError::ValueError(
            "X3D (.x3d) export is not supported in Blender 5.2".to_string(),
        ))
    }

    fn operator_arguments(&self) -> OperatorArguments {
        // X3D has no Blender 5.2 operator (`operator()` errors before this is
        // reached), so no operator kwargs exist to emit. The legacy 2.x X3D fields are
        // intentionally not serialized for an operator that no longer exists.
        OperatorArguments::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{OperatorOutcome, OperatorValue};
    use crate::runtime::{OperatorExecutionError, OperatorResult};
    use crate::utils::test_tracing;
    use tracing::Level;

    struct ScriptedExporter;

    impl BlendExport for ScriptedExporter {
        const EXTENSIONS: &'static [&'static str] = &["scripted"];

        fn extension(&self) -> &'static str {
            "scripted"
        }

        fn operator(&self) -> Result<OperatorId> {
            Ok(OperatorId::new("wm", "scripted_export"))
        }

        fn operator_arguments(&self) -> OperatorArguments {
            OperatorArguments::new().with("quality", 7_i32)
        }
    }

    enum Script {
        Finish,
        AdapterError,
    }

    struct ScriptedExecutor {
        script: Script,
    }

    struct CountingExecutor(usize);

    impl OperatorExecutor for CountingExecutor {
        fn execute(&mut self, request: &OperatorRequest) -> OperatorResult<OperatorOutcome> {
            assert_eq!(
                request.operator(),
                &OperatorId::new("wm", "scripted_export")
            );
            self.0 += 1;
            Ok(OperatorOutcome::finished())
        }
    }

    impl OperatorExecutor for ScriptedExecutor {
        fn execute(&mut self, _request: &OperatorRequest) -> OperatorResult<OperatorOutcome> {
            match self.script {
                Script::Finish => Ok(OperatorOutcome::finished()),
                Script::AdapterError => Err(OperatorExecutionError::Adapter(
                    "scripted adapter failure".into(),
                )),
            }
        }
    }

    #[test]
    fn export_with_emits_the_contract_span_and_completion_event() {
        let dir = tempfile::tempdir().expect("temp dir must be created");
        let filepath = dir.path().join("out.scripted");
        let mut executor = ScriptedExecutor {
            script: Script::Finish,
        };
        let (result, log) =
            test_tracing::with_capture(|| ScriptedExporter.export_with(&mut executor, &filepath));
        assert_eq!(
            result.expect("scripted export must finish"),
            filepath,
            "the effective path is returned"
        );

        assert_eq!(log.spans.len(), 1);
        let span = &log.spans[0];
        assert_eq!(span.name, "blr.asset.export");
        assert_eq!(span.level, Level::INFO);
        assert_eq!(span.field_keys(), ["bpy_module", "bpy_operator"]);
        assert_eq!(span.field("bpy_module"), Some("wm"));
        assert_eq!(span.field("bpy_operator"), Some("scripted_export"));

        assert_eq!(log.event_messages(), ["asset export completed"]);
        let event = &log.events[0];
        assert_eq!(event.level, Level::INFO);
        assert_eq!(event.field_keys(), ["statuses"]);
        assert_eq!(event.span.as_deref(), Some("blr.asset.export"));
    }

    #[test]
    fn borrowed_exporter_can_be_reused_with_injected_executor() {
        let dir = tempfile::tempdir().expect("temp dir must be created");
        let exporter = ScriptedExporter;
        let mut executor = CountingExecutor(0);

        exporter
            .export_with(&mut executor, dir.path().join("first"))
            .expect("first export must finish");
        exporter
            .export_with(&mut executor, dir.path().join("second"))
            .expect("second export must finish");

        assert_eq!(executor.0, 2);
    }

    #[test]
    fn extension_selected_exporter_exposes_request_without_dispatch() {
        let exporter = BlendExporter::from_filepath_extension("asset.obj")
            .expect("OBJ extension must select an exporter");

        let ExportRequest { filepath, request } = exporter
            .operator_request("asset.obj")
            .expect("selected exporter must expose its request");

        assert_eq!(filepath, Path::new("asset.obj"));
        assert_eq!(
            request.arguments().get("filepath"),
            Some(&OperatorValue::from(filepath.clone())),
            "the request carries the effective path as its filepath argument"
        );

        assert_eq!(request.operator().module(), "wm");
        assert_eq!(request.operator().name(), "obj_export");
    }

    #[test]
    fn export_failures_stay_silent_because_the_executor_owns_them() {
        let dir = tempfile::tempdir().expect("temp dir must be created");
        let filepath = dir.path().join("out.scripted");
        let mut executor = ScriptedExecutor {
            script: Script::AdapterError,
        };
        let (result, log) =
            test_tracing::with_capture(|| ScriptedExporter.export_with(&mut executor, &filepath));
        drop(result.expect_err("adapter failure must propagate"));
        assert_eq!(log.spans.len(), 1, "the export span is still created");
        assert!(
            log.events.is_empty(),
            "no duplicate failure event at the export seam: {log:?}"
        );
    }
}
