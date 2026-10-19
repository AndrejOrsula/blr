//! Ergonomics for the generated [`World`] newtype — environment background shading.
//!
//! Drives the node-based world's **Background** node (the environment/ambient light), mirroring
//! the material PBR helpers, through the node core. Obtain (or create) a scene's world via
//! [`SceneExt::ensure_world`](super::scene_ext::SceneExt::ensure_world). The Background node is
//! located by kind (`ShaderNodeBackground`) via
//! [`find_node_of`](crate::types::nodes::NodeTreeExt::find_node_of).
use crate::types::{
    nodes::{NodeExt, NodeTreeExt},
    shading_transaction::{
        ShaderInputWrite, TexturePlan, execute_shader_writes, install_texture,
        require_shader_readback, validate_shader_inputs,
    },
};
use crate::{error::BlError, result::Result, runtime::SessionAccess};
use blr_sys::bpy::types::{
    Node, NodeSocketColorMethods, NodeSocketFloatMethods, ShaderNodeBackground, ShaderNodeTree,
    World, WorldMethods,
};
use blr_sys::{PyObjectBase, PyTypeMarker};
use pyo3::prelude::*;
use std::path::Path;

/// Ergonomic extension methods for the generated [`World`] newtype.
pub trait WorldExt: Sized {
    /// Returns this world's node tree typed as a [`ShaderNodeTree`] (worlds are always
    /// shader-node-based), for driving it through the node core.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if the world has no node tree, and propagates the Python
    /// error if reading `node_tree` fails or the tree is not a `ShaderNodeTree`.
    fn shader_node_tree(&self, access: SessionAccess<'_, '_>) -> Result<ShaderNodeTree>;
    /// Sets the world Background node's "Color" (RGBA) and "Strength" inputs — the environment
    /// light that lit surfaces receive from every direction.
    ///
    /// If a setter fails after mutation may have begun, restoration of the prior values is
    /// attempted through the exact RNA sockets and the result reports
    /// [`crate::error::BlError::PartialMutation`]. A successful setter must also read back the
    /// requested value; Blender-side clamping or normalization is reported as a partial
    /// mutation and triggers restoration.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] for a non-finite value before Blender is accessed, or if the
    /// world has no node tree or Background node. It propagates the Python error if the tree is not
    /// a `ShaderNodeTree`. Missing or wrongly typed "Color" and "Strength" sockets and failed reads
    /// of their current values are returned before any write. A failed write or a readback that
    /// differs from the request is reported as [`BlError::PartialMutation`] after attempting to
    /// restore the previous values; a restore failure is retained alongside it.
    fn set_background(
        &self,
        access: SessionAccess<'_, '_>,
        color: [f64; 4],
        strength: f64,
    ) -> Result<()>;
    /// Loads an image (e.g. an HDRI) from `image_path`, adds an environment-texture node, and links
    /// its color to the Background node's "Color" input. Requires a node-based world.
    ///
    /// Each call passes Blender 5.2's `check_existing=false`. A datablock is owned by this call
    /// only when its exact returned RNA identity, or a unique before/after pointer delta, proves
    /// it was created here; pre-existing and ambiguous datablocks are never removed. If a later
    /// graph step fails, rollback removes only that call's exact image and nodes. Failures after
    /// Blender mutation begins return [`crate::error::BlError::PartialMutation`]; if cleanup also
    /// fails, [`crate::error::BlError::PrimaryAndCleanup`] retains both errors and any residual.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if the world has no node tree or that tree has no Background
    /// node, and propagates the Python error if the tree is not a `ShaderNodeTree`. Returns
    /// [`BlError::ValueError`] before Blender mutation if `image_path` is not valid UTF-8. Failures
    /// after the image load begins are reported as [`BlError::PartialMutation`], or as
    /// [`BlError::PrimaryAndCleanup`] when rollback of this call's image and nodes also fails.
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
        validate_shader_inputs(&[color[0], color[1], color[2], color[3], strength])?;
        let py = access.raw_python();
        let background = self
            .shader_node_tree(access)?
            .find_node_of::<ShaderNodeBackground>(access)?;
        let color_socket =
            background.input_as::<blr_sys::bpy::types::NodeSocketColor>(access, "Color")?;
        let color_previous = color_socket.default_value(py)?;
        let color_apply = color_socket.clone_ref(py);
        let color_rollback = color_socket.clone_ref(py);

        let strength_socket =
            background.input_as::<blr_sys::bpy::types::NodeSocketFloat>(access, "Strength")?;
        let strength_previous = strength_socket.default_value(py)?;
        let strength_apply = strength_socket.clone_ref(py);
        let strength_rollback = strength_socket.clone_ref(py);

        execute_shader_writes(
            "set world background",
            [
                ShaderInputWrite::new(
                    move || {
                        color_apply.set_default_value(py, &color)?;
                        require_shader_readback(
                            "set world background",
                            "Color",
                            &color,
                            color_apply.default_value(py)?,
                        )
                    },
                    move || {
                        color_rollback.set_default_value(py, &color_previous)?;
                        require_shader_readback(
                            "restore world background",
                            "Color",
                            &color_previous,
                            color_rollback.default_value(py)?,
                        )
                    },
                ),
                ShaderInputWrite::new(
                    move || {
                        strength_apply.set_default_value(py, strength)?;
                        require_shader_readback(
                            "set world background",
                            "Strength",
                            &strength,
                            strength_apply.default_value(py)?,
                        )
                    },
                    move || {
                        strength_rollback.set_default_value(py, strength_previous)?;
                        require_shader_readback(
                            "restore world background",
                            "Strength",
                            &strength_previous,
                            strength_rollback.default_value(py)?,
                        )
                    },
                ),
            ],
        )
    }

    fn set_environment_texture(
        &self,
        access: SessionAccess<'_, '_>,
        image_path: &Path,
    ) -> Result<()> {
        let py = access.raw_python();
        let tree = self.shader_node_tree(access)?;
        // The shared texture backend explicitly passes `check_existing=false`: image colorspace is
        // assigned per role, so reusing one datablock for a path already loaded in a different
        // role would let a later "Non-Color" assignment corrupt an earlier sRGB texture.
        let background = tree.find_node_of::<ShaderNodeBackground>(access)?;
        let target: Node = background.bind(py).extract()?;
        install_texture(access, &tree, target, image_path, TexturePlan::Environment)
    }
}
