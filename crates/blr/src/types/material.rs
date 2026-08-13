//! Ergonomics for the generated [`Material`] newtype — creation and basic PBR shading.
//!
//! New materials are node-based (`use_nodes = True`), so the PBR helpers drive the **Principled
//! BSDF** node inside the material's shader node tree rather than the legacy direct
//! `metallic`/`roughness` properties (which only affect the viewport when nodes are enabled). The
//! node is located by kind (`ShaderNodeBsdfPrincipled`) via the node core's
//! [`find_node_of`](crate::types::nodes::NodeTreeExt::find_node_of), so it survives node renames.
use crate::types::nodes::{NodeExt, NodeTreeExt};
use crate::{error::BlError, result::Result};
use blr_sys::bpy::types::{
    MaterialMethods, ShaderNodeBsdfPrincipled, ShaderNodeNormalMap, ShaderNodeTexImage,
    ShaderNodeTree,
};
use blr_sys::PyObjectBase;
use pyo3::{intern, prelude::*};
use std::path::Path;

use crate::runtime::SessionAccess;

// Re-exported (publicly) so callers can name the type via `blr::types::Material`; the `pub use`
// also brings `Material` into scope for use within this module.
pub use blr_sys::bpy::types::Material;

/// Returns the filepath as `&str`, erroring on non-UTF-8.
fn texture_path(image_path: &Path) -> Result<&str> {
    image_path.to_str().ok_or_else(|| {
        BlError::ValueError(format!(
            "Texture path is not valid UTF-8: {}",
            image_path.display()
        ))
    })
}

/// Loads an image from `path` into `bpy.data.images`. `data` marks a non-color data map
/// (roughness/normal/etc.), which must be read linearly, so its colorspace is set to "Non-Color".
fn load_image<'py>(
    access: SessionAccess<'_, 'py>,
    path: &str,
    data: bool,
) -> Result<Bound<'py, PyAny>> {
    let py = access.raw_python();
    // Intentionally NOT `check_existing=true`: this loader assigns colorspace per role (the `data`
    // flag flips it to "Non-Color"), so reusing one datablock for the same path across different
    // roles would cross-contaminate colorspace. Distinct datablocks are required for correctness
    // here; safe role-aware reuse is a tracked future enhancement.
    let image = py
        .import(intern!(py, "bpy"))?
        .getattr(intern!(py, "data"))?
        .getattr(intern!(py, "images"))?
        .call_method1(intern!(py, "load"), (path,))?;
    if data {
        image
            .getattr(intern!(py, "colorspace_settings"))?
            .setattr(intern!(py, "name"), "Non-Color")?;
    }
    Ok(image)
}

/// Ergonomic extension methods for the generated [`Material`] newtype.
///
/// Bring this trait into scope to create and shade materials, e.g. `use blr::types::MaterialExt;`
/// then `let mat = Material::new(access, "Red")?; mat.set_base_color(access, [0.8, 0.1, 0.1, 1.0])?;`.
pub trait MaterialExt: Sized {
    /// Creates a new node-based material registered in `bpy.data.materials` and enables nodes.
    fn new(access: SessionAccess<'_, '_>, name: &str) -> Result<Self>;
    /// Returns this material's node tree typed as a [`ShaderNodeTree`] (materials are always
    /// shader-node-based), for driving it through the node core.
    fn shader_node_tree(&self, access: SessionAccess<'_, '_>) -> Result<ShaderNodeTree>;
    /// Sets the Principled BSDF "Base Color" input (linear RGBA). Render-correct PBR path.
    fn set_base_color(&self, access: SessionAccess<'_, '_>, rgba: [f64; 4]) -> Result<()>;
    /// Sets the Principled BSDF "Base Color", "Metallic" and "Roughness" inputs in one call.
    fn set_pbr(
        &self,
        access: SessionAccess<'_, '_>,
        base_color: [f64; 4],
        metallic: f64,
        roughness: f64,
    ) -> Result<()>;
    /// Loads an image from `image_path`, adds a texture node, and links its color to the Principled
    /// BSDF "Base Color" input (a textured base color). Requires a node-based material.
    fn set_base_color_texture(
        &self,
        access: SessionAccess<'_, '_>,
        image_path: &Path,
    ) -> Result<()>;
    /// Loads a grayscale image as a non-color data map and links it to the Principled BSDF
    /// "Roughness" input. Requires a node-based material.
    fn set_roughness_texture(&self, access: SessionAccess<'_, '_>, image_path: &Path)
        -> Result<()>;
    /// Loads a tangent-space normal map (non-color data) through a Normal Map node and links it to
    /// the Principled BSDF "Normal" input. Requires a node-based material.
    fn set_normal_map(&self, access: SessionAccess<'_, '_>, image_path: &Path) -> Result<()>;
}

impl MaterialExt for Material {
    fn new(access: SessionAccess<'_, '_>, name: &str) -> Result<Material> {
        let py = access.raw_python();
        let material: Material = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "materials"))?
            .call_method1(intern!(py, "new"), (name,))?
            .extract()?;
        material.set_use_nodes(py, true)?;
        Ok(material)
    }

    fn shader_node_tree(&self, access: SessionAccess<'_, '_>) -> Result<ShaderNodeTree> {
        let py = access.raw_python();
        Ok(self
            .node_tree(py)?
            .ok_or_else(|| {
                BlError::ValueError(
                    "Material has no node tree (is `use_nodes` enabled?)".to_string(),
                )
            })?
            .downcast::<ShaderNodeTree>(py)?)
    }

    fn set_base_color(&self, access: SessionAccess<'_, '_>, rgba: [f64; 4]) -> Result<()> {
        self.shader_node_tree(access)?
            .find_node_of::<ShaderNodeBsdfPrincipled>(access)?
            .set_input(access, "Base Color", rgba)
    }

    fn set_pbr(
        &self,
        access: SessionAccess<'_, '_>,
        base_color: [f64; 4],
        metallic: f64,
        roughness: f64,
    ) -> Result<()> {
        let bsdf = self
            .shader_node_tree(access)?
            .find_node_of::<ShaderNodeBsdfPrincipled>(access)?;
        bsdf.set_input(access, "Base Color", base_color)?;
        bsdf.set_input(access, "Metallic", metallic)?;
        bsdf.set_input(access, "Roughness", roughness)?;
        Ok(())
    }

    fn set_base_color_texture(
        &self,
        access: SessionAccess<'_, '_>,
        image_path: &Path,
    ) -> Result<()> {
        let tree = self.shader_node_tree(access)?;
        let image = load_image(access, texture_path(image_path)?, false)?;
        let py = access.raw_python();
        let texture = tree.add_node::<ShaderNodeTexImage>(access)?;
        texture.bind(py).setattr(intern!(py, "image"), &image)?;
        let bsdf = tree.find_node_of::<ShaderNodeBsdfPrincipled>(access)?;
        tree.link(access, &texture, "Color", &bsdf, "Base Color")?;
        Ok(())
    }

    fn set_roughness_texture(
        &self,
        access: SessionAccess<'_, '_>,
        image_path: &Path,
    ) -> Result<()> {
        let tree = self.shader_node_tree(access)?;
        let image = load_image(access, texture_path(image_path)?, true)?;
        let py = access.raw_python();
        let texture = tree.add_node::<ShaderNodeTexImage>(access)?;
        texture.bind(py).setattr(intern!(py, "image"), &image)?;
        let bsdf = tree.find_node_of::<ShaderNodeBsdfPrincipled>(access)?;
        tree.link(access, &texture, "Color", &bsdf, "Roughness")?;
        Ok(())
    }

    fn set_normal_map(&self, access: SessionAccess<'_, '_>, image_path: &Path) -> Result<()> {
        let tree = self.shader_node_tree(access)?;
        let image = load_image(access, texture_path(image_path)?, true)?;
        let py = access.raw_python();
        let texture = tree.add_node::<ShaderNodeTexImage>(access)?;
        texture.bind(py).setattr(intern!(py, "image"), &image)?;
        let normal_map = tree.add_node::<ShaderNodeNormalMap>(access)?;
        tree.link(access, &texture, "Color", &normal_map, "Color")?;
        let bsdf = tree.find_node_of::<ShaderNodeBsdfPrincipled>(access)?;
        tree.link(access, &normal_map, "Normal", &bsdf, "Normal")?;
        Ok(())
    }
}
