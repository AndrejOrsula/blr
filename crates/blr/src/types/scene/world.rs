//! Ergonomics for the generated [`World`] newtype — environment background shading.
//!
//! Drives the node-based world's **Background** node (the environment/ambient light), mirroring
//! the material PBR helpers, through the node core. Obtain (or create) a scene's world via
//! [`SceneExt::ensure_world`](super::scene_ext::SceneExt::ensure_world). The Background node is
//! located by kind (`ShaderNodeBackground`) via
//! [`find_node_of`](crate::types::nodes::NodeTreeExt::find_node_of).
use crate::types::{
    nodes::{NodeExt, NodeTreeExt},
    shading_transaction::{install_texture, TexturePlan},
};
use crate::{error::BlError, result::Result, runtime::SessionAccess};
use blr_sys::bpy::types::{Node, ShaderNodeBackground, ShaderNodeTree, World, WorldMethods};
use blr_sys::PyObjectBase;
use pyo3::prelude::*;
use std::path::Path;

/// Ergonomic extension methods for the generated [`World`] newtype.
pub trait WorldExt: Sized {
    /// Returns this world's node tree typed as a [`ShaderNodeTree`] (worlds are always
    /// shader-node-based), for driving it through the node core.
    fn shader_node_tree(&self, access: SessionAccess<'_, '_>) -> Result<ShaderNodeTree>;
    /// Sets the world Background node's "Color" (RGBA) and "Strength" inputs — the environment
    /// light that lit surfaces receive from every direction.
    fn set_background(
        &self,
        access: SessionAccess<'_, '_>,
        color: [f64; 4],
        strength: f64,
    ) -> Result<()>;
    /// Loads an image (e.g. an HDRI) from `image_path`, adds an environment-texture node, and links
    /// its color to the Background node's "Color" input. Requires a node-based world.
    fn set_environment_texture(
        &self,
        access: SessionAccess<'_, '_>,
        image_path: &Path,
    ) -> Result<()>;
}

impl WorldExt for World {
    fn shader_node_tree(&self, access: SessionAccess<'_, '_>) -> Result<ShaderNodeTree> {
        let py = access.raw_python();
        Ok(self
            .node_tree(py)?
            .ok_or_else(|| {
                BlError::ValueError("World has no node tree (is `use_nodes` enabled?)".to_string())
            })?
            .downcast::<ShaderNodeTree>(py)?)
    }

    fn set_background(
        &self,
        access: SessionAccess<'_, '_>,
        color: [f64; 4],
        strength: f64,
    ) -> Result<()> {
        let background = self
            .shader_node_tree(access)?
            .find_node_of::<ShaderNodeBackground>(access)?;
        background.set_input(access, "Color", color)?;
        background.set_input(access, "Strength", strength)?;
        Ok(())
    }

    fn set_environment_texture(
        &self,
        access: SessionAccess<'_, '_>,
        image_path: &Path,
    ) -> Result<()> {
        let py = access.raw_python();
        let tree = self.shader_node_tree(access)?;
        // Intentionally NOT `check_existing=true`: image colorspace is assigned per role (see
        // `material.rs`'s `load_image`), so reusing one datablock for a path already loaded in a
        // different role would let a later "Non-Color" assignment corrupt an earlier sRGB texture
        // that shares the path. Distinct datablocks are required for correctness; safe role-aware
        // reuse is a tracked future enhancement.
        let background = tree.find_node_of::<ShaderNodeBackground>(access)?;
        let target: Node = background.bind(py).extract()?;
        install_texture(access, &tree, target, image_path, TexturePlan::Environment)
    }
}
