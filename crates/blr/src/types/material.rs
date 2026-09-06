//! Ergonomics for the generated [`Material`] newtype — creation and basic PBR shading.
//!
//! New materials are node-based (`use_nodes = True`), so the PBR helpers drive the **Principled
//! BSDF** node inside the material's shader node tree rather than the legacy direct
//! `metallic`/`roughness` properties (which only affect the viewport when nodes are enabled). The
//! node is located by kind (`ShaderNodeBsdfPrincipled`) via the node core's
//! [`find_node_of`](crate::types::nodes::NodeTreeExt::find_node_of), so it survives node renames.
use crate::types::{
    nodes::{NodeExt, NodeTreeExt},
    shading_transaction::{
        execute_shader_writes, install_texture, require_shader_readback, ShaderInputWrite,
        TexturePlan,
    },
};
use crate::{error::BlError, result::Result};
use blr_sys::bpy::types::{
    MaterialMethods, Node, NodeSocketColorMethods, NodeSocketFloatFactorMethods,
    ShaderNodeBsdfPrincipled, ShaderNodeTree,
};
use blr_sys::{PyObjectBase, PyTypeMarker};
use pyo3::{intern, prelude::*};
use std::path::Path;

use crate::runtime::SessionAccess;

// Re-exported (publicly) so callers can name the type via `blr::types::Material`; the `pub use`
// also brings `Material` into scope for use within this module.
pub use blr_sys::bpy::types::Material;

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
    ///
    /// If a setter fails after mutation may have begun, restoration of the prior values is
    /// attempted through the exact RNA sockets and the result reports
    /// [`crate::error::BlError::PartialMutation`]. A successful setter must also read back the
    /// requested value; Blender-side clamping or normalization is reported as a partial
    /// mutation and triggers restoration.
    fn set_pbr(
        &self,
        access: SessionAccess<'_, '_>,
        base_color: [f64; 4],
        metallic: f64,
        roughness: f64,
    ) -> Result<()>;
    /// Loads an image from `image_path`, adds a texture node, and links its color to the Principled
    /// BSDF "Base Color" input (a textured base color). Requires a node-based material.
    ///
    /// Each call passes Blender 5.2's `check_existing=false`. A datablock is owned by this call
    /// only when its exact returned RNA identity, or a unique before/after pointer delta, proves
    /// it was created here; pre-existing and ambiguous datablocks are never removed. If a later
    /// graph step fails, rollback removes only that call's exact image and nodes. Failures after
    /// Blender mutation begins return [`crate::error::BlError::PartialMutation`]; if cleanup also
    /// fails, [`crate::error::BlError::PrimaryAndCleanup`] retains both errors and any residual.
    fn set_base_color_texture(
        &self,
        access: SessionAccess<'_, '_>,
        image_path: &Path,
    ) -> Result<()>;
    /// Loads a grayscale image as a non-color data map and links it to the Principled BSDF
    /// "Roughness" input. Requires a node-based material.
    ///
    /// The load passes `check_existing=false`. A newly-created image is owned by this call even
    /// for a path already used elsewhere, but a pre-existing or ambiguous image is never removed.
    /// The image is assigned Blender's `"Non-Color"` space. A pre-existing/shared image is
    /// rejected before graph mutation because changing its colorspace would affect other users.
    /// Mutation or ownership-proof failures return [`crate::error::BlError::PartialMutation`]; if
    /// cleanup also fails, [`crate::error::BlError::PrimaryAndCleanup`] retains both errors and any
    /// residual.
    fn set_roughness_texture(&self, access: SessionAccess<'_, '_>, image_path: &Path)
        -> Result<()>;
    /// Loads a tangent-space normal map (non-color data) through a Normal Map node and links it to
    /// the Principled BSDF "Normal" input. Requires a node-based material.
    ///
    /// The load passes `check_existing=false`. A newly-created image is owned by this call even
    /// for a path already used elsewhere, but a pre-existing or ambiguous image is never removed.
    /// The image is assigned Blender's `"Non-Color"` space. A pre-existing/shared image is
    /// rejected before graph mutation because changing its colorspace would affect other users.
    /// Mutation or ownership-proof failures return [`crate::error::BlError::PartialMutation`]; if
    /// cleanup also fails, [`crate::error::BlError::PrimaryAndCleanup`] retains both errors and any
    /// residual.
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
        let py = access.raw_python();
        let bsdf = self
            .shader_node_tree(access)?
            .find_node_of::<ShaderNodeBsdfPrincipled>(access)?;
        let base_socket =
            bsdf.input_as::<blr_sys::bpy::types::NodeSocketColor>(access, "Base Color")?;
        let base_previous = base_socket.default_value(py)?;
        let base_apply = base_socket.clone_ref(py);
        let base_rollback = base_socket.clone_ref(py);

        let metallic_socket =
            bsdf.input_as::<blr_sys::bpy::types::NodeSocketFloatFactor>(access, "Metallic")?;
        let metallic_previous = metallic_socket.default_value(py)?;
        let metallic_apply = metallic_socket.clone_ref(py);
        let metallic_rollback = metallic_socket.clone_ref(py);

        let roughness_socket =
            bsdf.input_as::<blr_sys::bpy::types::NodeSocketFloatFactor>(access, "Roughness")?;
        let roughness_previous = roughness_socket.default_value(py)?;
        let roughness_apply = roughness_socket.clone_ref(py);
        let roughness_rollback = roughness_socket.clone_ref(py);

        execute_shader_writes(
            "set material PBR",
            [
                ShaderInputWrite::new(
                    move || {
                        base_apply.set_default_value(py, &base_color)?;
                        require_shader_readback(
                            "set material PBR",
                            "Base Color",
                            &base_color,
                            base_apply.default_value(py)?,
                        )
                    },
                    move || {
                        base_rollback.set_default_value(py, &base_previous)?;
                        require_shader_readback(
                            "restore material PBR",
                            "Base Color",
                            &base_previous,
                            base_rollback.default_value(py)?,
                        )
                    },
                ),
                ShaderInputWrite::new(
                    move || {
                        metallic_apply.set_default_value(py, metallic)?;
                        require_shader_readback(
                            "set material PBR",
                            "Metallic",
                            &metallic,
                            metallic_apply.default_value(py)?,
                        )
                    },
                    move || {
                        metallic_rollback.set_default_value(py, metallic_previous)?;
                        require_shader_readback(
                            "restore material PBR",
                            "Metallic",
                            &metallic_previous,
                            metallic_rollback.default_value(py)?,
                        )
                    },
                ),
                ShaderInputWrite::new(
                    move || {
                        roughness_apply.set_default_value(py, roughness)?;
                        require_shader_readback(
                            "set material PBR",
                            "Roughness",
                            &roughness,
                            roughness_apply.default_value(py)?,
                        )
                    },
                    move || {
                        roughness_rollback.set_default_value(py, roughness_previous)?;
                        require_shader_readback(
                            "restore material PBR",
                            "Roughness",
                            &roughness_previous,
                            roughness_rollback.default_value(py)?,
                        )
                    },
                ),
            ],
        )
    }

    fn set_base_color_texture(
        &self,
        access: SessionAccess<'_, '_>,
        image_path: &Path,
    ) -> Result<()> {
        let py = access.raw_python();
        let tree = self.shader_node_tree(access)?;
        let bsdf = tree.find_node_of::<ShaderNodeBsdfPrincipled>(access)?;
        let target: Node = bsdf.bind(py).extract()?;
        install_texture(access, &tree, target, image_path, TexturePlan::BaseColor)
    }

    fn set_roughness_texture(
        &self,
        access: SessionAccess<'_, '_>,
        image_path: &Path,
    ) -> Result<()> {
        let py = access.raw_python();
        let tree = self.shader_node_tree(access)?;
        let bsdf = tree.find_node_of::<ShaderNodeBsdfPrincipled>(access)?;
        let target: Node = bsdf.bind(py).extract()?;
        install_texture(access, &tree, target, image_path, TexturePlan::Roughness)
    }

    fn set_normal_map(&self, access: SessionAccess<'_, '_>, image_path: &Path) -> Result<()> {
        let py = access.raw_python();
        let tree = self.shader_node_tree(access)?;
        let bsdf = tree.find_node_of::<ShaderNodeBsdfPrincipled>(access)?;
        let target: Node = bsdf.bind(py).extract()?;
        install_texture(access, &tree, target, image_path, TexturePlan::Normal)
    }
}
