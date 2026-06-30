//! Ergonomics for the generated [`World`] newtype — environment background shading.
//!
//! Drives the node-based world's **Background** node (the environment/ambient light), mirroring
//! the material PBR helpers. Obtain (or create) a scene's world via
//! [`SceneExt::ensure_world`](super::scene_ext::SceneExt::ensure_world).
use crate::{error::BlError, result::Result};
use blr_sys::bpy::types::{World, WorldMethods};
use pyo3::{intern, prelude::*};
use std::path::Path;

/// Locates the Background node in a node-based world's tree.
fn background_node<'py>(world: &World, py: Python<'py>) -> Result<Bound<'py, PyAny>> {
    let nodes = world
        .node_tree(py)?
        .bind(py)
        .getattr(intern!(py, "nodes"))?;
    for node in nodes.try_iter()? {
        let node = node?;
        let node_type: String = node.getattr(intern!(py, "type"))?.extract()?;
        if node_type == "BACKGROUND" {
            return Ok(node);
        }
    }
    Err(BlError::ValueError(
        "World has no Background node (is `use_nodes` enabled?)".to_string(),
    ))
}

/// Ergonomic extension methods for the generated [`World`] newtype.
pub trait WorldExt: Sized {
    /// Sets the world Background node's "Color" (RGBA) and "Strength" inputs — the environment
    /// light that lit surfaces receive from every direction.
    fn set_background(&self, py: Python, color: [f64; 4], strength: f64) -> Result<()>;
    /// Loads an image (e.g. an HDRI) from `image_path`, adds an environment-texture node, and links
    /// its color to the Background node's "Color" input. Requires a node-based world.
    fn set_environment_texture(&self, py: Python, image_path: &Path) -> Result<()>;
}

impl WorldExt for World {
    fn set_background(&self, py: Python, color: [f64; 4], strength: f64) -> Result<()> {
        let inputs = background_node(self, py)?.getattr(intern!(py, "inputs"))?;
        inputs
            .get_item("Color")?
            .setattr(intern!(py, "default_value"), color)?;
        inputs
            .get_item("Strength")?
            .setattr(intern!(py, "default_value"), strength)?;
        Ok(())
    }

    fn set_environment_texture(&self, py: Python, image_path: &Path) -> Result<()> {
        let path = image_path.to_str().ok_or_else(|| {
            BlError::ValueError(format!(
                "Environment texture path is not valid UTF-8: {}",
                image_path.display()
            ))
        })?;
        let node_tree = self.node_tree(py)?;
        let nt = node_tree.bind(py);
        let image = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "images"))?
            .call_method1(intern!(py, "load"), (path,))?;
        let environment = nt
            .getattr(intern!(py, "nodes"))?
            .call_method1(intern!(py, "new"), ("ShaderNodeTexEnvironment",))?;
        environment.setattr(intern!(py, "image"), &image)?;
        let color_out = environment
            .getattr(intern!(py, "outputs"))?
            .get_item("Color")?;
        let background_in = background_node(self, py)?
            .getattr(intern!(py, "inputs"))?
            .get_item("Color")?;
        nt.getattr(intern!(py, "links"))?
            .call_method1(intern!(py, "new"), (color_out, background_in))?;
        Ok(())
    }
}
