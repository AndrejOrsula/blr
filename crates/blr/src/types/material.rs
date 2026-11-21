//! Ergonomics for the generated [`Material`] newtype — creation and basic PBR shading.
//!
//! New materials are node-based (`use_nodes = True`), so the PBR helpers drive the **Principled
//! BSDF** node inside the material's shader node tree rather than the legacy direct
//! `metallic`/`roughness` properties (which only affect the viewport when nodes are enabled). The
//! node is located by kind (`ShaderNodeBsdfPrincipled`) via the node core's
//! [`find_node_of`](crate::types::nodes::NodeTreeExt::find_node_of), so it survives node renames.
use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::types::nodes::{NodeExt, NodeTreeExt};
use crate::types::shading_transaction;
use crate::types::shading_transaction::{ShaderInputWrite, TexturePlan};
use crate::utils::{python_helpers, transaction};
use blr_sys::PyObjectBase;
use blr_sys::bpy::types::{
    Image, MaterialMethods, Node, NodeSocketColor, NodeSocketColorMethods, NodeSocketFloatFactor,
    NodeSocketFloatFactorMethods, ShaderNodeBsdfPrincipled, ShaderNodeTree,
};
use pyo3::intern;
use pyo3::prelude::{Bound, PyAny, PyAnyMethods, Python};
use pyo3::types::{PyDict, PyDictMethods};
use std::path::Path;

// Re-exported (publicly) so callers can name the type via `blr::types::Material`; the `pub use`
// also brings `Material` into scope for use within this module.
pub use blr_sys::bpy::types::Material;

fn collection_pointers(collection: &Bound<'_, PyAny>) -> Result<Vec<usize>> {
    collection
        .try_iter()?
        .map(|value| python_helpers::rna_pointer(&value?))
        .collect()
}

fn validate_removed_material(pointer: usize, before: &[usize], after: &[usize]) -> Result<()> {
    let mut expected = before.to_vec();
    let Some(position) = expected.iter().position(|candidate| *candidate == pointer) else {
        return Err(BlError::ValueError(format!(
            "material rollback target {pointer} was absent before removal"
        )));
    };
    expected.remove(position);
    if after == expected {
        Ok(())
    } else {
        Err(BlError::ValueError(format!(
            "material rollback changed collection identity/order: expected {expected:?}, got {after:?}"
        )))
    }
}

fn remove_material(
    py: Python<'_>,
    materials: &Bound<'_, PyAny>,
    material: &Bound<'_, PyAny>,
) -> Result<()> {
    let pointer = python_helpers::rna_pointer(material)?;
    let before = collection_pointers(materials)?;
    if !before.contains(&pointer) {
        return Err(BlError::ValueError(format!(
            "material rollback target {pointer} was absent before removal"
        )));
    }
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "do_unlink"), true)?;
    materials.call_method(intern!(py, "remove"), (material,), Some(&kwargs))?;
    let after = collection_pointers(materials)?;
    validate_removed_material(pointer, &before, &after)
}

fn create_material_transaction<'a, Resource, MaterialValue>(
    operation: &'static str,
    create: impl FnOnce() -> Result<Resource> + 'a,
    clone_resource: impl FnOnce(&Resource) -> Resource + 'a,
    remove: impl FnOnce(Resource) -> Result<()> + 'a,
    extract: impl FnOnce(&Resource) -> Result<MaterialValue> + 'a,
    setup: impl FnOnce(&MaterialValue) -> Result<()> + 'a,
    readback: impl FnOnce(&MaterialValue) -> Result<()> + 'a,
) -> Result<MaterialValue>
where
    Resource: 'a,
    MaterialValue: 'a,
{
    transaction::run(operation, |runner| {
        // Keep the raw factory result until the exact inverse is installed. Extraction and setup
        // are fallible, while the raw resource already identifies the only value this call owns.
        let created = runner.non_restorable_step(create)?;
        let rollback_resource = clone_resource(&created);
        runner.register_rollback(move || remove(rollback_resource));

        let material = runner.non_restorable_step(|| extract(&created))?;
        runner.non_restorable_step(|| setup(&material))?;
        runner.non_restorable_step(|| readback(&material))?;
        Ok(material)
    })
}

/// Ergonomic extension methods for the generated [`Material`] newtype.
///
/// Bring this trait into scope to create and shade materials, e.g. `use blr::types::MaterialExt;`
/// then `let mat = Material::try_new(access, "Red")?; mat.set_base_color(access, [0.8, 0.1, 0.1, 1.0])?;`.
///
/// Shading convenience methods target the first Principled BSDF in node collection order. They
/// do not trace links from the active Material Output. For a material with multiple Principled
/// nodes, use [`Self::shader_node_tree`] and the node APIs to select the intended node explicitly.
pub trait MaterialExt: Sized {
    /// Creates a new node-based material registered in `bpy.data.materials` and enables nodes.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::PyError`] if `bpy.data.materials` cannot be reached. A failure of the
    /// creation, extraction, `use_nodes` setter, or readback step (a material left without
    /// `use_nodes` is a [`BlError::ValueError`] source) is reported as
    /// [`BlError::PartialMutation`]. After creation returned a material, that material is removed
    /// first; if removal also fails, [`BlError::PrimaryAndCleanup`] retains both errors. When the
    /// creation call itself raises, no material handle exists to remove.
    fn try_new(access: SessionAccess<'_, '_>, name: &str) -> Result<Self>;
    /// Returns this material's node tree typed as a [`ShaderNodeTree`] when it has one, for driving
    /// it through the node core. Existing materials may have node use disabled and no node tree.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if the material has no node tree, and propagates the Python
    /// error if the tree cannot be read or downcast to a [`ShaderNodeTree`].
    fn shader_node_tree(&self, access: SessionAccess<'_, '_>) -> Result<ShaderNodeTree>;
    /// Sets the Principled BSDF "Base Color" socket default (linear RGBA).
    ///
    /// If the input is linked, the link continues to drive the shader and takes precedence over
    /// this fallback default. The new default is used if the link is later removed.
    ///
    /// The write is read back. If Blender clamps or normalizes it, or if the write fails after
    /// mutation may have begun, the prior value of the exact socket is restored and the error
    /// reports a partial mutation. A restoration failure is retained with the primary error.
    /// Each attempted socket write or restoration also invalidates outstanding evaluated-mesh
    /// reservations before its result or readback is handled.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] for a non-finite channel before Blender is accessed, or if
    /// the material has no node tree or Principled BSDF node. It propagates Python errors from
    /// locating or reading the "Base Color" socket. A failed or mismatching write returns
    /// [`BlError::PartialMutation`] after restoration, or [`BlError::PrimaryAndCleanup`] if
    /// restoration also fails.
    fn set_base_color(&self, access: SessionAccess<'_, '_>, rgba: [f64; 4]) -> Result<()>;
    /// Sets the Principled BSDF "Base Color", "Metallic" and "Roughness" socket defaults.
    ///
    /// Linked inputs continue to be driven by their links, which take precedence over these
    /// fallback defaults. The new defaults are used if the links are later removed.
    ///
    /// If a setter fails after mutation may have begun, restoration of the prior values is
    /// attempted through the exact RNA sockets and the result reports
    /// [`crate::error::BlError::PartialMutation`]. A successful setter must also read back the
    /// requested value; Blender-side clamping or normalization is reported as a partial
    /// mutation and triggers restoration. Each attempted socket write or restoration also
    /// invalidates outstanding evaluated-mesh reservations before its result or readback is
    /// handled.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] for a non-finite value before Blender is accessed, or if the
    /// material has no node tree or Principled BSDF node. It propagates Python errors from
    /// locating or reading the "Base Color", "Metallic" or "Roughness" sockets before any write.
    /// A failed or mismatching write returns
    /// [`BlError::PartialMutation`] after restoration, or [`BlError::PrimaryAndCleanup`] if
    /// restoration also fails.
    fn set_pbr(
        &self,
        access: SessionAccess<'_, '_>,
        base_color: [f64; 4],
        metallic: f64,
        roughness: f64,
    ) -> Result<()>;
    /// Loads an image from `image_path`, adds a texture node, and links its color to the Principled
    /// BSDF "Base Color" input (a textured base color). The link takes precedence over the socket
    /// default set by [`Self::set_base_color`] or [`Self::set_pbr`]. Requires a node-based material.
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
    /// Returns [`BlError::ValueError`] if the material has no node tree or no Principled BSDF node,
    /// or if `image_path` is not valid UTF-8; these checks run before Blender is mutated. Python
    /// errors from loading the image or editing the node graph return [`BlError::PartialMutation`]
    /// once mutation has begun, or [`BlError::PrimaryAndCleanup`] if cleanup also fails.
    fn set_base_color_texture(
        &self,
        access: SessionAccess<'_, '_>,
        image_path: &Path,
    ) -> Result<()>;
    /// Links an existing image's color to the Principled BSDF "Base Color" input.
    ///
    /// The image is borrowed: this method never removes it, renames it, or changes its colorspace.
    /// If the input already has a link, Blender's link-limit policy returns an error without
    /// replacing it. On graph failure, cleanup removes only this call's new node and attempted
    /// link. Cleanup errors are paired with the primary error and can leave residual graph state.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if the material has no node tree or no Principled BSDF
    /// node, or an error if its "Base Color" input cannot be found, before Blender is mutated.
    /// Failures while adding the texture node, binding the image, or linking it (including
    /// Blender's link-limit rejection) return [`BlError::PartialMutation`], or
    /// [`BlError::PrimaryAndCleanup`] if cleanup also fails.
    fn set_base_color_image(&self, access: SessionAccess<'_, '_>, image: &Image) -> Result<()> {
        let tree = self.shader_node_tree(access)?;
        let bsdf = tree.find_node_of::<ShaderNodeBsdfPrincipled>(access)?;
        let target: Node = bsdf.into();
        shading_transaction::install_borrowed_base_color_image(access, &tree, target, image)
    }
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
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if the material has no node tree or no Principled BSDF
    /// node, or if `image_path` is not valid UTF-8, before Blender is mutated. Once the image load
    /// has begun, failures, including a pre-existing image that must not be recolored and Python
    /// errors from loading the image or editing the node graph, return
    /// [`BlError::PartialMutation`], or [`BlError::PrimaryAndCleanup`] if cleanup also fails.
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
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if the material has no node tree or no Principled BSDF
    /// node, or if `image_path` is not valid UTF-8, before Blender is mutated. Once the image load
    /// has begun, failures, including a pre-existing image that must not be recolored and Python
    /// errors from loading the image or adding the Normal Map and texture nodes, return
    /// [`BlError::PartialMutation`], or [`BlError::PrimaryAndCleanup`] if cleanup also fails.
    fn set_normal_map(&self, access: SessionAccess<'_, '_>, image_path: &Path) -> Result<()>;
}

impl MaterialExt for Material {
    fn try_new(access: SessionAccess<'_, '_>, name: &str) -> Result<Self> {
        let py = access.checked_python()?;
        let materials = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "materials"))?;
        let rollback_materials = &materials;
        create_material_transaction(
            "create material",
            || {
                Ok(materials
                    .call_method1(intern!(py, "new"), (name,))?
                    .unbind())
            },
            move |created| created.clone_ref(py),
            move |created| remove_material(py, rollback_materials, created.bind(py)),
            move |created| Ok(created.bind(py).extract()?),
            move |material: &Self| {
                material.set_use_nodes(py, true)?;
                Ok(())
            },
            move |material: &Self| {
                if material.use_nodes(py)? {
                    Ok(())
                } else {
                    Err(BlError::ValueError(
                        "material was created without use_nodes enabled".to_owned(),
                    ))
                }
            },
        )
    }

    fn shader_node_tree(&self, access: SessionAccess<'_, '_>) -> Result<ShaderNodeTree> {
        let py = access.checked_python()?;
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
        shading_transaction::validate_shader_inputs(&rgba)?;
        let py = access.checked_python()?;
        let bsdf = self
            .shader_node_tree(access)?
            .find_node_of::<ShaderNodeBsdfPrincipled>(access)?;
        let socket = bsdf.input_as::<NodeSocketColor>(access, "Base Color")?;
        let previous = socket.default_value(py)?;

        shading_transaction::execute_shader_writes(
            "set material Base Color",
            [ShaderInputWrite::socket(
                py,
                &socket,
                "set material Base Color",
                "restore material Base Color",
                "Base Color",
                rgba,
                previous,
            )],
        )
    }

    fn set_pbr(
        &self,
        access: SessionAccess<'_, '_>,
        base_color: [f64; 4],
        metallic: f64,
        roughness: f64,
    ) -> Result<()> {
        shading_transaction::validate_shader_inputs(&[
            base_color[0],
            base_color[1],
            base_color[2],
            base_color[3],
            metallic,
            roughness,
        ])?;
        let py = access.checked_python()?;
        let bsdf = self
            .shader_node_tree(access)?
            .find_node_of::<ShaderNodeBsdfPrincipled>(access)?;
        let base_socket = bsdf.input_as::<NodeSocketColor>(access, "Base Color")?;
        let base_previous = base_socket.default_value(py)?;
        let metallic_socket = bsdf.input_as::<NodeSocketFloatFactor>(access, "Metallic")?;
        let metallic_previous = metallic_socket.default_value(py)?;
        let roughness_socket = bsdf.input_as::<NodeSocketFloatFactor>(access, "Roughness")?;
        let roughness_previous = roughness_socket.default_value(py)?;

        shading_transaction::execute_shader_writes(
            "set material PBR",
            [
                ShaderInputWrite::socket(
                    py,
                    &base_socket,
                    "set material PBR",
                    "restore material PBR",
                    "Base Color",
                    base_color,
                    base_previous,
                ),
                ShaderInputWrite::socket(
                    py,
                    &metallic_socket,
                    "set material PBR",
                    "restore material PBR",
                    "Metallic",
                    metallic,
                    metallic_previous,
                ),
                ShaderInputWrite::socket(
                    py,
                    &roughness_socket,
                    "set material PBR",
                    "restore material PBR",
                    "Roughness",
                    roughness,
                    roughness_previous,
                ),
            ],
        )
    }

    fn set_base_color_texture(
        &self,
        access: SessionAccess<'_, '_>,
        image_path: &Path,
    ) -> Result<()> {
        let py = access.checked_python()?;
        let tree = self.shader_node_tree(access)?;
        let bsdf = tree.find_node_of::<ShaderNodeBsdfPrincipled>(access)?;
        let target: Node = bsdf.bind(py).extract()?;
        shading_transaction::install_texture(
            access,
            &tree,
            target,
            image_path,
            TexturePlan::BaseColor,
        )
    }

    fn set_roughness_texture(
        &self,
        access: SessionAccess<'_, '_>,
        image_path: &Path,
    ) -> Result<()> {
        let py = access.checked_python()?;
        let tree = self.shader_node_tree(access)?;
        let bsdf = tree.find_node_of::<ShaderNodeBsdfPrincipled>(access)?;
        let target: Node = bsdf.bind(py).extract()?;
        shading_transaction::install_texture(
            access,
            &tree,
            target,
            image_path,
            TexturePlan::Roughness,
        )
    }

    fn set_normal_map(&self, access: SessionAccess<'_, '_>, image_path: &Path) -> Result<()> {
        let py = access.checked_python()?;
        let tree = self.shader_node_tree(access)?;
        let bsdf = tree.find_node_of::<ShaderNodeBsdfPrincipled>(access)?;
        let target: Node = bsdf.bind(py).extract()?;
        shading_transaction::install_texture(access, &tree, target, image_path, TexturePlan::Normal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Debug, Default, PartialEq, Eq)]
    struct FakeMaterialState {
        materials: Vec<usize>,
        use_nodes: bool,
        step: usize,
        fail_at: usize,
        fail_remove: bool,
        noop_setter: bool,
        events: Vec<&'static str>,
    }

    fn fake_material_plan(
        fail_at: Option<usize>,
        fail_remove: bool,
        noop_setter: bool,
    ) -> (Result<usize>, Rc<RefCell<FakeMaterialState>>) {
        let state = Rc::new(RefCell::new(FakeMaterialState {
            materials: vec![11],
            fail_at: fail_at.unwrap_or(usize::MAX),
            fail_remove,
            noop_setter,
            ..FakeMaterialState::default()
        }));
        let create_state = Rc::clone(&state);
        let rollback_state = Rc::clone(&state);
        let extract_state = Rc::clone(&state);
        let setup_state = Rc::clone(&state);
        let readback_state = Rc::clone(&state);
        let result = create_material_transaction(
            "fake create material",
            move || {
                let mut state = create_state.borrow_mut();
                let step = state.step;
                state.step += 1;
                state.events.push("create");
                if step == state.fail_at {
                    return Err(BlError::ValueError(
                        "fake material creation failed".to_owned(),
                    ));
                }
                state.materials.push(22);
                Ok(22_usize)
            },
            |created| *created,
            move |created| {
                let mut state = rollback_state.borrow_mut();
                state.events.push("remove");
                if state.fail_remove {
                    return Err(BlError::ValueError(
                        "fake material removal failed".to_owned(),
                    ));
                }
                let before = state.materials.clone();
                state.materials.retain(|material| *material != created);
                validate_removed_material(created, &before, &state.materials)
            },
            move |_created| {
                let mut state = extract_state.borrow_mut();
                let step = state.step;
                state.step += 1;
                state.events.push("extract");
                if step == state.fail_at {
                    Err(BlError::ValueError(
                        "fake material extraction failed".to_owned(),
                    ))
                } else {
                    Ok(22_usize)
                }
            },
            move |_material| {
                let mut state = setup_state.borrow_mut();
                let step = state.step;
                state.step += 1;
                state.events.push("set_use_nodes");
                if !state.noop_setter {
                    state.use_nodes = true;
                }
                if step == state.fail_at {
                    Err(BlError::ValueError("fake material setup failed".to_owned()))
                } else {
                    Ok(())
                }
            },
            move |_material| {
                let mut state = readback_state.borrow_mut();
                let step = state.step;
                state.step += 1;
                state.events.push("readback_use_nodes");
                if step == state.fail_at || !state.use_nodes {
                    Err(BlError::ValueError(
                        "fake material use_nodes readback failed".to_owned(),
                    ))
                } else {
                    Ok(())
                }
            },
        );
        (result, state)
    }

    fn has_partial(error: &BlError) -> bool {
        match error {
            BlError::PartialMutation { .. } => true,
            BlError::PrimaryAndCleanup { primary, cleanup } => {
                has_partial(primary) || has_partial(cleanup)
            }
            BlError::BuilderUninitializedFieldError(_)
            | BlError::DependencyError(_)
            | BlError::IoError(_)
            | BlError::PyError(_)
            | BlError::TypeError(_)
            | BlError::ResourceClosed { .. }
            | BlError::WrongOwner { .. }
            | BlError::StaleDocument { .. }
            | BlError::PrimaryAndValidation { .. }
            | BlError::OperatorOutcome(_)
            | BlError::OperatorAdapter(_)
            | BlError::ValueError(_) => false,
        }
    }

    #[test]
    fn material_removal_requires_the_exact_identity_and_collection_state() {
        assert!(
            validate_removed_material(22, &[11, 22], &[11]).is_ok(),
            "exact material removal should succeed"
        );
        for after in [vec![11, 22], vec![22], vec![11, 33]] {
            let error = validate_removed_material(22, &[11, 22], &after)
                .expect_err("a no-op or collateral removal must fail");
            assert!(
                error.to_string().contains("material rollback"),
                "material rollback error should identify the rollback"
            );
        }
    }

    #[test]
    fn material_creation_failures_remove_only_the_new_material() {
        for fail_at in 1..=3 {
            let (result, state) = fake_material_plan(Some(fail_at), false, false);
            let error = result.expect_err("injected material failure must fail");
            assert!(
                has_partial(&error),
                "failed material creation should report partial mutation"
            );
            let state = state.borrow();
            assert_eq!(state.materials, [11]);
            assert_eq!(
                state.events,
                match fail_at {
                    1 => vec!["create", "extract", "remove"],
                    2 => vec!["create", "extract", "set_use_nodes", "remove"],
                    3 => vec![
                        "create",
                        "extract",
                        "set_use_nodes",
                        "readback_use_nodes",
                        "remove",
                    ],
                    _ => unreachable!(),
                }
            );
        }
    }

    #[test]
    fn material_noop_setup_is_detected_and_rolled_back() {
        let (result, state) = fake_material_plan(None, false, true);
        let error = result.expect_err("a silent use_nodes setter must fail readback");
        assert!(
            has_partial(&error),
            "no-op material setup should report partial mutation"
        );
        assert_eq!(state.borrow().materials, [11]);
        assert_eq!(
            state.borrow().events,
            [
                "create",
                "extract",
                "set_use_nodes",
                "readback_use_nodes",
                "remove"
            ]
        );
    }

    #[test]
    fn material_cleanup_failure_preserves_primary_and_residual_identity() {
        let (result, state) = fake_material_plan(Some(2), true, false);
        let error = result.expect_err("setup failure must fail");
        assert!(
            has_partial(&error),
            "material cleanup failure should retain partial mutation"
        );
        assert!(
            matches!(error, BlError::PrimaryAndCleanup { .. }),
            "material cleanup failure should retain both errors"
        );
        assert_eq!(state.borrow().materials, [11, 22]);
    }

    #[test]
    fn successful_material_plan_commits_the_new_identity() {
        let (result, state) = fake_material_plan(None, false, false);
        assert_eq!(result.expect("material plan"), 22);
        let state = state.borrow();
        assert_eq!(state.materials, [11, 22]);
        assert!(
            state.use_nodes,
            "successful material setup should enable nodes"
        );
        assert_eq!(
            state.events,
            ["create", "extract", "set_use_nodes", "readback_use_nodes"]
        );
    }
}
