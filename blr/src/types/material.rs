//! Ergonomics for the generated [`Material`] newtype — creation and basic PBR shading.
//!
//! New materials are node-based (`use_nodes = True`), so the PBR helpers drive the **Principled
//! BSDF** node inside `material.node_tree` rather than the legacy direct `metallic`/`roughness`
//! properties (which only affect the viewport when nodes are enabled). The node is located by its
//! RNA `type == "BSDF_PRINCIPLED"` rather than by name, so it survives node renames/localization.
use crate::{error::BlError, result::Result};
use blr_sys::bpy::types::MaterialMethods;
use pyo3::{intern, prelude::*};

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
}
