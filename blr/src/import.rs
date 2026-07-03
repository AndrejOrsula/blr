//! Utilities for importing models and scenes.
//!
//! The importer structs derive `IntoBuilder`, whose generated `builder()`/`configure()`
//! methods cannot carry doc comments; this module-scoped allow waives `missing_docs`
//! enforcement here. The structs, fields, and format enums are still documented.
#![allow(missing_docs)]

use crate::{bpy, enums::DirectionXYZ, error::BlError, macros::enum_wrap_inner_fn, result::Result};
use builder_derive_more::IntoBuilder;
use derive_builder::Builder;
use pyo3::{intern, prelude::*, types::PyDict};
use std::{convert::From, fmt::Debug, path::Path};

/// Builds a keyword dict from the named operator-level fields of `self`.
macro_rules! to_kwargs {
    ($self:ident, $py:ident, [$($field:ident),* $(,)?]) => {{
        let dict = ::pyo3::types::PyDict::new($py);
        $( dict.set_item(::pyo3::intern!($py, stringify!($field)), $self.$field.clone())?; )*
        ::std::result::Result::<_, BlError>::Ok(dict)
    }};
}

/// Common interface for all Blender import formats.
///
/// Each concrete importer implements this trait, which is then used by [`BlendImporter`] and
/// [`crate::BlendProject`] to dispatch to the correct Blender operator.
pub trait BlendImport: Sized {
    /// File extensions recognized by this importer (lowercase, without the leading dot).
    const EXTENSIONS: &'static [&'static str];

    /// The `(bpy.ops module, operator)` pair, or an error for formats with no Blender 5.2 operator.
    fn operator(&self) -> Result<(&'static str, &'static str)>;

    /// Builds the operator keyword arguments (operator-level fields only; `filepath` is appended
    /// by [`import`](Self::import)).
    fn to_kwargs<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyDict>>;

    /// Imports from `filepath` using this importer's configuration.
    fn import(self, filepath: impl AsRef<Path>) -> Result<()> {
        let filepath = filepath.as_ref();
        self.check_import_filepath(filepath)?;
        let (module, operator) = self.operator()?;

        Python::attach(|py| -> Result<()> {
            let kwargs = self.to_kwargs(py)?;
            kwargs.set_item(intern!(py, "filepath"), filepath)?;
            bpy::ops_call(py, module, operator, &kwargs)?;
            Ok(())
        })?;

        Ok(())
    }

    /// Validates that `filepath` points to an existing file; called internally by [`import`](Self::import).
    fn check_import_filepath(&self, filepath: impl AsRef<Path>) -> Result<()> {
        let filepath = filepath.as_ref();
        if !filepath.is_file() {
            return Err(BlError::ValueError(format!(
                "Filepath '{}' does not point to a valid file.",
                filepath.display()
            )));
        }

        Ok(())
    }
}

/// Type-erased importer; wraps one of the concrete `*Importer` types.
///
/// Construct via [`BlendImporter::from_filepath_extension`] to auto-select the right format, or
/// construct a variant directly to configure specific options.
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
                    ext if DaeImporter::EXTENSIONS.contains(&ext) => {
                        Ok(Self::Dae(DaeImporter::default()))
                    }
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
                    ext if X3dImporter::EXTENSIONS.contains(&ext) => {
                        Ok(Self::X3d(X3dImporter::default()))
                    }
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
            /// Imports from `filepath`, dispatching to the wrapped importer.
            pub fn import(self, filepath: impl AsRef<Path>) -> Result<()>
        }
        for [
            Self::Abc, Self::Dae, Self::Fbx, Self::Gltf, Self::Obj,
            Self::Ply, Self::Stl, Self::Svg, Self::Usd, Self::X3d,
        ]
    }
}

/// <https://docs.blender.org/api/latest/bpy.ops.wm.html>
#[allow(missing_docs)] // `IntoBuilder` generates `builder()` which cannot be documented in source
#[derive(Debug, Clone, Builder, IntoBuilder)]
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

impl AbcImporterBuilder {
    /// Builds an [`AbcImporter`] from the current builder state.
    #[must_use]
    pub fn build(&self) -> AbcImporter {
        self.fallible_build().unwrap_or_else(|_| unreachable!())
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

    fn operator(&self) -> Result<(&'static str, &'static str)> {
        Ok(("wm", "alembic_import"))
    }

    fn to_kwargs<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyDict>> {
        to_kwargs!(
            self,
            py,
            [
                scale,
                set_frame_range,
                validate_meshes,
                always_add_cache_reader,
                is_sequence,
            ]
        )
    }
}

/// <https://docs.blender.org/api/latest/bpy.ops.wm.html>
#[allow(missing_docs)] // `IntoBuilder` generates `builder()` which cannot be documented in source
#[derive(Debug, Clone, Builder, IntoBuilder)]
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

impl DaeImporterBuilder {
    /// Builds a [`DaeImporter`] from the current builder state.
    #[must_use]
    pub fn build(&self) -> DaeImporter {
        self.fallible_build().unwrap_or_else(|_| unreachable!())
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

    fn operator(&self) -> Result<(&'static str, &'static str)> {
        // TODO(port): COLLADA (.dae) import was removed in Blender 5.2 (no operator exists).
        Err(BlError::ValueError(
            "COLLADA (.dae) import is not supported in Blender 5.2".to_string(),
        ))
    }

    fn to_kwargs<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyDict>> {
        Ok(PyDict::new(py))
    }
}

/// <https://docs.blender.org/api/latest/bpy.ops.import_scene.html>
#[allow(missing_docs)] // `IntoBuilder` generates `builder()` which cannot be documented in source
#[derive(Debug, Clone, Builder, IntoBuilder)]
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
    /// Vertex-color layer type (`"SRGB"`, `"LINEAR"`).
    #[builder(setter(into))]
    pub colors_type: String,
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

impl FbxImporterBuilder {
    /// Builds an [`FbxImporter`] from the current builder state.
    #[must_use]
    pub fn build(&self) -> FbxImporter {
        self.fallible_build().unwrap_or_else(|_| unreachable!())
    }
}

impl Default for FbxImporter {
    fn default() -> Self {
        Self {
            use_manual_orientation: false,
            global_scale: 1.0,
            bake_space_transform: false,
            use_custom_normals: true,
            colors_type: "SRGB".to_string(),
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

    fn operator(&self) -> Result<(&'static str, &'static str)> {
        Ok(("import_scene", "fbx"))
    }

    fn to_kwargs<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyDict>> {
        to_kwargs!(
            self,
            py,
            [
                use_manual_orientation,
                global_scale,
                bake_space_transform,
                use_custom_normals,
                colors_type,
                use_image_search,
                use_alpha_decals,
                decal_offset,
                use_anim,
                anim_offset,
                use_subsurf,
                use_custom_props,
                use_custom_props_enum_as_string,
                ignore_leaf_bones,
                force_connect_children,
                automatic_bone_orientation,
                primary_bone_axis,
                secondary_bone_axis,
                use_prepost_rot,
                axis_forward,
                axis_up,
            ]
        )
    }
}

/// <https://docs.blender.org/api/latest/bpy.ops.import_scene.html>
#[allow(missing_docs)] // `IntoBuilder` generates `builder()` which cannot be documented in source
#[derive(Debug, Clone, Builder, IntoBuilder)]
#[builder(default, build_fn(private, name = "fallible_build", error = "BlError"))]
pub struct GltfImporter {
    /// Lighting mode for PBR conversion (`"SPEC"`, `"COMPAT"`, `"RAW"`).
    #[builder(setter(into))]
    pub export_import_convert_lighting_mode: String,
    /// Pack imported image textures into the blend file.
    pub import_pack_images: bool,
    /// Merge vertices with identical positions.
    pub merge_vertices: bool,
    /// Shading mode (`"NORMALS"`, `"FLAT"`, `"SMOOTH"`).
    #[builder(setter(into))]
    pub import_shading: String,
    /// Bone orientation heuristic (`"BLENDER"`, `"TEMPERANCE"`, `"FORTUNE"`).
    #[builder(setter(into))]
    pub bone_heuristic: String,
    /// Guess the original bind pose from the animation.
    pub guess_original_bind_pose: bool,
}

impl GltfImporterBuilder {
    /// Builds a [`GltfImporter`] from the current builder state.
    #[must_use]
    pub fn build(&self) -> GltfImporter {
        self.fallible_build().unwrap_or_else(|_| unreachable!())
    }
}

impl Default for GltfImporter {
    fn default() -> Self {
        Self {
            export_import_convert_lighting_mode: "SPEC".to_string(),
            import_pack_images: true,
            merge_vertices: false,
            import_shading: "NORMALS".to_string(),
            bone_heuristic: "TEMPERANCE".to_string(),
            guess_original_bind_pose: true,
        }
    }
}

impl BlendImport for GltfImporter {
    const EXTENSIONS: &'static [&'static str] = &["gltf", "glb"];

    fn operator(&self) -> Result<(&'static str, &'static str)> {
        Ok(("import_scene", "gltf"))
    }

    fn to_kwargs<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyDict>> {
        to_kwargs!(
            self,
            py,
            [
                export_import_convert_lighting_mode,
                import_pack_images,
                merge_vertices,
                import_shading,
                bone_heuristic,
                guess_original_bind_pose,
            ]
        )
    }
}

/// <https://docs.blender.org/api/latest/bpy.ops.import_scene.html>
#[allow(missing_docs)] // `IntoBuilder` generates `builder()` which cannot be documented in source
#[derive(Debug, Clone, Builder, IntoBuilder)]
#[builder(default, build_fn(private, name = "fallible_build", error = "BlError"))]
pub struct ObjImporter {
    /// Global scale factor.
    pub global_scale: f32,
    /// Clamp the maximum size of imported geometry (0 = no clamp).
    pub clamp_size: f32,
    /// Forward axis for the imported coordinate system.
    pub forward_axis: DirectionXYZ,
    /// Up axis for the imported coordinate system.
    pub up_axis: DirectionXYZ,
    /// Split each OBJ object into a separate Blender object.
    pub use_split_objects: bool,
    /// Split each OBJ group into a separate Blender object.
    pub use_split_groups: bool,
    /// Import vertex groups.
    pub import_vertex_groups: bool,
    /// Validate imported meshes.
    pub validate_meshes: bool,
}

impl ObjImporterBuilder {
    /// Builds an [`ObjImporter`] from the current builder state.
    #[must_use]
    pub fn build(&self) -> ObjImporter {
        self.fallible_build().unwrap_or_else(|_| unreachable!())
    }
}

impl Default for ObjImporter {
    fn default() -> Self {
        Self {
            global_scale: 1.0,
            clamp_size: 0.0,
            forward_axis: DirectionXYZ::PosY,
            up_axis: DirectionXYZ::PosZ,
            use_split_objects: true,
            use_split_groups: false,
            import_vertex_groups: false,
            validate_meshes: false,
        }
    }
}

impl BlendImport for ObjImporter {
    const EXTENSIONS: &'static [&'static str] = &["obj", "mtl"];

    fn operator(&self) -> Result<(&'static str, &'static str)> {
        Ok(("wm", "obj_import"))
    }

    fn to_kwargs<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyDict>> {
        let dict = to_kwargs!(
            self,
            py,
            [
                global_scale,
                clamp_size,
                use_split_objects,
                use_split_groups,
                import_vertex_groups,
                validate_meshes,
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

/// <https://docs.blender.org/api/latest/bpy.ops.import_mesh.html>
#[allow(missing_docs)] // `IntoBuilder` generates `builder()` which cannot be documented in source
#[derive(Debug, Clone, Builder, IntoBuilder, Default)]
#[builder(default, build_fn(private, name = "fallible_build", error = "BlError"))]
pub struct PlyImporter {}

impl BlendImport for PlyImporter {
    const EXTENSIONS: &'static [&'static str] = &["ply"];

    fn operator(&self) -> Result<(&'static str, &'static str)> {
        Ok(("wm", "ply_import"))
    }

    fn to_kwargs<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyDict>> {
        Ok(PyDict::new(py))
    }
}

/// <https://docs.blender.org/api/latest/bpy.ops.import_mesh.html>
#[allow(missing_docs)] // `IntoBuilder` generates `builder()` which cannot be documented in source
#[derive(Debug, Clone, Builder, IntoBuilder)]
#[builder(default, build_fn(private, name = "fallible_build", error = "BlError"))]
pub struct StlImporter {
    /// Global scale factor.
    pub global_scale: f32,
    /// Apply the scene unit scale when importing.
    pub use_scene_unit: bool,
    /// Use the normal vectors stored in the STL file instead of computing them.
    pub use_facet_normal: bool,
    /// Forward axis for the imported coordinate system.
    pub forward_axis: DirectionXYZ,
    /// Up axis for the imported coordinate system.
    pub up_axis: DirectionXYZ,
}

impl StlImporterBuilder {
    /// Builds an [`StlImporter`] from the current builder state.
    #[must_use]
    pub fn build(&self) -> StlImporter {
        self.fallible_build().unwrap_or_else(|_| unreachable!())
    }
}

impl Default for StlImporter {
    fn default() -> Self {
        Self {
            global_scale: 1.0,
            use_scene_unit: false,
            use_facet_normal: false,
            forward_axis: DirectionXYZ::PosY,
            up_axis: DirectionXYZ::PosZ,
        }
    }
}

impl BlendImport for StlImporter {
    const EXTENSIONS: &'static [&'static str] = &["stl"];

    fn operator(&self) -> Result<(&'static str, &'static str)> {
        Ok(("wm", "stl_import"))
    }

    fn to_kwargs<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyDict>> {
        let dict = to_kwargs!(self, py, [global_scale, use_scene_unit, use_facet_normal,])?;
        dict.set_item(
            intern!(py, "forward_axis"),
            self.forward_axis.as_axis_enum(),
        )?;
        dict.set_item(intern!(py, "up_axis"), self.up_axis.as_axis_enum())?;
        Ok(dict)
    }
}

/// <https://docs.blender.org/api/latest/bpy.ops.import_curve.html>
#[allow(missing_docs)] // `IntoBuilder` generates `builder()` which cannot be documented in source
#[derive(Debug, Clone, Builder, IntoBuilder, Default)]
#[builder(default, build_fn(private, name = "fallible_build", error = "BlError"))]
pub struct SvgImporter {}

impl BlendImport for SvgImporter {
    const EXTENSIONS: &'static [&'static str] = &["svg"];

    fn operator(&self) -> Result<(&'static str, &'static str)> {
        Ok(("import_curve", "svg"))
    }

    fn to_kwargs<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyDict>> {
        Ok(PyDict::new(py))
    }
}

/// <https://docs.blender.org/api/latest/bpy.ops.wm.html>
#[allow(missing_docs)] // `IntoBuilder` generates `builder()` which cannot be documented in source
#[derive(Debug, Clone, Builder, IntoBuilder)]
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
    /// How to handle material name collisions (`"MAKE_UNIQUE"`, `"REFERENCE_EXISTING"`).
    #[builder(setter(into))]
    pub mtl_name_collision_mode: String,
    /// Texture import mode (`"IMPORT_PACK"`, `"IMPORT_COPY"`, `"IMPORT_NONE"`).
    #[builder(setter(into))]
    pub import_textures_mode: String,
    /// Directory to copy textures into when `import_textures_mode` is `"IMPORT_COPY"`.
    #[builder(setter(into))]
    pub import_textures_dir: String,
    /// How to handle texture name collisions (`"USE_EXISTING"`, `"OVERWRITE"`).
    #[builder(setter(into))]
    pub tex_name_collision_mode: String,
}

impl UsdImporterBuilder {
    /// Builds a [`UsdImporter`] from the current builder state.
    #[must_use]
    pub fn build(&self) -> UsdImporter {
        self.fallible_build().unwrap_or_else(|_| unreachable!())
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
            mtl_name_collision_mode: "MAKE_UNIQUE".to_string(),
            import_textures_mode: "IMPORT_PACK".to_string(),
            import_textures_dir: "//textures/".to_string(),
            tex_name_collision_mode: "USE_EXISTING".to_string(),
        }
    }
}

impl BlendImport for UsdImporter {
    const EXTENSIONS: &'static [&'static str] = &["usd", "usda", "usdc", "usdz"];

    fn operator(&self) -> Result<(&'static str, &'static str)> {
        Ok(("wm", "usd_import"))
    }

    fn to_kwargs<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyDict>> {
        to_kwargs!(
            self,
            py,
            [
                scale,
                set_frame_range,
                import_cameras,
                import_curves,
                import_lights,
                import_materials,
                import_meshes,
                import_volumes,
                import_shapes,
                import_subdivision,
                support_scene_instancing,
                import_visible_only,
                create_collection,
                read_mesh_uvs,
                read_mesh_colors,
                prim_path_mask,
                import_guide,
                import_proxy,
                import_render,
                import_all_materials,
                import_usd_preview,
                set_material_blend,
                light_intensity_scale,
                mtl_name_collision_mode,
                import_textures_mode,
                import_textures_dir,
                tex_name_collision_mode,
            ]
        )
    }
}

/// <https://docs.blender.org/api/latest/bpy.ops.import_scene.html>
#[allow(missing_docs)] // `IntoBuilder` generates `builder()` which cannot be documented in source
#[derive(Debug, Clone, Builder, IntoBuilder)]
#[builder(default, build_fn(private, name = "fallible_build", error = "BlError"))]
pub struct X3dImporter {
    /// Forward axis for the imported coordinate system.
    pub axis_forward: DirectionXYZ,
    /// Up axis for the imported coordinate system.
    pub axis_up: DirectionXYZ,
}

impl X3dImporterBuilder {
    /// Builds an [`X3dImporter`] from the current builder state.
    #[must_use]
    pub fn build(&self) -> X3dImporter {
        self.fallible_build().unwrap_or_else(|_| unreachable!())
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

    fn operator(&self) -> Result<(&'static str, &'static str)> {
        // TODO(port): X3D import was removed in Blender 5.2 (no operator exists).
        Err(BlError::ValueError(
            "X3D (.x3d/.wrl) import is not supported in Blender 5.2".to_string(),
        ))
    }

    fn to_kwargs<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyDict>> {
        to_kwargs!(self, py, [axis_forward, axis_up])
    }
}
