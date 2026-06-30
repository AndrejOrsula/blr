//! Ergonomics for the generated [`World`] newtype — environment background shading.
//!
//! Drives the node-based world's **Background** node (the environment/ambient light), mirroring
//! the material PBR helpers. Obtain (or create) a scene's world via
//! [`SceneExt::ensure_world`](super::scene_ext::SceneExt::ensure_world).
use crate::{error::BlError, result::Result};
use blr_sys::bpy::types::{World, WorldMethods};
use pyo3::{intern, prelude::*};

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
}
