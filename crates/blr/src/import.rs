//! Utilities for importing models and scenes.

use crate::domain::{OperatorArguments, OperatorId, OperatorRequest};
use crate::enums::{
    AxisEnum, DirectionXYZ, GltfBoneHeuristic, GltfImportShading, GltfLightingMode,
    PlyImportColors, UsdMaterialCollisionMode, UsdTextureCollisionMode, UsdTextureImportMode,
    VertexColorMode,
};
use crate::error::BlError;
use crate::macros::{enum_wrap_inner_fn, into_builder, operator_config};
use crate::result::Result;
use crate::runtime::{BlenderOperatorExecutor, OperatorExecutor, SessionAccess};
use crate::{bpy, error};
use derive_builder::Builder;
use pyo3::prelude::{Bound, Python};
use pyo3::types::PyDict;
use std::fmt::Debug;
use std::path::Path;

const PLY_IMPORT_GLOBAL_SCALE_MIN: f32 = 1e-6;
const PLY_IMPORT_GLOBAL_SCALE_MAX: f32 = 1e6;

fn direction_base_axis(direction: DirectionXYZ) -> u8 {
    match direction {
        DirectionXYZ::PosX | DirectionXYZ::NegX => 0,
        DirectionXYZ::PosY | DirectionXYZ::NegY => 1,
        DirectionXYZ::PosZ | DirectionXYZ::NegZ => 2,
    }
}

/// Common interface for all Blender import formats.
///
/// Each concrete importer implements this trait, which is then used by [`BlendImporter`] and
/// [`crate::BlendProject`] to dispatch to the correct Blender operator.
///
/// Custom 0.2 implementations provide a typed [`OperatorId`] from [`operator`](Self::operator)
/// and wire-neutral [`OperatorArguments`] from
/// [`operator_arguments`](Self::operator_arguments). This replaces the 0.1 operator tuple and
/// direct `to_kwargs` requirements; [`to_kwargs_raw`](Self::to_kwargs_raw) remains the raw bridge.
pub trait BlendImport: Sized {
    /// File extensions recognized by this importer (lowercase, without the leading dot).
    const EXTENSIONS: &'static [&'static str];

    /// The Blender operator identity, or an error for formats with no Blender 5.2 operator.
    ///
    /// # Errors
    ///
    /// Returns an error, typically [`BlError::ValueError`], when the format has no Blender 5.2
    /// import operator (COLLADA and X3D).
    fn operator(&self) -> Result<OperatorId>;

    /// Builds wire-neutral operator arguments (operator-level fields only; `filepath` is appended
    /// by [`operator_request`](Self::operator_request)).
    fn operator_arguments(&self) -> OperatorArguments;

    /// Validates public operator fields before an operator request is dispatched.
    ///
    /// The default accepts configurations without extra validation. Concrete importers override
    /// this method for Blender enum, numeric, or cross-field constraints; builders call the same
    /// check so direct struct literals cannot bypass it at the runtime request seam.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] when a field or field combination violates the importer's
    /// Blender constraints. The default implementation never fails.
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
    /// Propagates the error from [`validate`](Self::validate), and the Python error if a kwargs
    /// entry cannot be converted or inserted.
    fn to_kwargs_raw<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyDict>> {
        self.validate()?;
        bpy::arguments_to_kwargs(py, &self.operator_arguments())
    }

    /// Validates `filepath` and creates an inspectable, wire-neutral operator request.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `filepath` is not an existing file or has a non-UTF-8 or
    /// unrecognized extension, and propagates errors from [`validate`](Self::validate) and
    /// [`operator`](Self::operator).
    fn operator_request(&self, filepath: impl AsRef<Path>) -> Result<OperatorRequest> {
        let filepath = filepath.as_ref();
        self.check_import_filepath(filepath)?;
        self.validate()?;
        let mut arguments = self.operator_arguments();
        let _ = arguments.insert("filepath", filepath.to_path_buf());
        Ok(OperatorRequest::new(self.operator()?, arguments))
    }

    /// Imports through an injected executor.
    ///
    /// This is the extension seam for recording, policy, test, and alternate runtime adapters.
    /// Configuration, filepath, and production-adapter preflight failures are ordinary errors.
    /// Once an executor may have attempted the operator, adapter and rejected-status failures
    /// are reported as [`BlError::PartialMutation`] because the import state is uncertain.
    ///
    /// # Errors
    ///
    /// Returns the request errors of [`operator_request`](Self::operator_request) and executor
    /// preflight failures unchanged. Executor failures after the operator may have been attempted,
    /// and outcomes other than `FINISHED`, are wrapped in [`BlError::PartialMutation`].
    fn import_with(
        &self,
        executor: &mut dyn OperatorExecutor,
        filepath: impl AsRef<Path>,
    ) -> Result<()> {
        let request = self.operator_request(filepath)?;
        let operator = request.operator();
        let span = tracing::info_span!(
            "blr.asset.import",
            bpy_module = operator.module(),
            bpy_operator = operator.name(),
        );
        let _entered = span.enter();
        let outcome = executor
            .execute(&request)
            .map_err(|error| error::operator_execution_error("asset import", error))?;
        outcome
            .require_finished()
            .map_err(|error| BlError::PartialMutation {
                operation: "asset import",
                completed_steps: 0,
                source: Box::new(BlError::OperatorOutcome(error)),
            })?;
        tracing::info!(statuses = ?outcome.statuses(), "asset import completed");
        Ok(())
    }

    /// Imports from `filepath` using this importer's configuration.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`import_with`](Self::import_with) with the production executor
    /// bound to `access`: request and kwargs-conversion failures are ordinary errors, while a
    /// Python exception raised by Blender's import operator or an outcome other than `FINISHED`
    /// is reported as [`BlError::PartialMutation`].
    fn import(&self, access: SessionAccess<'_, '_>, filepath: impl AsRef<Path>) -> Result<()> {
        let mut executor = BlenderOperatorExecutor::new(access);
        self.import_with(&mut executor, filepath)
    }

    /// Validates that `filepath` points to an existing file whose extension (if present) this
    /// importer recognizes; called internally by [`import`](Self::import).
    ///
    /// Like [`BlendExport::check_export_filepath`](crate::export::BlendExport::check_export_filepath)
    /// this guards against handing a wrong-format file to the Blender operator (e.g. an
    /// [`AbcImporter`] pointed at a `.obj`). It differs in shape, not just direction: a *present*
    /// extension outside the importer's family is rejected, but — unlike the export side, which
    /// infers and appends a canonical extension — an extensionless path is allowed through, since
    /// the importer type has already been chosen explicitly by the caller.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `filepath` does not point to an existing file, or if its
    /// extension is not valid UTF-8 or is not one of [`EXTENSIONS`](Self::EXTENSIONS).
    fn check_import_filepath(&self, filepath: impl AsRef<Path>) -> Result<()> {
        let filepath = filepath.as_ref();
        if !filepath.is_file() {
            return Err(BlError::ValueError(format!(
                "Filepath '{}' does not point to a valid file.",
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
                    Ok(())
                } else {
                    Err(BlError::ValueError(format!(
                        "Invalid file extension (expected one of: {expected:?}, actual: '{ext}')",
                        expected = Self::EXTENSIONS,
                    )))
                }
            }
            // No extension: the importer was chosen explicitly, so there is nothing to infer and
            // nothing to contradict — let the Blender operator attempt it.
            None => Ok(()),
        }
    }
}

/// Type-erased importer; wraps one of the concrete `*Importer` types.
///
/// Construct via [`BlendImporter::from_filepath_extension`] to auto-select the right format, or
/// construct a variant directly to configure specific options.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum BlendImporter {
    /// Alembic importer.
    Abc(AbcImporter),
    /// COLLADA importer (unsupported in Blender 5.2).
    Dae(DaeImporter),
    /// FBX importer.
    Fbx(FbxImporter),
    /// glTF 2.0 importer (`.gltf` or `.glb`).
    Gltf(GltfImporter),
    /// Wavefront OBJ importer.
    Obj(ObjImporter),
    /// Stanford PLY importer.
    Ply(PlyImporter),
    /// STL importer.
    Stl(StlImporter),
    /// SVG curve importer.
    Svg(SvgImporter),
    /// Universal Scene Description importer.
    Usd(UsdImporter),
    /// X3D importer (unsupported in Blender 5.2).
    X3d(X3dImporter),
}

impl BlendImporter {
    /// Constructs a default importer for `filepath` based on its file extension.
    ///
    /// Returns an error if the extension is missing or does not map to a supported format.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `filepath` has no extension, its extension is not valid
    /// UTF-8, it names a format with no Blender 5.2 import operator (COLLADA, X3D), or it maps to
    /// no supported format.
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
                    ext if AbcImporter::EXTENSIONS.contains(&ext) => {
                        Ok(Self::Abc(AbcImporter::default()))
                    }
                    ext if DaeImporter::EXTENSIONS.contains(&ext) => Err(BlError::ValueError(
                        "COLLADA import is unavailable in Blender 5.2".to_owned(),
                    )),
                    ext if FbxImporter::EXTENSIONS.contains(&ext) => {
                        Ok(Self::Fbx(FbxImporter::default()))
                    }
                    ext if GltfImporter::EXTENSIONS.contains(&ext) => {
                        Ok(Self::Gltf(GltfImporter::default()))
                    }
                    ext if ObjImporter::EXTENSIONS.contains(&ext) => {
                        Ok(Self::Obj(ObjImporter::default()))
                    }
                    ext if PlyImporter::EXTENSIONS.contains(&ext) => {
                        Ok(Self::Ply(PlyImporter::default()))
                    }
                    ext if StlImporter::EXTENSIONS.contains(&ext) => {
                        Ok(Self::Stl(StlImporter::default()))
                    }
                    ext if SvgImporter::EXTENSIONS.contains(&ext) => {
                        Ok(Self::Svg(SvgImporter::default()))
                    }
                    ext if UsdImporter::EXTENSIONS.contains(&ext) => {
                        Ok(Self::Usd(UsdImporter::default()))
                    }
                    ext if X3dImporter::EXTENSIONS.contains(&ext) => Err(BlError::ValueError(
                        "X3D import is unavailable in Blender 5.2".to_owned(),
                    )),
                    _ => Err(BlError::ValueError(format!(
                        "Invalid file extension for importing from Blender: '{ext}'"
                    ))),
                }
            }
            None => Err(BlError::ValueError(format!(
                "Import format cannot be determined from filepath: '{}'",
                filepath.display()
            ))),
        }
    }

    enum_wrap_inner_fn! {
        {
            /// Validates `filepath` and builds a wire-neutral request for the wrapped importer.
            ///
            /// # Errors
            ///
            /// Returns the wrapped importer's [`BlendImport::operator_request`] error unchanged.
            pub fn operator_request(
                &self,
                filepath: impl AsRef<Path>
            ) -> Result<OperatorRequest>
        }
        for [
            Self::Abc, Self::Dae, Self::Fbx, Self::Gltf, Self::Obj,
            Self::Ply, Self::Stl, Self::Svg, Self::Usd, Self::X3d,
        ]
    }

    enum_wrap_inner_fn! {
        {
            /// Imports from `filepath`, dispatching to the wrapped importer.
            ///
            /// # Errors
            ///
            /// Returns the wrapped importer's [`BlendImport::import`] error unchanged.
            pub fn import(
                &self,
                access: SessionAccess<'_, '_>,
                filepath: impl AsRef<Path>
            ) -> Result<()>
        }
        for [
            Self::Abc, Self::Dae, Self::Fbx, Self::Gltf, Self::Obj,
            Self::Ply, Self::Stl, Self::Svg, Self::Usd, Self::X3d,
        ]
    }

    enum_wrap_inner_fn! {
        {
            /// Imports through `executor`, dispatching to the wrapped importer.
            ///
            /// # Errors
            ///
            /// Returns the wrapped importer's [`BlendImport::import_with`] error unchanged.
            pub fn import_with(
                &self,
                executor: &mut dyn OperatorExecutor,
                filepath: impl AsRef<Path>
            ) -> Result<()>
        }
        for [
            Self::Abc, Self::Dae, Self::Fbx, Self::Gltf, Self::Obj,
            Self::Ply, Self::Stl, Self::Svg, Self::Usd, Self::X3d,
        ]
    }
}

operator_config! {
#[into_builder(AbcImporterBuilder)]
/// <https://docs.blender.org/api/latest/bpy.ops.wm.html>
#[derive(Debug, Clone, Builder)]
#[builder(default, build_fn(private, name = "fallible_build", error = "BlError"))]
pub struct AbcImporter {
    /// Scale factor applied to imported geometry.
    pub scale: f32,
    /// Set the scene frame range from the Alembic file.
    pub set_frame_range: bool,
    /// Validate imported meshes (slower but checks for invalid topology).
    pub validate_meshes: bool,
    /// Always add a Mesh Sequence Cache modifier even for non-animated meshes.
    pub always_add_cache_reader: bool,
    /// Treat the file path as the first file in a sequence.
    pub is_sequence: bool,
}
}

impl AbcImporterBuilder {
    /// Builds an [`AbcImporter`] from the current builder state.
    ///
    /// # Errors
    ///
    /// Currently never returns an error: every unset field falls back to `AbcImporter::default()`.
    /// The `Result` keeps the builder signature uniform across formats.
    pub fn build(&self) -> Result<AbcImporter> {
        self.fallible_build()
    }
}

impl Default for AbcImporter {
    fn default() -> Self {
        Self {
            scale: 1.0,
            set_frame_range: true,
            validate_meshes: false,
            always_add_cache_reader: false,
            is_sequence: false,
        }
    }
}

impl BlendImport for AbcImporter {
    const EXTENSIONS: &'static [&'static str] = &["abc"];

    fn operator(&self) -> Result<OperatorId> {
        Ok(OperatorId::new("wm", "alembic_import"))
    }

    fn operator_arguments(&self) -> OperatorArguments {
        self.build_arguments()
    }
}

into_builder! {
#[into_builder(DaeImporterBuilder)]
/// <https://docs.blender.org/api/latest/bpy.ops.wm.html>
#[derive(Debug, Clone, Builder)]
#[builder(default, build_fn(private, name = "fallible_build", error = "BlError"))]
pub struct DaeImporter {
    /// Convert units from the source file.
    pub import_units: bool,
    /// Import custom normals.
    pub custom_normals: bool,
    /// Fix object orientation from non-standard COLLADA exporters.
    pub fix_orientation: bool,
    /// Detect bone chains.
    pub find_chains: bool,
    /// Auto-connect bones.
    pub auto_connect: bool,
    /// Minimum number of joints in a chain.
    pub min_chain_length: u32,
    /// Preserve bind-pose information.
    pub keep_bind_info: bool,
}
}

impl DaeImporterBuilder {
    /// Builds a [`DaeImporter`] from the current builder state.
    ///
    /// # Errors
    ///
    /// Currently never returns an error: every unset field falls back to `DaeImporter::default()`.
    /// The `Result` keeps the builder signature uniform across formats.
    pub fn build(&self) -> Result<DaeImporter> {
        self.fallible_build()
    }
}

impl Default for DaeImporter {
    fn default() -> Self {
        Self {
            import_units: false,
            custom_normals: true,
            fix_orientation: false,
            find_chains: false,
            auto_connect: false,
            min_chain_length: 0,
            keep_bind_info: false,
        }
    }
}

impl BlendImport for DaeImporter {
    const EXTENSIONS: &'static [&'static str] = &["dae"];

    fn operator(&self) -> Result<OperatorId> {
        // Legacy compatibility: COLLADA (.dae) import was removed in Blender 5.2 (no operator exists).
        Err(BlError::ValueError(
            "COLLADA (.dae) import is not supported in Blender 5.2".to_string(),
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
#[into_builder(FbxImporterBuilder)]
/// <https://docs.blender.org/api/latest/bpy.ops.import_scene.html>
#[derive(Debug, Clone, Builder)]
#[builder(default, build_fn(private, name = "fallible_build", error = "BlError"))]
pub struct FbxImporter {
    /// Apply a manual axis conversion (requires `axis_forward`/`axis_up`).
    pub use_manual_orientation: bool,
    /// Global scale factor.
    pub global_scale: f32,
    /// Bake space-transform matrices into the keyframe data.
    pub bake_space_transform: bool,
    /// Import custom normals from the FBX file.
    pub use_custom_normals: bool,
    /// Vertex-color layer interpretation.
    pub colors_type: VertexColorMode,
    /// Search adjacent directories for missing texture images.
    pub use_image_search: bool,
    /// Handle alpha-channel textures as decals.
    pub use_alpha_decals: bool,
    /// Offset for decal polygons.
    pub decal_offset: f32,
    /// Import animations.
    pub use_anim: bool,
    /// Frame offset applied to imported animation.
    pub anim_offset: f32,
    /// Import FBX subdivision surfaces.
    pub use_subsurf: bool,
    /// Import custom properties.
    pub use_custom_props: bool,
    /// Import enum custom properties as strings.
    pub use_custom_props_enum_as_string: bool,
    /// Ignore the leaf bones added by some FBX exporters.
    pub ignore_leaf_bones: bool,
    /// Force connecting all children to their parent bones.
    pub force_connect_children: bool,
    /// Automatically orient bones based on their children.
    pub automatic_bone_orientation: bool,
    /// Primary bone axis.
    pub primary_bone_axis: DirectionXYZ,
    /// Secondary bone axis.
    pub secondary_bone_axis: DirectionXYZ,
    /// Apply pre/post rotation attributes.
    pub use_prepost_rot: bool,
    /// Forward axis (used when `use_manual_orientation` is `true`).
    pub axis_forward: DirectionXYZ,
    /// Up axis (used when `use_manual_orientation` is `true`).
    pub axis_up: DirectionXYZ,
}
}

impl FbxImporterBuilder {
    /// Builds an [`FbxImporter`] from the current builder state.
    ///
    /// # Errors
    ///
    /// Currently never returns an error: every unset field falls back to `FbxImporter::default()`
    /// and `FbxImporter` adds no validation. The `Result` keeps the builder signature uniform
    /// across formats.
    pub fn build(&self) -> Result<FbxImporter> {
        let importer = self.fallible_build()?;
        importer.validate()?;
        Ok(importer)
    }
}

impl Default for FbxImporter {
    fn default() -> Self {
        Self {
            use_manual_orientation: false,
            global_scale: 1.0,
            bake_space_transform: false,
            use_custom_normals: true,
            colors_type: VertexColorMode::Srgb,
            use_image_search: true,
            use_alpha_decals: false,
            decal_offset: 0.0,
            use_anim: true,
            anim_offset: 1.0,
            use_subsurf: false,
            use_custom_props: true,
            use_custom_props_enum_as_string: true,
            ignore_leaf_bones: false,
            force_connect_children: false,
            automatic_bone_orientation: false,
            primary_bone_axis: DirectionXYZ::PosY,
            secondary_bone_axis: DirectionXYZ::PosX,
            use_prepost_rot: true,
            axis_forward: DirectionXYZ::PosY,
            axis_up: DirectionXYZ::PosZ,
        }
    }
}

impl BlendImport for FbxImporter {
    const EXTENSIONS: &'static [&'static str] = &["fbx"];

    fn operator(&self) -> Result<OperatorId> {
        Ok(OperatorId::new("import_scene", "fbx"))
    }

    fn operator_arguments(&self) -> OperatorArguments {
        self.build_arguments()
    }
}

operator_config! {
#[into_builder(GltfImporterBuilder)]
/// <https://docs.blender.org/api/latest/bpy.ops.import_scene.html>
#[derive(Debug, Clone, Builder)]
#[builder(default, build_fn(private, name = "fallible_build", error = "BlError"))]
pub struct GltfImporter {
    /// Lighting mode for PBR conversion.
    pub export_import_convert_lighting_mode: GltfLightingMode,
    /// Pack imported image textures into the blend file.
    pub import_pack_images: bool,
    /// Merge vertices with identical positions.
    pub merge_vertices: bool,
    /// Shading mode used for imported meshes.
    pub import_shading: GltfImportShading,
    /// Bone orientation heuristic used during import.
    pub bone_heuristic: GltfBoneHeuristic,
    /// Guess the original bind pose from the animation.
    pub guess_original_bind_pose: bool,
}
}

impl GltfImporterBuilder {
    /// Builds a [`GltfImporter`] from the current builder state.
    ///
    /// # Errors
    ///
    /// Currently never returns an error: every unset field falls back to `GltfImporter::default()`
    /// and `GltfImporter` adds no validation. The `Result` keeps the builder signature uniform
    /// across formats.
    pub fn build(&self) -> Result<GltfImporter> {
        let importer = self.fallible_build()?;
        importer.validate()?;
        Ok(importer)
    }
}

impl Default for GltfImporter {
    fn default() -> Self {
        Self {
            export_import_convert_lighting_mode: GltfLightingMode::Spec,
            import_pack_images: true,
            merge_vertices: false,
            import_shading: GltfImportShading::Normals,
            bone_heuristic: GltfBoneHeuristic::Temperance,
            guess_original_bind_pose: true,
        }
    }
}

impl BlendImport for GltfImporter {
    const EXTENSIONS: &'static [&'static str] = &["gltf", "glb"];

    fn operator(&self) -> Result<OperatorId> {
        Ok(OperatorId::new("import_scene", "gltf"))
    }

    fn operator_arguments(&self) -> OperatorArguments {
        self.build_arguments()
    }
}

operator_config! {
#[into_builder(ObjImporterBuilder)]
/// <https://docs.blender.org/api/latest/bpy.ops.import_scene.html>
#[derive(Debug, Clone, Builder)]
#[builder(default, build_fn(private, name = "fallible_build", error = "BlError"))]
pub struct ObjImporter {
    /// Global scale factor.
    pub global_scale: f32,
    /// Clamp the maximum size of imported geometry (0 = no clamp).
    pub clamp_size: f32,
    /// Forward axis for the imported coordinate system.
    #[builder(setter(into))]
    pub forward_axis: AxisEnum,
    /// Up axis for the imported coordinate system.
    #[builder(setter(into))]
    pub up_axis: AxisEnum,
    /// Split each OBJ object into a separate Blender object.
    pub use_split_objects: bool,
    /// Split each OBJ group into a separate Blender object.
    pub use_split_groups: bool,
    /// Import vertex groups.
    pub import_vertex_groups: bool,
    /// Validate imported meshes.
    pub validate_meshes: bool,
}
}

impl ObjImporterBuilder {
    /// Builds an [`ObjImporter`] from the current builder state.
    ///
    /// # Errors
    ///
    /// Currently never returns an error: every unset field falls back to `ObjImporter::default()`.
    /// The `Result` keeps the builder signature uniform across formats.
    pub fn build(&self) -> Result<ObjImporter> {
        self.fallible_build()
    }
}

impl Default for ObjImporter {
    fn default() -> Self {
        Self {
            global_scale: 1.0,
            clamp_size: 0.0,
            forward_axis: AxisEnum(DirectionXYZ::PosY),
            up_axis: AxisEnum(DirectionXYZ::PosZ),
            use_split_objects: true,
            use_split_groups: false,
            import_vertex_groups: false,
            validate_meshes: false,
        }
    }
}

impl BlendImport for ObjImporter {
    // Only `.obj` is an importable scene; `.mtl` is a companion material file consumed *by* an
    // OBJ import, never imported on its own. Listing it here would make auto-dispatch route a
    // `.mtl` path to `wm.obj_import(filepath=<.mtl>)`.
    const EXTENSIONS: &'static [&'static str] = &["obj"];

    fn operator(&self) -> Result<OperatorId> {
        Ok(OperatorId::new("wm", "obj_import"))
    }

    fn operator_arguments(&self) -> OperatorArguments {
        self.build_arguments()
    }
}

operator_config! {
#[into_builder(PlyImporterBuilder)]
/// Blender operator [`bpy.ops.wm.ply_import`](https://docs.blender.org/api/current/bpy.ops.wm.html#bpy.ops.wm.ply_import).
#[derive(Debug, Clone, Builder)]
#[builder(default, build_fn(private, name = "fallible_build", error = "BlError"))]
pub struct PlyImporter {
    /// Global scale factor, finite and in the inclusive range `1e-6..=1e6`.
    pub global_scale: f32,
    /// Apply the scene unit scale when importing.
    pub use_scene_unit: bool,
    /// Forward axis for the imported coordinate system; its base must differ from `up_axis`.
    #[builder(setter(into))]
    pub forward_axis: AxisEnum,
    /// Up axis for the imported coordinate system; its base must differ from `forward_axis`.
    #[builder(setter(into))]
    pub up_axis: AxisEnum,
    /// Merge vertices with identical positions.
    pub merge_verts: bool,
    /// How vertex colors are interpreted.
    pub import_colors: PlyImportColors,
    /// Import non-color attributes from the PLY file.
    pub import_attributes: bool,
}
}

impl Default for PlyImporter {
    fn default() -> Self {
        Self {
            global_scale: 1.0,
            use_scene_unit: false,
            forward_axis: AxisEnum(DirectionXYZ::PosY),
            up_axis: AxisEnum(DirectionXYZ::PosZ),
            merge_verts: false,
            import_colors: PlyImportColors::Srgb,
            import_attributes: true,
        }
    }
}

impl PlyImporterBuilder {
    /// Builds a [`PlyImporter`] from the current builder state.
    ///
    /// Blender 5.2's PLY importer exposes scale, units, axes, vertex merging, color handling,
    /// and generic-attribute import controls.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `global_scale` is not finite or lies outside `[1e-6,
    /// 1e6]`, or if `forward_axis` and `up_axis` share the same base axis.
    pub fn build(&self) -> Result<PlyImporter> {
        let importer = self.fallible_build()?;
        importer.validate()?;
        Ok(importer)
    }
}

impl BlendImport for PlyImporter {
    const EXTENSIONS: &'static [&'static str] = &["ply"];

    fn operator(&self) -> Result<OperatorId> {
        Ok(OperatorId::new("wm", "ply_import"))
    }

    fn validate(&self) -> Result<()> {
        if !self.global_scale.is_finite()
            || !(PLY_IMPORT_GLOBAL_SCALE_MIN..=PLY_IMPORT_GLOBAL_SCALE_MAX)
                .contains(&self.global_scale)
        {
            return Err(BlError::ValueError(format!(
                "Invalid global_scale `{}` (expected a finite value in [{PLY_IMPORT_GLOBAL_SCALE_MIN}, {PLY_IMPORT_GLOBAL_SCALE_MAX}])",
                self.global_scale
            )));
        }

        if direction_base_axis(self.forward_axis.0) == direction_base_axis(self.up_axis.0) {
            return Err(BlError::ValueError(format!(
                "Invalid PLY axis pair: forward_axis `{}` and up_axis `{}` must use different base axes",
                self.forward_axis.0.as_axis_enum(),
                self.up_axis.0.as_axis_enum()
            )));
        }

        Ok(())
    }

    fn operator_arguments(&self) -> OperatorArguments {
        self.build_arguments()
    }
}

operator_config! {
#[into_builder(StlImporterBuilder)]
/// <https://docs.blender.org/api/latest/bpy.ops.import_mesh.html>
#[derive(Debug, Clone, Builder)]
#[builder(default, build_fn(private, name = "fallible_build", error = "BlError"))]
pub struct StlImporter {
    /// Global scale factor.
    pub global_scale: f32,
    /// Apply the scene unit scale when importing.
    pub use_scene_unit: bool,
    /// Use the normal vectors stored in the STL file instead of computing them.
    pub use_facet_normal: bool,
    /// Forward axis for the imported coordinate system.
    #[builder(setter(into))]
    pub forward_axis: AxisEnum,
    /// Up axis for the imported coordinate system.
    #[builder(setter(into))]
    pub up_axis: AxisEnum,
}
}

impl StlImporterBuilder {
    /// Builds an [`StlImporter`] from the current builder state.
    ///
    /// # Errors
    ///
    /// Currently never returns an error: every unset field falls back to `StlImporter::default()`.
    /// The `Result` keeps the builder signature uniform across formats.
    pub fn build(&self) -> Result<StlImporter> {
        self.fallible_build()
    }
}

impl Default for StlImporter {
    fn default() -> Self {
        Self {
            global_scale: 1.0,
            use_scene_unit: false,
            use_facet_normal: false,
            forward_axis: AxisEnum(DirectionXYZ::PosY),
            up_axis: AxisEnum(DirectionXYZ::PosZ),
        }
    }
}

impl BlendImport for StlImporter {
    const EXTENSIONS: &'static [&'static str] = &["stl"];

    fn operator(&self) -> Result<OperatorId> {
        Ok(OperatorId::new("wm", "stl_import"))
    }

    fn operator_arguments(&self) -> OperatorArguments {
        self.build_arguments()
    }
}

operator_config! {
#[into_builder(SvgImporterBuilder)]
/// <https://docs.blender.org/api/latest/bpy.ops.import_curve.html>
#[derive(Debug, Clone, Builder, Default)]
#[builder(default, build_fn(private, name = "fallible_build", error = "BlError"))]
pub struct SvgImporter {}
}

impl SvgImporterBuilder {
    /// Builds an [`SvgImporter`] from the current builder state.
    ///
    /// Blender 5.2's SVG importer exposes no operator-level options, so the configuration is
    /// empty; the builder exists for parity with the other formats.
    ///
    /// # Errors
    ///
    /// Currently never returns an error: every unset field falls back to `SvgImporter::default()`.
    /// The `Result` keeps the builder signature uniform across formats.
    pub fn build(&self) -> Result<SvgImporter> {
        self.fallible_build()
    }
}

impl BlendImport for SvgImporter {
    const EXTENSIONS: &'static [&'static str] = &["svg"];

    fn operator(&self) -> Result<OperatorId> {
        Ok(OperatorId::new("import_curve", "svg"))
    }

    fn operator_arguments(&self) -> OperatorArguments {
        self.build_arguments()
    }
}

operator_config! {
#[into_builder(UsdImporterBuilder)]
/// <https://docs.blender.org/api/latest/bpy.ops.wm.html>
#[derive(Debug, Clone, Builder)]
#[builder(default, build_fn(private, name = "fallible_build", error = "BlError"))]
pub struct UsdImporter {
    /// Scale factor applied to imported geometry.
    pub scale: f32,
    /// Set the scene frame range from the USD file.
    pub set_frame_range: bool,
    /// Import cameras.
    pub import_cameras: bool,
    /// Import curves.
    pub import_curves: bool,
    /// Import lights.
    pub import_lights: bool,
    /// Import materials.
    pub import_materials: bool,
    /// Import meshes.
    pub import_meshes: bool,
    /// Import volumes.
    pub import_volumes: bool,
    /// Import USD shapes (sphere, cube, etc.) as meshes.
    pub import_shapes: bool,
    /// Import subdivision surface data.
    pub import_subdivision: bool,
    /// Use object instancing for USD instances.
    pub support_scene_instancing: bool,
    /// Import only visible prims.
    pub import_visible_only: bool,
    /// Create a Blender collection for the imported hierarchy.
    pub create_collection: bool,
    /// Import UV sets.
    pub read_mesh_uvs: bool,
    /// Import vertex color sets.
    pub read_mesh_colors: bool,
    /// Import only prims whose path contains this string (empty = all).
    #[builder(setter(into))]
    pub prim_path_mask: String,
    /// Import prims with purpose 'guide'.
    pub import_guide: bool,
    /// Import prims with purpose 'proxy'.
    pub import_proxy: bool,
    /// Import prims with purpose 'render'.
    pub import_render: bool,
    /// Import all materials even if no mesh references them.
    pub import_all_materials: bool,
    /// Convert `UsdPreviewSurface` shaders to Blender materials.
    pub import_usd_preview: bool,
    /// Set the Blender material blend mode from the USD preview surface opacity.
    pub set_material_blend: bool,
    /// Scaling factor for imported light intensities.
    pub light_intensity_scale: f32,
    /// How to handle material name collisions.
    pub mtl_name_collision_mode: UsdMaterialCollisionMode,
    /// Texture import mode.
    pub import_textures_mode: UsdTextureImportMode,
    /// Directory to copy textures into when `import_textures_mode` is `"IMPORT_COPY"`.
    #[builder(setter(into))]
    pub import_textures_dir: String,
    /// How to handle texture name collisions.
    pub tex_name_collision_mode: UsdTextureCollisionMode,
}
}

impl UsdImporterBuilder {
    /// Builds a [`UsdImporter`] from the current builder state.
    ///
    /// # Errors
    ///
    /// Currently never returns an error: every unset field falls back to `UsdImporter::default()`
    /// and `UsdImporter` adds no validation. The `Result` keeps the builder signature uniform
    /// across formats.
    pub fn build(&self) -> Result<UsdImporter> {
        let importer = self.fallible_build()?;
        importer.validate()?;
        Ok(importer)
    }
}

impl Default for UsdImporter {
    fn default() -> Self {
        Self {
            scale: 1.0,
            set_frame_range: true,
            import_cameras: true,
            import_curves: true,
            import_lights: true,
            import_materials: true,
            import_meshes: true,
            import_volumes: true,
            import_shapes: true,
            import_subdivision: false,
            support_scene_instancing: true,
            import_visible_only: true,
            create_collection: false,
            read_mesh_uvs: true,
            read_mesh_colors: true,
            prim_path_mask: String::new(),
            import_guide: false,
            import_proxy: true,
            import_render: true,
            import_all_materials: false,
            import_usd_preview: true,
            set_material_blend: true,
            light_intensity_scale: 1.0,
            mtl_name_collision_mode: UsdMaterialCollisionMode::MakeUnique,
            import_textures_mode: UsdTextureImportMode::Pack,
            import_textures_dir: "//textures/".to_string(),
            tex_name_collision_mode: UsdTextureCollisionMode::UseExisting,
        }
    }
}

impl BlendImport for UsdImporter {
    const EXTENSIONS: &'static [&'static str] = &["usd", "usda", "usdc", "usdz"];

    fn operator(&self) -> Result<OperatorId> {
        Ok(OperatorId::new("wm", "usd_import"))
    }

    fn operator_arguments(&self) -> OperatorArguments {
        self.build_arguments()
    }
}

into_builder! {
#[into_builder(X3dImporterBuilder)]
/// <https://docs.blender.org/api/latest/bpy.ops.import_scene.html>
#[derive(Debug, Clone, Builder)]
#[builder(default, build_fn(private, name = "fallible_build", error = "BlError"))]
pub struct X3dImporter {
    /// Forward axis for the imported coordinate system.
    pub axis_forward: DirectionXYZ,
    /// Up axis for the imported coordinate system.
    pub axis_up: DirectionXYZ,
}
}

impl X3dImporterBuilder {
    /// Builds an [`X3dImporter`] from the current builder state.
    ///
    /// # Errors
    ///
    /// Currently never returns an error: every unset field falls back to `X3dImporter::default()`.
    /// The `Result` keeps the builder signature uniform across formats.
    pub fn build(&self) -> Result<X3dImporter> {
        self.fallible_build()
    }
}

impl Default for X3dImporter {
    fn default() -> Self {
        Self {
            axis_forward: DirectionXYZ::PosY,
            axis_up: DirectionXYZ::PosZ,
        }
    }
}

impl BlendImport for X3dImporter {
    const EXTENSIONS: &'static [&'static str] = &["x3d", "wrl"];

    fn operator(&self) -> Result<OperatorId> {
        // Legacy compatibility: X3D import was removed in Blender 5.2 (no operator exists).
        Err(BlError::ValueError(
            "X3D (.x3d/.wrl) import is not supported in Blender 5.2".to_string(),
        ))
    }

    fn operator_arguments(&self) -> OperatorArguments {
        // X3D has no Blender 5.2 operator (`operator()` errors before this is
        // reached), so no operator kwargs exist to emit. The legacy X3D fields are
        // intentionally not serialized for an operator that no longer exists.
        OperatorArguments::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::OperatorOutcome;
    use crate::runtime::{OperatorExecutionError, OperatorResult};
    use crate::utils::test_tracing;
    use std::fs;
    use std::path::PathBuf;
    use tempfile::TempDir;
    use tracing::Level;

    struct ScriptedImporter;

    impl BlendImport for ScriptedImporter {
        const EXTENSIONS: &'static [&'static str] = &["scripted"];

        fn operator(&self) -> Result<OperatorId> {
            Ok(OperatorId::new("wm", "scripted_import"))
        }

        fn operator_arguments(&self) -> OperatorArguments {
            OperatorArguments::new().with("validate", true)
        }
    }

    enum Script {
        Finish,
        AdapterError,
        Cancel,
    }

    struct ScriptedExecutor {
        script: Script,
    }

    struct CountingExecutor(usize);

    impl OperatorExecutor for CountingExecutor {
        fn execute(&mut self, request: &OperatorRequest) -> OperatorResult<OperatorOutcome> {
            assert_eq!(
                request.operator(),
                &OperatorId::new("wm", "scripted_import")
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
                Script::Cancel => Ok(OperatorOutcome::from_statuses(["CANCELLED"])
                    .expect("CANCELLED is a valid status")),
            }
        }
    }

    fn scripted_asset() -> (TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("temp dir must be created");
        let filepath = dir.path().join("asset.scripted");
        fs::write(&filepath, b"scripted").expect("temp asset must be written");
        (dir, filepath)
    }

    #[test]
    fn import_with_emits_the_contract_span_and_completion_event() {
        let (_dir, filepath) = scripted_asset();
        let mut executor = ScriptedExecutor {
            script: Script::Finish,
        };
        let (result, log) =
            test_tracing::with_capture(|| ScriptedImporter.import_with(&mut executor, &filepath));
        result.expect("scripted import must finish");

        assert_eq!(log.spans.len(), 1);
        let span = &log.spans[0];
        assert_eq!(span.name, "blr.asset.import");
        assert_eq!(span.level, Level::INFO);
        assert_eq!(span.field_keys(), ["bpy_module", "bpy_operator"]);
        assert_eq!(span.field("bpy_module"), Some("wm"));
        assert_eq!(span.field("bpy_operator"), Some("scripted_import"));

        assert_eq!(log.event_messages(), ["asset import completed"]);
        let event = &log.events[0];
        assert_eq!(event.level, Level::INFO);
        assert_eq!(event.field_keys(), ["statuses"]);
        assert_eq!(event.span.as_deref(), Some("blr.asset.import"));
    }

    #[test]
    fn borrowed_importer_can_be_reused_with_injected_executor() {
        let (_dir, filepath) = scripted_asset();
        let importer = ScriptedImporter;
        let mut executor = CountingExecutor(0);

        importer
            .import_with(&mut executor, &filepath)
            .expect("first import must finish");
        importer
            .import_with(&mut executor, &filepath)
            .expect("second import must finish");

        assert_eq!(executor.0, 2);
    }

    #[test]
    fn extension_selected_importer_exposes_request_without_dispatch() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let filepath = directory.path().join("asset.obj");
        fs::write(&filepath, b"obj").expect("temporary asset");
        let importer = BlendImporter::from_filepath_extension(&filepath)
            .expect("OBJ extension must select an importer");

        let request = importer
            .operator_request(&filepath)
            .expect("selected importer must expose its request");

        assert_eq!(request.operator().module(), "wm");
        assert_eq!(request.operator().name(), "obj_import");
    }

    #[test]
    fn import_failures_stay_silent_because_the_executor_owns_them() {
        let (_dir, filepath) = scripted_asset();

        // Adapter failure: the executor seam owns the failure event; the import seam only
        // propagates the error inside its span.
        let mut executor = ScriptedExecutor {
            script: Script::AdapterError,
        };
        let (result, log) =
            test_tracing::with_capture(|| ScriptedImporter.import_with(&mut executor, &filepath));
        drop(result.expect_err("adapter failure must propagate"));
        assert_eq!(log.spans.len(), 1, "the import span is still created");
        assert!(
            log.events.is_empty(),
            "no duplicate failure event at the import seam: {log:?}"
        );

        // Rejected outcome: same ownership rule.
        let mut executor = ScriptedExecutor {
            script: Script::Cancel,
        };
        let (result, log) =
            test_tracing::with_capture(|| ScriptedImporter.import_with(&mut executor, &filepath));
        drop(result.expect_err("a cancelled outcome must propagate"));
        assert!(log.events.is_empty(), "no event for rejected outcomes");
    }
}
