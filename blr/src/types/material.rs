//! Ergonomics for the generated [`Material`] newtype — creation and basic PBR shading.
//!
//! New materials are node-based (`use_nodes = True`), so the PBR helpers drive the **Principled
//! BSDF** node inside `material.node_tree` rather than the legacy direct `metallic`/`roughness`
//! properties (which only affect the viewport when nodes are enabled). The node is located by its
//! RNA `type == "BSDF_PRINCIPLED"` rather than by name, so it survives node renames/localization.
use crate::{error::BlError, result::Result};
use blr_sys::bpy::types::MaterialMethods;
use pyo3::{intern, prelude::*};
use std::path::Path;

// Re-exported (publicly) so callers can name the type via `blr::types::Material`; the `pub use`
// also brings `Material` into scope for use within this module.
pub use blr_sys::bpy::types::Material;

/// Locates the Principled BSDF node in a node-based material's tree.
fn principled_node<'py>(material: &Material, py: Python<'py>) -> Result<Bound<'py, PyAny>> {
    let nodes = material
        .node_tree(py)?
        .bind(py)
        .getattr(intern!(py, "nodes"))?;
    for node in nodes.try_iter()? {
        let node = node?;
        let node_type: String = node.getattr(intern!(py, "type"))?.extract()?;
        if node_type == "BSDF_PRINCIPLED" {
            return Ok(node);
        }
    }
    Err(BlError::ValueError(
        "Material has no Principled BSDF node (is `use_nodes` enabled?)".to_string(),
    ))
}

/// Returns the filepath as `&str`, erroring on non-UTF-8.
fn texture_path(image_path: &Path) -> Result<&str> {
    image_path.to_str().ok_or_else(|| {
        BlError::ValueError(format!(
            "Texture path is not valid UTF-8: {}",
            image_path.display()
        ))
    })
}

/// Loads an image from `path`, adds a `ShaderNodeTexImage` node to the bound node tree `nt`, and
/// returns it. `data` marks a non-color data map (roughness/normal/etc.), which must be read
/// linearly, so the image colorspace is set to "Non-Color".
fn add_image_texture<'py>(
    nt: &Bound<'py, PyAny>,
    py: Python<'py>,
    path: &str,
    data: bool,
) -> Result<Bound<'py, PyAny>> {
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
    let texture = nt
        .getattr(intern!(py, "nodes"))?
        .call_method1(intern!(py, "new"), ("ShaderNodeTexImage",))?;
    texture.setattr(intern!(py, "image"), &image)?;
    Ok(texture)
}

/// Ergonomic extension methods for the generated [`Material`] newtype.
///
/// Bring this trait into scope to create and shade materials, e.g. `use blr::types::MaterialExt;`
/// then `let mat = Material::new(py, "Red")?; mat.set_base_color(py, [0.8, 0.1, 0.1, 1.0])?;`.
pub trait MaterialExt: Sized {
    /// Creates a new node-based material registered in `bpy.data.materials` and enables nodes.
    fn new(py: Python, name: &str) -> Result<Self>;
    /// Sets the Principled BSDF "Base Color" input (linear RGBA). Render-correct PBR path.
    fn set_base_color(&self, py: Python, rgba: [f64; 4]) -> Result<()>;
    /// Sets the Principled BSDF "Base Color", "Metallic" and "Roughness" inputs in one call.
    fn set_pbr(
        &self,
        py: Python,
        base_color: [f64; 4],
        metallic: f64,
        roughness: f64,
    ) -> Result<()>;
    /// Loads an image from `image_path`, adds a texture node, and links its color to the Principled
    /// BSDF "Base Color" input (a textured base color). Requires a node-based material.
    fn set_base_color_texture(&self, py: Python, image_path: &Path) -> Result<()>;
    /// Loads a grayscale image as a non-color data map and links it to the Principled BSDF
    /// "Roughness" input. Requires a node-based material.
    fn set_roughness_texture(&self, py: Python, image_path: &Path) -> Result<()>;
    /// Loads a tangent-space normal map (non-color data) through a Normal Map node and links it to
    /// the Principled BSDF "Normal" input. Requires a node-based material.
    fn set_normal_map(&self, py: Python, image_path: &Path) -> Result<()>;
}

impl MaterialExt for Material {
    fn new(py: Python, name: &str) -> Result<Material> {
        let material: Material = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "materials"))?
            .call_method1(intern!(py, "new"), (name,))?
            .extract()?;
        material.set_use_nodes(py, true)?;
        Ok(material)
    }

    fn set_base_color(&self, py: Python, rgba: [f64; 4]) -> Result<()> {
        principled_node(self, py)?
            .getattr(intern!(py, "inputs"))?
            .get_item("Base Color")?
            .setattr(intern!(py, "default_value"), rgba)?;
        Ok(())
    }

    fn set_pbr(
        &self,
        py: Python,
        base_color: [f64; 4],
        metallic: f64,
        roughness: f64,
    ) -> Result<()> {
        let inputs = principled_node(self, py)?.getattr(intern!(py, "inputs"))?;
        inputs
            .get_item("Base Color")?
            .setattr(intern!(py, "default_value"), base_color)?;
        inputs
            .get_item("Metallic")?
            .setattr(intern!(py, "default_value"), metallic)?;
        inputs
            .get_item("Roughness")?
            .setattr(intern!(py, "default_value"), roughness)?;
        Ok(())
    }

    fn set_base_color_texture(&self, py: Python, image_path: &Path) -> Result<()> {
        let node_tree = self.node_tree(py)?;
        let nt = node_tree.bind(py);
        let texture = add_image_texture(nt, py, texture_path(image_path)?, false)?;
        let color_out = texture.getattr(intern!(py, "outputs"))?.get_item("Color")?;
        let base_color_in = principled_node(self, py)?
            .getattr(intern!(py, "inputs"))?
            .get_item("Base Color")?;
        nt.getattr(intern!(py, "links"))?
            .call_method1(intern!(py, "new"), (color_out, base_color_in))?;
        Ok(())
    }

    fn set_roughness_texture(&self, py: Python, image_path: &Path) -> Result<()> {
        let node_tree = self.node_tree(py)?;
        let nt = node_tree.bind(py);
        let texture = add_image_texture(nt, py, texture_path(image_path)?, true)?;
        let color_out = texture.getattr(intern!(py, "outputs"))?.get_item("Color")?;
        let roughness_in = principled_node(self, py)?
            .getattr(intern!(py, "inputs"))?
            .get_item("Roughness")?;
        nt.getattr(intern!(py, "links"))?
            .call_method1(intern!(py, "new"), (color_out, roughness_in))?;
        Ok(())
    }

    fn set_normal_map(&self, py: Python, image_path: &Path) -> Result<()> {
        let node_tree = self.node_tree(py)?;
        let nt = node_tree.bind(py);
        let texture = add_image_texture(nt, py, texture_path(image_path)?, true)?;
        let normal_map = nt
            .getattr(intern!(py, "nodes"))?
            .call_method1(intern!(py, "new"), ("ShaderNodeNormalMap",))?;
        let links = nt.getattr(intern!(py, "links"))?;
        // texture color -> Normal Map node's color input
        links.call_method1(
            intern!(py, "new"),
            (
                texture.getattr(intern!(py, "outputs"))?.get_item("Color")?,
                normal_map
                    .getattr(intern!(py, "inputs"))?
                    .get_item("Color")?,
            ),
        )?;
        // Normal Map node's normal output -> Principled "Normal" input
        let normal_in = principled_node(self, py)?
            .getattr(intern!(py, "inputs"))?
            .get_item("Normal")?;
        links.call_method1(
            intern!(py, "new"),
            (
                normal_map
                    .getattr(intern!(py, "outputs"))?
                    .get_item("Normal")?,
                normal_in,
            ),
        )?;
        Ok(())
    }
}
