//! Runtime integration for the shader slice: material + world ergonomics rebuilt on the node core.
//!
//! `#[ignore]`d because they need a live embedded `bpy`, which stays bound to one thread while
//! libtest gives every `#[test]` a fresh one — so run ONE test per process inside the bpy
//! container: `cargo test -p blr --features python --test shader -- --ignored <test_name>`.

#[cfg(test)]
mod tests {
    use blr::blr_sys::bpy::types::{
        Material, NodeSocketColor, NodeSocketFloatFactor, NodeSocketFloatFactorMethods,
        ShaderNodeBackground, ShaderNodeBsdfPrincipled, ShaderNodeTexImage,
        ShaderNodeTexImageMethods, World,
    };
    use blr::prelude::*;
    use blr::{error::BlError, NodeSocketFloat};
    use pyo3::{intern, prelude::*};
    use std::path::PathBuf;

    /// Seeds a tiny PNG on disk via bpy so the load-from-path material/world methods have a file.
    fn seed_png(py: Python, path: &str) -> BlResult<()> {
        let image = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "images"))?
            .call_method1(intern!(py, "new"), ("seed", 2, 2))?;
        image.setattr(intern!(py, "filepath_raw"), path)?;
        image.setattr(intern!(py, "file_format"), "PNG")?;
        image.call_method0(intern!(py, "save"))?;
        Ok(())
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn shader_material_and_world_on_core() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let _blend = BlendProject::empty(&session)?;

            // Material PBR via the refactored core path.
            let material = Material::new(access, "M")?;
            material.set_pbr(access, [0.8, 0.1, 0.1, 1.0], 0.25, 0.7)?;
            let bsdf = material
                .shader_node_tree(access)?
                .find_node_of::<ShaderNodeBsdfPrincipled>(access)?;
            let roughness: f64 = bsdf
                .input(access, "Roughness")?
                .downcast::<NodeSocketFloatFactor>(py)?
                .default_value(py)?;
            assert!(
                (roughness - 0.7).abs() < 1e-6,
                "roughness round-trip (got {roughness})"
            );

            // set_base_color (standalone, non-texture) writes the BSDF Base Color; read it back.
            material.set_base_color(access, [0.2, 0.4, 0.6, 1.0])?;
            let base = bsdf
                .input_as::<NodeSocketColor>(access, "Base Color")?
                .default_value(py)?;
            assert!(
                (base[0] - 0.2).abs() < 1e-6
                    && (base[1] - 0.4).abs() < 1e-6
                    && (base[2] - 0.6).abs() < 1e-6,
                "set_base_color round-trip (got {base:?})"
            );

            // Base-color texture: adds a TexImage node and links it to Base Color.
            // Per-test unique temporary directory: parallel or leftover runs must not
            // collide on a fixed file name (auto-cleaned when `tmp` drops).
            let tmp = tempfile::tempdir().expect("temp dir");
            let png = tmp.path().join("seed.png");
            let png = png.to_str().expect("temp path is UTF-8");
            seed_png(py, png)?;
            let images = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "images"))?;
            let material_tree = material.shader_node_tree(access)?;
            let image_count = images.len()?;
            let node_count = material_tree.nodes(py)?.len(py)?;
            let link_count = material_tree.links(py)?.len(py)?;
            material.set_base_color_texture(access, &PathBuf::from(png))?;
            assert_eq!(images.len()?, image_count + 1);
            assert_eq!(material_tree.nodes(py)?.len(py)?, node_count + 1);
            assert_eq!(material_tree.links(py)?.len(py)?, link_count + 1);
            assert!(
                bsdf.input(access, "Base Color")?.is_linked(py)?,
                "Base Color input linked after texture"
            );
            // A TexImage node now exists in the tree (find_node_of succeeds).
            let base_texture = material
                .shader_node_tree(access)?
                .find_node_of::<ShaderNodeTexImage>(access)?;
            let base_image = base_texture
                .image(py)?
                .ok_or_else(|| BlError::ValueError("base texture has no image".to_owned()))?;
            let base_image_ptr: usize = base_image
                .bind(py)
                .call_method0(intern!(py, "as_pointer"))?
                .extract()?;

            // Normal map uses the exact same path as the base-color texture. The additional image
            // proves shader texture loads use `check_existing=false`, so each operation owns its
            // role-specific datablock.
            let image_count = images.len()?;
            let node_count = material_tree.nodes(py)?.len(py)?;
            let link_count = material_tree.links(py)?.len(py)?;
            material.set_normal_map(access, &PathBuf::from(png))?;
            assert_eq!(images.len()?, image_count + 1);
            assert_eq!(material_tree.nodes(py)?.len(py)?, node_count + 2);
            assert_eq!(material_tree.links(py)?.len(py)?, link_count + 2);
            assert!(
                bsdf.input(access, "Normal")?.is_linked(py)?,
                "Normal input linked after normal map"
            );
            let image_ptrs = material_tree
                .nodes(py)?
                .iter(py)?
                .into_iter()
                .filter_map(|node| {
                    let is_image = node
                        .bind(py)
                        .getattr(intern!(py, "bl_idname"))
                        .ok()?
                        .extract::<String>()
                        .ok()?
                        == "ShaderNodeTexImage";
                    if !is_image {
                        return None;
                    }
                    let image = node
                        .downcast::<ShaderNodeTexImage>(py)
                        .ok()?
                        .image(py)
                        .ok()??;
                    image
                        .bind(py)
                        .call_method0(intern!(py, "as_pointer"))
                        .ok()?
                        .extract::<usize>()
                        .ok()
                })
                .collect::<Vec<_>>();
            assert_eq!(image_ptrs.len(), 2, "both image nodes have an image");
            assert!(
                image_ptrs.contains(&base_image_ptr),
                "base image identity remains attached"
            );
            assert!(
                image_ptrs.iter().any(|pointer| *pointer != base_image_ptr),
                "same-path normal map owns a distinct image datablock"
            );

            // World background via the refactored core path.
            let world: World = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "worlds"))?
                .call_method1(intern!(py, "new"), ("W",))?
                .extract()?;
            world.set_use_nodes(py, true)?;
            world.set_background(access, [0.05, 0.05, 0.05, 1.0], 2.0)?;
            let background = world
                .shader_node_tree(access)?
                .find_node_of::<ShaderNodeBackground>(access)?;
            let strength: f64 = background
                .input(access, "Strength")?
                .downcast::<NodeSocketFloat>(py)?
                .default_value(py)?;
            assert!(
                (strength - 2.0).abs() < 1e-6,
                "world background strength round-trip (got {strength})"
            );
            let world_tree = world.shader_node_tree(access)?;
            let image_count = images.len()?;
            let node_count = world_tree.nodes(py)?.len(py)?;
            let link_count = world_tree.links(py)?.len(py)?;
            world.set_environment_texture(access, &PathBuf::from(png))?;
            assert_eq!(images.len()?, image_count + 1);
            assert_eq!(world_tree.nodes(py)?.len(py)?, node_count + 1);
            assert_eq!(world_tree.links(py)?.len(py)?, link_count + 1);
            assert!(
                background.input(access, "Color")?.is_linked(py)?,
                "world Background Color linked after environment texture"
            );

            // find_node_of miss contract: clear the material tree, expect a ValueError.
            let tree = material.shader_node_tree(access)?;
            tree.bind(py)
                .getattr(intern!(py, "nodes"))?
                .call_method0(intern!(py, "clear"))?;
            assert!(
                matches!(
                    tree.find_node_of::<ShaderNodeBsdfPrincipled>(access),
                    Err(BlError::ValueError(_))
                ),
                "find_node_of on an empty tree must be a ValueError"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn material_texture_colorspace_and_metallic() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let _blend = BlendProject::empty(&session)?;
            // Per-test unique temporary directory (see shader_material_and_world_on_core).
            let tmp = tempfile::tempdir().expect("temp dir");
            let color_png = tmp.path().join("color.png");
            let color_png = color_png.to_str().expect("temp path is UTF-8");
            let rough_png = tmp.path().join("rough.png");
            let rough_png = rough_png.to_str().expect("temp path is UTF-8");
            seed_png(py, color_png)?;
            seed_png(py, rough_png)?;

            // Helper: read the colorspace name of a tree's (single) image-texture node.
            fn tex_colorspace(
                access: SessionAccess<'_, '_>,
                tree: &blr::blr_sys::bpy::types::ShaderNodeTree,
            ) -> BlResult<String> {
                let py = access.raw_python();
                let tex = tree.find_node_of::<ShaderNodeTexImage>(access)?;
                Ok(tex
                    .bind(py)
                    .getattr(intern!(py, "image"))?
                    .getattr(intern!(py, "colorspace_settings"))?
                    .getattr(intern!(py, "name"))?
                    .extract()?)
            }

            // Roughness texture: image loaded as Non-Color data, linked to the Roughness input.
            let rough_mat = Material::new(access, "Rough")?;
            let images = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "images"))?;
            let image_count = images.len()?;
            rough_mat.set_roughness_texture(access, &PathBuf::from(rough_png))?;
            assert_eq!(images.len()?, image_count + 1);
            let rough_tree = rough_mat.shader_node_tree(access)?;
            assert!(
                rough_tree
                    .find_node_of::<ShaderNodeBsdfPrincipled>(access)?
                    .input(access, "Roughness")?
                    .is_linked(py)?,
                "Roughness input linked after roughness texture"
            );
            assert_eq!(
                tex_colorspace(access, &rough_tree)?,
                "Non-Color",
                "roughness map image is Non-Color data"
            );

            // Base-color texture: image keeps its default (color) colorspace.
            let color_mat = Material::new(access, "Color")?;
            color_mat.set_base_color_texture(access, &PathBuf::from(color_png))?;
            assert_ne!(
                tex_colorspace(access, &color_mat.shader_node_tree(access)?)?,
                "Non-Color",
                "base-color texture keeps its color colorspace"
            );

            // set_pbr writes Metallic too (not just Roughness).
            let pbr_mat = Material::new(access, "Pbr")?;
            pbr_mat.set_pbr(access, [0.8, 0.1, 0.1, 1.0], 0.25, 0.7)?;
            let metallic: f64 = pbr_mat
                .shader_node_tree(access)?
                .find_node_of::<ShaderNodeBsdfPrincipled>(access)?
                .input(access, "Metallic")?
                .downcast::<NodeSocketFloatFactor>(py)?
                .default_value(py)?;
            assert!(
                (metallic - 0.25).abs() < 1e-6,
                "set_pbr metallic round-trip (got {metallic})"
            );
            Ok(())
        })
    }
}
