//! Runtime integration for the shader slice: material + world ergonomics rebuilt on the node core.
//!
//! `#[ignore]`d because they need a live embedded `bpy`, which stays bound to one thread while
//! libtest gives every `#[test]` a fresh one — so run ONE test per process inside the bpy
//! container: `bash scripts/run_live_tests.sh --only shader`.

#[cfg(test)]
mod tests {
    use blr::blr_sys::PyObjectBase;
    use blr::blr_sys::bpy::types::{
        Material, NodeSocketColor, NodeSocketColorMethods, NodeSocketFloatFactor, NodeTreeMethods,
        ShaderNodeBackground, ShaderNodeBsdfPrincipled, ShaderNodeTexImage,
        ShaderNodeTexImageMethods, World,
    };
    use blr::error::BlError;
    use blr::project::BlendProject;
    use blr::raw::blr_sys::bpy::types::NodeSocketMethods;
    use blr::result::BlResult;
    use blr::runtime::{BlenderSession, SessionAccess};
    use blr::types::{MaterialExt, NodeExt, NodeTreeExt, Object, PrimitiveUvs};
    use blr::{NodeSocketFloat, bpy};
    use blr_sys::bpy::types::ShaderNodeTree;
    use pyo3::exceptions::PyRuntimeError;
    use pyo3::intern;
    use pyo3::prelude::{PyResult, Python};
    use pyo3::types::PyAnyMethods;
    use std::path::PathBuf;

    /// Seeds a tiny PNG on disk via bpy so the load-from-path material/world methods have a file.
    fn seed_png(py: Python<'_>, path: &str) -> BlResult<()> {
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
    #[allow(
        clippy::float_cmp,
        reason = "rollback must restore the exact previously stored socket floats"
    )]
    fn material_base_color_clamping_restores_prior_value() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let _blend = BlendProject::empty(&session)?;

            let material = Material::try_new(access, "Base Color Transaction")?;
            let bsdf = material
                .shader_node_tree(access)?
                .find_node_of::<ShaderNodeBsdfPrincipled>(access)?;
            let base_color = bsdf.input_as::<NodeSocketColor>(access, "Base Color")?;

            material.set_base_color(access, [0.2, 0.4, 0.6, 0.8])?;
            let ordinary = base_color.default_value(py)?;
            assert!(
                ordinary
                    .iter()
                    .zip([0.2, 0.4, 0.6, 0.8])
                    .all(|(actual, expected)| (actual - expected).abs() < 1e-6),
                "in-range Base Color did not round-trip: {ordinary:?}"
            );

            let error = material
                .set_base_color(access, [-0.5, 0.2, 0.3, 1.0])
                .expect_err("Blender clamps a negative Base Color channel");
            assert!(
                matches!(error, BlError::PartialMutation { .. }),
                "clamped Base Color must be reported as a partial mutation: {error:?}"
            );
            assert_eq!(
                base_color.default_value(py)?,
                ordinary,
                "clamped write must restore the exact previous socket value"
            );
            Ok(())
        })
    }

    /// Asserts that a zone builder failed at its first step: Blender's `nodes.new` raised for the
    /// zone input node type, so no node was created and the zone transaction confirmed no step.
    fn assert_zone_input_rejected(py: Python<'_>, operation: &str, result: BlResult<()>) {
        let Err(error) = result else {
            panic!("{operation} must fail on a compositor tree");
        };
        let BlError::PartialMutation {
            operation: actual,
            completed_steps: 0,
            source,
        } = &error
        else {
            panic!("{operation} must fail before its first confirmed step: {error:?}");
        };
        assert_eq!(*actual, operation, "{error:?}");
        assert!(
            matches!(
                source.as_ref(),
                BlError::PartialMutation { operation: "add node", completed_steps: 0, source }
                    if matches!(source.as_ref(), BlError::PyError(python) if python.is_instance_of::<PyRuntimeError>(py))
            ),
            "{operation} must fail because Blender's nodes.new raised RuntimeError: {error:?}"
        );
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn zone_families_match_shader_and_dynamic_tree_support() -> BlResult<()> {
        use blr::blr_sys::bpy::types::NodeMethods;
        use blr::types::{
            GeometryNodeRepeatInputExt, NodeClosureInputExt, NodeTreeClosureExt, NodeTreeNewExt,
            NodeTreeRepeatExt, NodeTreeSimulationExt,
        };

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let _blend = BlendProject::empty(&session)?;

            let shader = ShaderNodeTree::try_new(access, "ShaderZones")?;
            let (repeat_input, repeat_output) = shader.add_repeat_zone(access)?;
            assert_eq!(
                repeat_input.paired_output_node(access)?.name(py)?,
                repeat_output.name(py)?,
            );
            let (closure_input, closure_output) = shader.add_closure_zone(access)?;
            assert_eq!(
                closure_input.paired_output_node(access)?.name(py)?,
                closure_output.name(py)?,
            );

            let geometry = blr::GeometryNodeTree::try_new(access, "DynamicGeometryZones")?;
            let dynamic_geometry =
                blr::NodeTree::from_py_any(geometry.into_py_any().into_bound(py))?;
            dynamic_geometry.add_repeat_zone(access)?;
            dynamic_geometry.add_closure_zone(access)?;
            dynamic_geometry.add_simulation_zone(access)?;

            // A dynamic base handle retains runtime checks for Blender-unsupported families.
            let compositor =
                blr::CompositorNodeTree::try_new(access, "UnsupportedCompositorZones")?;
            let dynamic = blr::NodeTree::from_py_any(compositor.into_py_any().into_bound(py))?;
            let before = dynamic.nodes(py)?.len(py)?;
            assert_zone_input_rejected(
                py,
                "add repeat zone",
                dynamic.add_repeat_zone(access).map(drop),
            );
            assert_zone_input_rejected(
                py,
                "add closure zone",
                dynamic.add_closure_zone(access).map(drop),
            );
            assert_zone_input_rejected(
                py,
                "add simulation zone",
                dynamic.add_simulation_zone(access).map(drop),
            );
            assert_eq!(dynamic.nodes(py)?.len(py)?, before);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn material_base_color_invalidates_evaluated_reservations() -> BlResult<()> {
        use blr::types::ObjectExt;
        use blr::{MeshGeometryExt, ObjectPrimitivesExt};

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let _blend = BlendProject::empty(&session)?;
            let material = Material::try_new(access, "Reservation Invalidation")?;

            let successful_cube = Object::try_new_mesh_primitive_cube(
                access,
                2.0,
                PrimitiveUvs::Generate,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )?;
            let depsgraph = bpy::evaluated_depsgraph_get(py)?;
            let mut success_reservation = successful_cube.evaluated_mesh(access, &depsgraph)?;
            material.set_base_color(access, [0.2, 0.4, 0.6, 1.0])?;
            let success_invalidated = matches!(
                success_reservation.positions(access),
                Err(BlError::ValueError(message)) if message.contains("invalidated")
            );
            let success_close_invalidated = matches!(
                success_reservation.close(access),
                Err(BlError::ValueError(message)) if message.contains("cleanup is unavailable")
            );

            let failed_cube = Object::try_new_mesh_primitive_cube(
                access,
                2.0,
                PrimitiveUvs::Generate,
                [3.0, 0.0, 0.0],
                [0.0; 3],
                [1.0; 3],
            )?;
            let depsgraph = bpy::evaluated_depsgraph_get(py)?;
            let mut failure_reservation = failed_cube.evaluated_mesh(access, &depsgraph)?;
            let error = material
                .set_base_color(access, [-0.5, 0.2, 0.3, 1.0])
                .expect_err("Blender clamps a negative Base Color channel");
            assert!(
                matches!(error, BlError::PartialMutation { .. }),
                "clamped Base Color write is reported as a partial mutation"
            );
            let failure_invalidated = matches!(
                failure_reservation.positions(access),
                Err(BlError::ValueError(message)) if message.contains("invalidated")
            );
            let failure_close_invalidated = matches!(
                failure_reservation.close(access),
                Err(BlError::ValueError(message)) if message.contains("cleanup is unavailable")
            );

            assert!(
                success_invalidated && success_close_invalidated,
                "successful set_base_color must invalidate a held reservation"
            );
            assert!(
                failure_invalidated && failure_close_invalidated,
                "uncertain set_base_color must invalidate a held reservation"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    #[expect(
        clippy::too_many_lines,
        reason = "linear live-Blender scenario builds and checks material and world in one sequence"
    )]
    fn shader_material_and_world_on_core() -> BlResult<()> {
        use blr::blr_sys::bpy::types::{
            NodeSocketFloatFactorMethods, NodeSocketFloatMethods, WorldMethods,
        };
        use blr::types::WorldExt;

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let _blend = BlendProject::empty(&session)?;

            // Material PBR via the refactored core path.
            let material = Material::try_new(access, "M")?;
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

            // A link remains authoritative while the default value is updated as its fallback.
            material.set_base_color(access, [0.3, 0.5, 0.7, 0.9])?;
            assert!(
                bsdf.input(access, "Base Color")?.is_linked(py)?,
                "setting the linked Base Color fallback must preserve its link"
            );
            let fallback = bsdf
                .input_as::<NodeSocketColor>(access, "Base Color")?
                .default_value(py)?;
            assert!(
                fallback
                    .iter()
                    .zip([0.3, 0.5, 0.7, 0.9])
                    .all(|(actual, expected)| (actual - expected).abs() < 1e-6),
                "linked Base Color fallback did not round-trip: {fallback:?}"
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
            let mut image_ptrs = Vec::new();
            for node in material_tree.nodes(py)?.iter(py)? {
                let node_type: String =
                    node.bind(py).getattr(intern!(py, "bl_idname"))?.extract()?;
                if node_type != "ShaderNodeTexImage" {
                    continue;
                }
                let Some(image) = node.downcast::<ShaderNodeTexImage>(py)?.image(py)? else {
                    continue;
                };
                let pointer: usize = image
                    .bind(py)
                    .call_method0(intern!(py, "as_pointer"))?
                    .extract()?;
                image_ptrs.push(pointer);
            }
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
    #[expect(
        clippy::too_many_lines,
        reason = "linear live-Blender scenario checks shared-image reuse and preservation in order"
    )]
    fn borrowed_base_color_image_reuses_and_preserves_shared_image() -> BlResult<()> {
        use blr::ImageExt;
        use blr::types::Image;

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let _blend = BlendProject::empty(&session)?;
            let images = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "images"))?;
            let borrowed = Image::try_new(access, "Borrowed Shared Base Color", 2, 2)?;
            let borrowed_ptr: usize = borrowed
                .bind(py)
                .call_method0(intern!(py, "as_pointer"))?
                .extract()?;
            let borrowed_name: String =
                borrowed.bind(py).getattr(intern!(py, "name"))?.extract()?;
            let borrowed_colorspace: String = borrowed
                .bind(py)
                .getattr(intern!(py, "colorspace_settings"))?
                .getattr(intern!(py, "name"))?
                .extract()?;
            let image_count = images.len()?;

            for name in ["Borrowed Base Color A", "Borrowed Base Color B"] {
                let material = Material::try_new(access, name)?;
                let tree = material.shader_node_tree(access)?;
                let nodes_before = tree.nodes(py)?.len(py)?;
                let links_before = tree.links(py)?.len(py)?;
                material.set_base_color_image(access, &borrowed)?;
                assert_eq!(images.len()?, image_count, "borrowed calls add no images");
                assert_eq!(tree.nodes(py)?.len(py)?, nodes_before + 1);
                assert_eq!(tree.links(py)?.len(py)?, links_before + 1);
                let texture = tree.find_node_of::<ShaderNodeTexImage>(access)?;
                let attached = texture
                    .image(py)?
                    .ok_or_else(|| BlError::ValueError("borrowed image was not bound".into()))?;
                assert_eq!(
                    attached
                        .bind(py)
                        .call_method0(intern!(py, "as_pointer"))?
                        .extract::<usize>()?,
                    borrowed_ptr,
                    "each material uses the exact borrowed image"
                );
            }

            let failed_material = Material::try_new(access, "Borrowed Base Color Occupied")?;
            let tmp = tempfile::tempdir().expect("temp dir");
            let png = tmp.path().join("occupied.png");
            let png = png.to_str().expect("temp path is UTF-8");
            seed_png(py, png)?;
            failed_material.set_base_color_texture(access, &PathBuf::from(png))?;
            let failed_tree = failed_material.shader_node_tree(access)?;
            let node_count = failed_tree.nodes(py)?.len(py)?;
            let link_count = failed_tree.links(py)?.len(py)?;
            let image_count_before_failure = images.len()?;
            let mut links_before: Vec<usize> = failed_tree
                .links(py)?
                .iter(py)?
                .into_iter()
                .map(|link| {
                    link.bind(py)
                        .call_method0(intern!(py, "as_pointer"))?
                        .extract()
                })
                .collect::<PyResult<_>>()?;
            links_before.sort_unstable();

            let error = failed_material
                .set_base_color_image(access, &borrowed)
                .expect_err("an occupied Base Color input must retain its existing link");
            assert!(
                matches!(error, BlError::PartialMutation { .. }),
                "node creation followed by a rejected link is partial mutation: {error:?}"
            );
            assert_eq!(failed_tree.nodes(py)?.len(py)?, node_count);
            assert_eq!(failed_tree.links(py)?.len(py)?, link_count);
            assert_eq!(images.len()?, image_count_before_failure);
            let mut links_after: Vec<usize> = failed_tree
                .links(py)?
                .iter(py)?
                .into_iter()
                .map(|link| {
                    link.bind(py)
                        .call_method0(intern!(py, "as_pointer"))?
                        .extract()
                })
                .collect::<PyResult<_>>()?;
            links_after.sort_unstable();
            assert_eq!(
                links_after, links_before,
                "prior link identity is preserved"
            );
            assert_eq!(
                borrowed
                    .bind(py)
                    .getattr(intern!(py, "name"))?
                    .extract::<String>()?,
                borrowed_name
            );
            assert_eq!(
                borrowed
                    .bind(py)
                    .getattr(intern!(py, "colorspace_settings"))?
                    .getattr(intern!(py, "name"))?
                    .extract::<String>()?,
                borrowed_colorspace
            );
            assert_eq!(
                borrowed
                    .bind(py)
                    .call_method0(intern!(py, "as_pointer"))?
                    .extract::<usize>()?,
                borrowed_ptr,
                "failed graph cleanup must preserve the image datablock"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn material_texture_colorspace_and_metallic() -> BlResult<()> {
        use blr::blr_sys::bpy::types::NodeSocketFloatFactorMethods;

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            // Helper: read the colorspace name of a tree's (single) image-texture node.
            fn tex_colorspace(
                access: SessionAccess<'_, '_>,
                tree: &ShaderNodeTree,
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

            // Roughness texture: image loaded as Non-Color data, linked to the Roughness input.
            let rough_mat = Material::try_new(access, "Rough")?;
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
            let color_mat = Material::try_new(access, "Color")?;
            color_mat.set_base_color_texture(access, &PathBuf::from(color_png))?;
            assert_eq!(
                tex_colorspace(access, &color_mat.shader_node_tree(access)?)?,
                "sRGB",
                "base-color texture keeps Blender's default sRGB colorspace for an 8-bit PNG"
            );

            // set_pbr writes Metallic too (not just Roughness).
            let pbr_mat = Material::try_new(access, "Pbr")?;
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
