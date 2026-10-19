//! Private transactional texture-graph construction shared by materials and worlds.

use std::{collections::BTreeMap, path::Path};

use blr_sys::{
    PyObjectBase, PyTypeMarker,
    bpy::types::{
        Image, Node, ShaderNodeNormalMap, ShaderNodeTexEnvironment, ShaderNodeTexImage,
        ShaderNodeTree,
    },
};
use pyo3::{intern, prelude::*, types::PyDict};

use crate::{
    result::Result,
    runtime::SessionAccess,
    types::nodes::{NodeExt, NodeTreeExt},
    utils::{pyx::rna_pointer, transaction},
};

pub(crate) fn validate_shader_inputs(values: &[f64]) -> Result<()> {
    use crate::error::BlError;

    if values.iter().all(|value| value.is_finite()) {
        Ok(())
    } else {
        Err(BlError::ValueError(
            "shader input values must be finite".to_owned(),
        ))
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum TexturePlan {
    BaseColor,
    Roughness,
    Normal,
    Environment,
}

impl TexturePlan {
    const fn data_map(self) -> bool {
        matches!(self, Self::Roughness | Self::Normal)
    }

    const fn primary_kind(self) -> TextureNodeKind {
        match self {
            Self::Environment => TextureNodeKind::Environment,
            _ => TextureNodeKind::Image,
        }
    }

    const fn target_input(self) -> &'static str {
        match self {
            Self::BaseColor => "Base Color",
            Self::Roughness => "Roughness",
            Self::Normal => "Normal",
            Self::Environment => "Color",
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum TextureNodeKind {
    Image,
    NormalMap,
    Environment,
}

/// Result of loading an image, including whether the operation owns the returned datablock.
///
/// Blender can return an existing datablock when image loading is asked to reuse one. Rollback
/// may remove only a datablock reported as newly created by the load operation.
struct LoadedImage<I> {
    image: I,
    newly_created: bool,
}

/// Preserve the fact that an image-load call crossed Blender's mutation boundary.
fn partial_image_load(source: crate::error::BlError) -> crate::error::BlError {
    if matches!(&source, crate::error::BlError::PartialMutation { .. }) {
        source
    } else {
        crate::error::BlError::PartialMutation {
            operation: "load shader image",
            completed_steps: 0,
            source: Box::new(source),
        }
    }
}

fn snapshot_images(images: &Bound<'_, PyAny>) -> Result<BTreeMap<usize, Py<PyAny>>> {
    let mut snapshot = BTreeMap::new();
    for image in images.try_iter()? {
        let image = image?;
        snapshot.insert(rna_pointer(&image)?, image.unbind());
    }
    Ok(snapshot)
}

#[derive(Debug, Default, PartialEq, Eq)]
struct ImageIdentityDelta {
    added: Vec<usize>,
    removed: Vec<usize>,
}

fn image_identity_delta(
    before: &BTreeMap<usize, Py<PyAny>>,
    after: &BTreeMap<usize, Py<PyAny>>,
) -> ImageIdentityDelta {
    ImageIdentityDelta {
        added: after
            .keys()
            .filter(|pointer| !before.contains_key(pointer))
            .copied()
            .collect(),
        removed: before
            .keys()
            .filter(|pointer| !after.contains_key(pointer))
            .copied()
            .collect(),
    }
}

fn unique_new_image(
    before: &BTreeMap<usize, Py<PyAny>>,
    after: &BTreeMap<usize, Py<PyAny>>,
    py: Python<'_>,
) -> Option<Py<PyAny>> {
    let delta = image_identity_delta(before, after);
    if !delta.removed.is_empty() || delta.added.len() != 1 {
        return None;
    }
    after.get(&delta.added[0]).map(|image| image.clone_ref(py))
}

fn remove_raw_image(images: &Bound<'_, PyAny>, image: &Py<PyAny>) -> Result<()> {
    let py = images.py();
    let pointer = rna_pointer(image.bind(py))?;
    let before = snapshot_images(images)?;
    if !before.contains_key(&pointer) {
        return Err(crate::error::BlError::ValueError(format!(
            "image rollback target {pointer} was absent before removal"
        )));
    }
    let mut expected = before;
    expected.remove(&pointer);
    images.call_method1(intern!(py, "remove"), (image.bind(py),))?;
    let after = snapshot_images(images)?;
    if after.contains_key(&pointer) {
        return Err(crate::error::BlError::ValueError(format!(
            "image rollback target {pointer} remained after removal"
        )));
    }
    let same_membership = after.len() == expected.len()
        && after
            .keys()
            .all(|candidate| expected.contains_key(candidate));
    if !same_membership {
        let expected_pointers: Vec<_> = expected.keys().copied().collect();
        let actual_pointers: Vec<_> = after.keys().copied().collect();
        return Err(crate::error::BlError::ValueError(format!(
            "image rollback changed unrelated identity (expected {expected_pointers:?}, got {actual_pointers:?})"
        )));
    }
    Ok(())
}

fn image_load_error(
    images: &Bound<'_, PyAny>,
    primary: crate::error::BlError,
    owned_image: Option<Py<PyAny>>,
) -> crate::error::BlError {
    let error = match owned_image {
        Some(image) => match remove_raw_image(images, &image) {
            Ok(()) => primary,
            Err(cleanup) => crate::error::BlError::PrimaryAndCleanup {
                primary: Box::new(primary),
                cleanup: Box::new(cleanup),
            },
        },
        None => primary,
    };
    partial_image_load(error)
}

/// Loads a datablock while proving whether this call owns a new image.
///
/// `Image.load` is treated as uncertain even when it raises: Blender may have inserted a
/// datablock before reporting the exception. A single pointer in the post-call collection that
/// was absent before the call is the only fallback ownership proof when no raw return object is
/// available. Ambiguous deltas are never removed.
#[expect(
    clippy::too_many_lines,
    reason = "each load outcome needs its own exact-ownership proof and cleanup branch"
)]
fn load_image_with_ownership<'py, I>(
    images: &Bound<'py, PyAny>,
    path: &str,
    extract: impl FnOnce(&Bound<'py, PyAny>) -> Result<I>,
) -> Result<LoadedImage<I>> {
    let py = images.py();
    let before = snapshot_images(images)?;
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "check_existing"), false)?;
    let loaded = images
        .call_method(intern!(py, "load"), (path,), Some(&kwargs))
        .map(Bound::unbind);
    let after = snapshot_images(images);

    let loaded = match loaded {
        Ok(loaded) => loaded,
        Err(error) => {
            let primary = crate::error::BlError::from(error);
            return match after {
                Ok(after) => {
                    let delta = image_identity_delta(&before, &after);
                    // A removal or more than one addition means this call's ownership cannot be
                    // isolated. Preserve every residual datablock rather than deleting one by
                    // guesswork. A single addition with no removal is an exact fallback owner.
                    if !delta.removed.is_empty() || delta.added.len() > 1 {
                        Err(partial_image_load(primary))
                    } else {
                        Err(image_load_error(
                            images,
                            primary,
                            unique_new_image(&before, &after, py),
                        ))
                    }
                }
                Err(snapshot_error) => Err(partial_image_load(
                    crate::error::BlError::PrimaryAndCleanup {
                        primary: Box::new(primary),
                        cleanup: Box::new(snapshot_error),
                    },
                )),
            };
        }
    };

    let loaded_pointer = rna_pointer(loaded.bind(py));
    let (loaded_pointer, after) = match (loaded_pointer, after) {
        (Err(pointer_error), Err(snapshot_error)) => {
            return Err(partial_image_load(
                crate::error::BlError::PrimaryAndCleanup {
                    primary: Box::new(pointer_error),
                    cleanup: Box::new(snapshot_error),
                },
            ));
        }
        (loaded_pointer, Err(snapshot_error)) => {
            // The mutating call succeeded, but the post-call ownership read is incomplete. An
            // exact returned pointer can still prove one image is ours; all other state remains
            // unknown and the result stays structurally partial.
            let owned_image = match loaded_pointer {
                Ok(pointer) if !before.contains_key(&pointer) => Some(loaded.clone_ref(py)),
                _ => None,
            };
            return Err(image_load_error(
                images,
                partial_image_load(snapshot_error),
                owned_image,
            ));
        }
        (loaded_pointer, Ok(after)) => (loaded_pointer, after),
    };
    let delta = image_identity_delta(&before, &after);
    if !delta.removed.is_empty() {
        return Err(partial_image_load(crate::error::BlError::ValueError(
            format!(
                "image load removed pre-existing image identity {:?}",
                delta.removed
            ),
        )));
    }
    if delta.added.len() > 1 {
        return Err(partial_image_load(crate::error::BlError::ValueError(
            format!(
                "image load produced {} new image datablocks; ownership is ambiguous",
                delta.added.len()
            ),
        )));
    }

    let owned_image = match loaded_pointer {
        Err(pointer_error) => {
            // The returned object's identity is unavailable. A unique post-call addition is
            // still an exact owner proof; clean it and retain the pointer failure as primary.
            return Err(image_load_error(
                images,
                partial_image_load(pointer_error),
                unique_new_image(&before, &after, py),
            ));
        }
        Ok(pointer) if before.contains_key(&pointer) => {
            if !delta.added.is_empty() {
                return Err(partial_image_load(crate::error::BlError::ValueError(
                    format!(
                        "image load returned existing identity {pointer}, but added {:?}",
                        delta.added
                    ),
                )));
            }
            None
        }
        Ok(pointer) if delta.added == [pointer] => Some(loaded.clone_ref(py)),
        Ok(pointer) => {
            return Err(partial_image_load(crate::error::BlError::ValueError(
                format!(
                    "image load returned identity {pointer}, expected sole addition {:?}",
                    delta.added
                ),
            )));
        }
    };

    let image = match extract(loaded.bind(py)) {
        Ok(image) => image,
        Err(error) => return Err(image_load_error(images, error, owned_image)),
    };
    Ok(LoadedImage {
        image,
        newly_created: owned_image.is_some(),
    })
}

trait TextureMutationBackend {
    type Image;
    type Node;

    fn load_image(&self, path: &str) -> Result<LoadedImage<Self::Image>>;
    fn clone_image(&self, image: &Self::Image) -> Self::Image;
    fn remove_image(&self, image: &Self::Image) -> Result<()>;
    fn set_non_color(&self, image: &Self::Image) -> Result<()>;
    fn add_node(&self, kind: TextureNodeKind) -> Result<Self::Node>;
    fn clone_node(&self, node: &Self::Node) -> Self::Node;
    fn remove_node(&self, node: &Self::Node) -> Result<()>;
    fn bind_image(&self, node: &Self::Node, image: &Self::Image) -> Result<()>;
    fn link(&self, from: &Self::Node, output: &str, to: &Self::Node, input: &str) -> Result<()>;
    fn target(&self) -> Self::Node;
    fn preflight_target_input(&self, input: &str) -> Result<()>;
}

fn execute_texture_plan<'a, B>(backend: &'a B, path: &str, plan: TexturePlan) -> Result<()>
where
    B: TextureMutationBackend,
    B::Image: 'a,
    B::Node: 'a,
{
    transaction::run("install shader texture", |runner| {
        let LoadedImage {
            image,
            newly_created,
        } = runner.non_restorable_step(|| backend.load_image(path))?;
        if newly_created {
            let rollback_image = backend.clone_image(&image);
            runner.register_rollback(move || backend.remove_image(&rollback_image));
        }

        if plan.data_map() && !newly_created {
            let error = crate::error::BlError::ValueError(
                "cannot assign Non-Color to a pre-existing image datablock".to_owned(),
            );
            return runner.non_restorable_step(|| Err(error));
        }
        if plan.data_map() {
            runner.non_restorable_step(|| backend.set_non_color(&image))?;
        }

        let primary = runner.non_restorable_step(|| backend.add_node(plan.primary_kind()))?;
        let rollback_primary = backend.clone_node(&primary);
        runner.register_rollback(move || backend.remove_node(&rollback_primary));
        runner.non_restorable_step(|| backend.bind_image(&primary, &image))?;

        let target = backend.target();
        if matches!(plan, TexturePlan::Normal) {
            let normal =
                runner.non_restorable_step(|| backend.add_node(TextureNodeKind::NormalMap))?;
            let rollback_normal = backend.clone_node(&normal);
            runner.register_rollback(move || backend.remove_node(&rollback_normal));
            runner.non_restorable_step(|| backend.link(&primary, "Color", &normal, "Color"))?;
            runner.non_restorable_step(|| {
                backend.link(&normal, "Normal", &target, plan.target_input())
            })?;
        } else {
            runner.non_restorable_step(|| {
                backend.link(&primary, "Color", &target, plan.target_input())
            })?;
        }
        Ok(())
    })
}

fn execute_borrowed_base_color<'a, B>(backend: &'a B, image: &B::Image) -> Result<()>
where
    B: TextureMutationBackend,
    B::Image: 'a,
    B::Node: 'a,
{
    backend.preflight_target_input(TexturePlan::BaseColor.target_input())?;
    transaction::run("install borrowed shader image", |runner| {
        let node = runner.non_restorable_step(|| backend.add_node(TextureNodeKind::Image))?;
        let rollback_node = backend.clone_node(&node);
        runner.register_rollback(move || backend.remove_node(&rollback_node));
        runner.non_restorable_step(|| backend.bind_image(&node, image))?;

        let target = backend.target();
        runner.non_restorable_step(|| {
            backend.link(
                &node,
                "Color",
                &target,
                TexturePlan::BaseColor.target_input(),
            )
        })?;
        Ok(())
    })
}

fn set_image_non_color(image: &Bound<'_, PyAny>) -> Result<()> {
    let py = image.py();
    let colorspace = image.getattr(intern!(py, "colorspace_settings"))?;
    colorspace.setattr(intern!(py, "name"), "Non-Color")?;
    let actual: String = colorspace.getattr(intern!(py, "name"))?.extract()?;
    if actual != "Non-Color" {
        return Err(crate::error::BlError::ValueError(format!(
            "shader image colorspace readback mismatch: expected \"Non-Color\", got {actual:?}"
        )));
    }
    Ok(())
}

fn bind_image_with_readback(node: &Bound<'_, PyAny>, image: &Bound<'_, PyAny>) -> Result<()> {
    let py = node.py();
    let expected = rna_pointer(image)?;
    node.setattr(intern!(py, "image"), image)?;
    let assigned = node.getattr(intern!(py, "image"))?;
    let actual = if assigned.is_none() {
        None
    } else {
        Some(rna_pointer(&assigned)?)
    };
    if actual != Some(expected) {
        return Err(crate::error::BlError::ValueError(format!(
            "shader image binding readback mismatch: expected {expected}, got {actual:?}"
        )));
    }
    Ok(())
}

struct BlenderTextureBackend<'tree, 'session, 'py> {
    access: SessionAccess<'session, 'py>,
    tree: &'tree ShaderNodeTree,
    target: Node,
}

impl TextureMutationBackend for BlenderTextureBackend<'_, '_, '_> {
    type Image = Image;
    type Node = Node;

    fn load_image(&self, path: &str) -> Result<LoadedImage<Self::Image>> {
        let py = self.access.raw_python();
        let images = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "images"))?;
        // Keep each shader role independent. The pinned Blender 5.2 RNA schema declares the
        // `check_existing` default as false; `load_image_with_ownership` passes it explicitly and
        // records a before/after pointer delta so rollback never relies on the option alone.
        load_image_with_ownership(&images, path, |loaded| Ok(loaded.extract()?))
    }

    fn clone_image(&self, image: &Self::Image) -> Self::Image {
        image.clone_ref(self.access.raw_python())
    }

    fn remove_image(&self, image: &Self::Image) -> Result<()> {
        let py = self.access.raw_python();
        let images = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "images"))?;
        remove_raw_image(&images, image.__pyo3_obj())
    }

    fn set_non_color(&self, image: &Self::Image) -> Result<()> {
        let py = self.access.raw_python();
        set_image_non_color(image.bind(py))
    }

    fn add_node(&self, kind: TextureNodeKind) -> Result<Self::Node> {
        let node = match kind {
            // Generated wrappers provide infallible upcasts to Node. Keeping this conversion
            // Rust-only closes the post-success extraction window that could orphan a node after
            // `NodeTreeExt::add_node` had already committed it.
            TextureNodeKind::Image => self
                .tree
                .add_node::<ShaderNodeTexImage>(self.access)?
                .into(),
            TextureNodeKind::NormalMap => self
                .tree
                .add_node::<ShaderNodeNormalMap>(self.access)?
                .into(),
            TextureNodeKind::Environment => self
                .tree
                .add_node::<ShaderNodeTexEnvironment>(self.access)?
                .into(),
        };
        Ok(node)
    }

    fn clone_node(&self, node: &Self::Node) -> Self::Node {
        node.clone_ref(self.access.raw_python())
    }

    fn remove_node(&self, node: &Self::Node) -> Result<()> {
        self.tree.remove_node(self.access, node)
    }

    fn bind_image(&self, node: &Self::Node, image: &Self::Image) -> Result<()> {
        let py = self.access.raw_python();
        bind_image_with_readback(node.bind(py), image.bind(py))
    }

    fn link(&self, from: &Self::Node, output: &str, to: &Self::Node, input: &str) -> Result<()> {
        self.tree.link(self.access, from, output, to, input)?;
        Ok(())
    }

    fn target(&self) -> Self::Node {
        self.target.clone_ref(self.access.raw_python())
    }

    fn preflight_target_input(&self, input: &str) -> Result<()> {
        self.target.input(self.access, input).map(|_| ())
    }
}

/// One shader-input write with its exact inverse.
///
/// The inverse is registered before the write because Blender may apply a value and still report
/// an error. Such a failed write is therefore surfaced as
/// [`crate::error::BlError::PartialMutation`], while the inverse restores the value captured from
/// the exact returned RNA socket.
pub(crate) struct ShaderInputWrite<'a> {
    apply: Box<dyn FnOnce() -> Result<()> + 'a>,
    rollback: Box<dyn FnOnce() -> Result<()> + 'a>,
}

impl<'a> ShaderInputWrite<'a> {
    pub(crate) fn new(
        apply: impl FnOnce() -> Result<()> + 'a,
        rollback: impl FnOnce() -> Result<()> + 'a,
    ) -> Self {
        Self {
            apply: Box::new(apply),
            rollback: Box::new(rollback),
        }
    }
}

/// Executes a bounded sequence of shader-input writes with exact value restoration on failure.
pub(crate) fn execute_shader_writes<'a>(
    operation: &'static str,
    writes: impl IntoIterator<Item = ShaderInputWrite<'a>>,
) -> Result<()> {
    transaction::run(operation, |runner| {
        for write in writes {
            runner.register_rollback(write.rollback);
            runner.non_restorable_step(write.apply)?;
        }
        Ok(())
    })
}

/// Rejects a descriptor write when Blender's post-write value differs from the requested value.
///
/// Several RNA setters clamp or otherwise normalize values without returning an error. Callers
/// use this postcondition inside the uncertain write closure, so a mismatch still rolls back all
/// earlier sockets and is reported as a partial mutation instead of a false success. Blender's
/// scalar RNA properties use 32-bit storage, so the exact `f32` representation of a requested
/// finite value is accepted alongside an exact `f64` round-trip.
pub(crate) trait ShaderReadbackValue {
    fn matches(expected: &Self, actual: &Self) -> bool;
}

#[expect(
    clippy::float_cmp,
    reason = "exact equality with the request or its f32 storage rounding is the contract"
)]
#[expect(
    clippy::cast_possible_truncation,
    reason = "narrowing to f32 reproduces Blender's 32-bit scalar storage"
)]
fn shader_scalar_readback_matches(expected: f64, actual: f64) -> bool {
    expected.is_finite()
        && actual.is_finite()
        && (actual == expected || actual == f64::from(expected as f32))
}

impl ShaderReadbackValue for f64 {
    fn matches(expected: &Self, actual: &Self) -> bool {
        shader_scalar_readback_matches(*expected, *actual)
    }
}

impl ShaderReadbackValue for [f64; 4] {
    fn matches(expected: &Self, actual: &Self) -> bool {
        expected
            .iter()
            .zip(actual)
            .all(|(expected, actual)| shader_scalar_readback_matches(*expected, *actual))
    }
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "material.rs and world.rs pass fresh socket readbacks by value"
)]
pub(crate) fn require_shader_readback<T>(
    operation: &'static str,
    socket: &'static str,
    expected: &T,
    actual: T,
) -> Result<()>
where
    T: ShaderReadbackValue + std::fmt::Debug,
{
    if T::matches(expected, &actual) {
        return Ok(());
    }
    Err(crate::error::BlError::ValueError(format!(
        "{operation} {socket} readback mismatch: expected {expected:?}, got {actual:?}"
    )))
}

pub(crate) fn install_texture(
    access: SessionAccess<'_, '_>,
    tree: &ShaderNodeTree,
    target: Node,
    image_path: &Path,
    plan: TexturePlan,
) -> Result<()> {
    let path = image_path.to_str().ok_or_else(|| {
        crate::error::BlError::ValueError(format!(
            "Texture path is not valid UTF-8: {}",
            image_path.display()
        ))
    })?;
    execute_texture_plan(
        &BlenderTextureBackend {
            access,
            tree,
            target,
        },
        path,
        plan,
    )
}

pub(crate) fn install_borrowed_base_color_image(
    access: SessionAccess<'_, '_>,
    tree: &ShaderNodeTree,
    target: Node,
    image: &Image,
) -> Result<()> {
    execute_borrowed_base_color(
        &BlenderTextureBackend {
            access,
            tree,
            target,
        },
        image,
    )
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, collections::BTreeSet};

    use crate::error::BlError;
    use blr_sys::bpy::types::{
        NodeSocketColor, NodeSocketColorMethods, NodeSocketFloat, NodeSocketFloatFactor,
        NodeSocketFloatFactorMethods, NodeSocketFloatMethods,
    };

    use super::*;

    #[test]
    fn shader_input_preflight_rejects_every_nonfinite_component_only() {
        let finite_values = [0.0, -0.5, 1.5, f64::MAX];
        validate_shader_inputs(&finite_values)
            .expect("finite values, including out-of-range values, remain accepted");

        for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            for component in 0..6 {
                let mut values = [0.25; 6];
                values[component] = invalid;
                assert!(
                    matches!(validate_shader_inputs(&values), Err(BlError::ValueError(_))),
                    "component {component} accepted {invalid}"
                );
            }
        }
    }

    #[derive(Default)]
    struct RecordingState {
        images: BTreeSet<String>,
        nodes: BTreeSet<String>,
        bindings: BTreeMap<String, String>,
        links: BTreeSet<(String, String)>,
        attempt: usize,
        fail_at: Option<usize>,
        fail_rollbacks: BTreeSet<String>,
        rollback_order: Vec<String>,
        reject_target_input: bool,
    }

    #[derive(Default)]
    struct RecordingBackend {
        state: RefCell<RecordingState>,
    }

    impl RecordingBackend {
        fn mutate(&self, apply: impl FnOnce(&mut RecordingState)) -> Result<()> {
            let mut state = self.state.borrow_mut();
            let attempt = state.attempt;
            state.attempt += 1;
            apply(&mut state);
            if state.fail_at == Some(attempt) {
                Err(BlError::ValueError(format!("step {attempt} failed")))
            } else {
                Ok(())
            }
        }
    }

    impl TextureMutationBackend for RecordingBackend {
        type Image = String;
        type Node = String;

        fn load_image(&self, path: &str) -> Result<LoadedImage<Self::Image>> {
            let mut state = self.state.borrow_mut();
            let attempt = state.attempt;
            state.attempt += 1;
            if state.fail_at == Some(attempt) {
                return Err(BlError::ValueError(format!("step {attempt} failed")));
            }
            let newly_created = state.images.insert(path.to_owned());
            Ok(LoadedImage {
                image: path.to_owned(),
                newly_created,
            })
        }

        fn clone_image(&self, image: &Self::Image) -> Self::Image {
            image.clone()
        }

        fn remove_image(&self, image: &Self::Image) -> Result<()> {
            let mut state = self.state.borrow_mut();
            state.rollback_order.push("image".to_owned());
            if state.fail_rollbacks.contains("image") {
                return Err(BlError::ValueError("rollback image failed".to_owned()));
            }
            state.images.remove(image);
            Ok(())
        }

        fn set_non_color(&self, _image: &Self::Image) -> Result<()> {
            self.mutate(|_| {})
        }

        fn add_node(&self, kind: TextureNodeKind) -> Result<Self::Node> {
            let name = match kind {
                TextureNodeKind::Image => "image",
                TextureNodeKind::NormalMap => "normal",
                TextureNodeKind::Environment => "environment",
            };
            let mut state = self.state.borrow_mut();
            let attempt = state.attempt;
            state.attempt += 1;
            if state.fail_at == Some(attempt) {
                return Err(BlError::ValueError(format!("step {attempt} failed")));
            }
            state.nodes.insert(name.to_owned());
            Ok(name.to_owned())
        }

        fn clone_node(&self, node: &Self::Node) -> Self::Node {
            node.clone()
        }

        fn remove_node(&self, node: &Self::Node) -> Result<()> {
            let mut state = self.state.borrow_mut();
            let rollback_key = format!("node:{node}");
            state.rollback_order.push(rollback_key.clone());
            if state.fail_rollbacks.contains(&rollback_key) {
                return Err(BlError::ValueError(format!("rollback node {node} failed")));
            }
            state.nodes.remove(node);
            state.bindings.remove(node);
            state.links.retain(|(from, to)| from != node && to != node);
            Ok(())
        }

        fn bind_image(&self, node: &Self::Node, image: &Self::Image) -> Result<()> {
            self.mutate(|state| {
                state.bindings.insert(node.clone(), image.clone());
            })
        }

        fn link(
            &self,
            from: &Self::Node,
            _output: &str,
            to: &Self::Node,
            _input: &str,
        ) -> Result<()> {
            self.mutate(|state| {
                state.links.insert((from.clone(), to.clone()));
            })
        }

        fn target(&self) -> Self::Node {
            "target".to_owned()
        }

        fn preflight_target_input(&self, _input: &str) -> Result<()> {
            if self.state.borrow().reject_target_input {
                Err(BlError::ValueError(
                    "target input is unavailable".to_owned(),
                ))
            } else {
                Ok(())
            }
        }
    }

    fn diagnostics(error: &BlError, output: &mut Vec<String>) {
        match error {
            BlError::PrimaryAndCleanup { primary, cleanup } => {
                diagnostics(primary, output);
                diagnostics(cleanup, output);
            }
            other => output.push(other.to_string()),
        }
    }

    fn assert_failure_positions(plan: TexturePlan, steps: usize) {
        for fail_at in 0..steps {
            let backend = RecordingBackend {
                state: RefCell::new(RecordingState {
                    fail_at: Some(fail_at),
                    ..RecordingState::default()
                }),
            };
            let result = execute_texture_plan(&backend, "texture.png", plan);
            assert!(result.is_err(), "failure {fail_at} must fail");
            let state = backend.state.borrow();
            assert!(state.images.is_empty(), "failure {fail_at} left images");
            assert!(state.nodes.is_empty(), "failure {fail_at} left nodes");
            assert!(state.bindings.is_empty(), "failure {fail_at} left bindings");
            assert!(state.links.is_empty(), "failure {fail_at} left links");

            let expected: Vec<String> = match plan {
                TexturePlan::BaseColor => match fail_at {
                    0 => vec![],
                    1 => vec!["image".to_owned()],
                    _ => vec!["node:image".to_owned(), "image".to_owned()],
                },
                TexturePlan::Environment => match fail_at {
                    0 => vec![],
                    1 => vec!["image".to_owned()],
                    _ => vec!["node:environment".to_owned(), "image".to_owned()],
                },
                TexturePlan::Roughness => match fail_at {
                    0 => vec![],
                    1 | 2 => vec!["image".to_owned()],
                    _ => vec!["node:image".to_owned(), "image".to_owned()],
                },
                TexturePlan::Normal => match fail_at {
                    0 => vec![],
                    1 | 2 => vec!["image".to_owned()],
                    3 | 4 => vec!["node:image".to_owned(), "image".to_owned()],
                    _ => vec![
                        "node:normal".to_owned(),
                        "node:image".to_owned(),
                        "image".to_owned(),
                    ],
                },
            };
            assert_eq!(state.rollback_order, expected, "failure {fail_at}");
        }
    }

    #[test]
    fn one_node_plans_restore_every_failure_position() {
        assert_failure_positions(TexturePlan::BaseColor, 4);
        assert_failure_positions(TexturePlan::Roughness, 5);
        assert_failure_positions(TexturePlan::Environment, 4);
    }

    #[test]
    fn normal_plan_restores_every_failure_position() {
        assert_failure_positions(TexturePlan::Normal, 7);
    }

    #[test]
    fn texture_plan_attempts_and_preserves_every_cleanup_failure() {
        let backend = RecordingBackend {
            state: RefCell::new(RecordingState {
                fail_at: Some(6),
                fail_rollbacks: BTreeSet::from([
                    "node:normal".to_owned(),
                    "node:image".to_owned(),
                    "image".to_owned(),
                ]),
                ..RecordingState::default()
            }),
        };
        let error = execute_texture_plan(&backend, "texture.png", TexturePlan::Normal)
            .expect_err("last link must fail");
        let state = backend.state.borrow();
        assert_eq!(state.rollback_order, ["node:normal", "node:image", "image"]);
        let mut messages = Vec::new();
        diagnostics(&error, &mut messages);
        assert_eq!(messages.len(), 4);
        assert!(messages[0].contains("step 6 failed"));
        assert!(messages[1].contains("rollback node normal failed"));
        assert!(messages[2].contains("rollback node image failed"));
        assert!(messages[3].contains("rollback image failed"));
    }

    #[test]
    fn texture_plan_success_keeps_resources_without_rollback() {
        let backend = RecordingBackend::default();
        execute_texture_plan(&backend, "texture.png", TexturePlan::Normal).unwrap();
        let state = backend.state.borrow();
        assert_eq!(state.images.len(), 1);
        assert_eq!(state.nodes.len(), 2);
        assert_eq!(state.links.len(), 2);
        assert_eq!(state.rollback_order, [] as [String; 0]);
    }

    #[test]
    fn rollback_does_not_remove_an_image_that_preceded_the_load() {
        let backend = RecordingBackend {
            state: RefCell::new(RecordingState {
                images: BTreeSet::from(["texture.png".to_owned()]),
                fail_at: Some(2),
                ..RecordingState::default()
            }),
        };

        let result = execute_texture_plan(&backend, "texture.png", TexturePlan::BaseColor);
        assert!(result.is_err(), "the injected binding failure must fail");
        let state = backend.state.borrow();
        assert_eq!(state.images, BTreeSet::from(["texture.png".to_owned()]));
        assert!(state.nodes.is_empty());
        assert_eq!(state.rollback_order, ["node:image"]);
    }

    #[test]
    fn borrowed_base_color_failures_preserve_image_and_previous_graph() {
        for fail_at in 0..3 {
            let backend = RecordingBackend {
                state: RefCell::new(RecordingState {
                    images: BTreeSet::from(["borrowed-image".to_owned()]),
                    nodes: BTreeSet::from(["original-node".to_owned()]),
                    links: BTreeSet::from([("original-node".to_owned(), "target".to_owned())]),
                    fail_at: Some(fail_at),
                    ..RecordingState::default()
                }),
            };

            let error = execute_borrowed_base_color(&backend, &"borrowed-image".to_owned())
                .expect_err("injected borrowed-image graph failure must fail");
            assert!(matches!(error, BlError::PartialMutation { .. }));
            let state = backend.state.borrow();
            assert_eq!(state.images, BTreeSet::from(["borrowed-image".to_owned()]));
            assert_eq!(state.nodes, BTreeSet::from(["original-node".to_owned()]));
            assert_eq!(
                state.links,
                BTreeSet::from([("original-node".to_owned(), "target".to_owned())])
            );
            assert_eq!(
                state.rollback_order,
                if fail_at == 0 {
                    vec![]
                } else {
                    vec!["node:image".to_owned()]
                }
            );
        }
    }

    #[test]
    fn borrowed_base_color_preflight_failure_preserves_evaluated_work_boundary() {
        let backend = RecordingBackend {
            state: RefCell::new(RecordingState {
                images: BTreeSet::from(["borrowed-image".to_owned()]),
                nodes: BTreeSet::from(["original-node".to_owned()]),
                links: BTreeSet::from([("original-node".to_owned(), "target".to_owned())]),
                reject_target_input: true,
                ..RecordingState::default()
            }),
        };

        let error = execute_borrowed_base_color(&backend, &"borrowed-image".to_owned())
            .expect_err("missing target input must fail before graph mutation");
        assert!(
            matches!(error, BlError::ValueError(message) if message == "target input is unavailable")
        );
        let state = backend.state.borrow();
        assert_eq!(state.attempt, 0, "preflight must not dispatch a write");
        assert_eq!(state.images, BTreeSet::from(["borrowed-image".to_owned()]));
        assert_eq!(state.nodes, BTreeSet::from(["original-node".to_owned()]));
        assert_eq!(
            state.links,
            BTreeSet::from([("original-node".to_owned(), "target".to_owned())])
        );
        assert!(
            state.rollback_order.is_empty(),
            "no rollback may run, got {:?}",
            state.rollback_order
        );
    }

    #[test]
    fn preexisting_data_map_failure_is_partial_after_load() {
        let backend = RecordingBackend {
            state: RefCell::new(RecordingState {
                images: BTreeSet::from(["texture.png".to_owned()]),
                ..RecordingState::default()
            }),
        };

        let error = execute_texture_plan(&backend, "texture.png", TexturePlan::Roughness)
            .expect_err("a shared image must not be recolored");
        assert!(matches!(
            error,
            BlError::PartialMutation {
                operation: "install shader texture",
                completed_steps: 1,
                source,
            } if matches!(&*source, BlError::ValueError(message)
                if message == "cannot assign Non-Color to a pre-existing image datablock")
        ));
        let state = backend.state.borrow();
        assert_eq!(
            state.attempt, 1,
            "no colorspace or graph write followed the load"
        );
        assert_eq!(state.images, BTreeSet::from(["texture.png".to_owned()]));
        assert!(state.nodes.is_empty());
        assert_eq!(state.rollback_order, [] as [String; 0]);
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one embedded Python fixture drives every image-load uncertainty case"
    )]
    fn image_load_uncertainty_cleans_only_a_unique_new_pointer() {
        use pyo3::types::PyDict;
        use std::ffi::CString;

        let _python = crate::utils::test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let globals = PyDict::new(py);
            let code = CString::new(
                r"class Image:
    def __init__(self, name, pointer):
        self.name = name
        self.pointer = pointer
    def as_pointer(self):
        return self.pointer

class BadPointer:
    def as_pointer(self):
        raise RuntimeError('pointer extraction failed')

class Images:
    def __init__(self, mode):
        self.mode = mode
        self.items = [Image('existing', 1)]
        self.fail_snapshot = False
    def __iter__(self):
        if self.fail_snapshot:
            raise RuntimeError('image snapshot failed')
        return iter(self.items)
    def load(self, path, **kwargs):
        assert kwargs.get('check_existing') is False
        if self.mode == 'call_error':
            self.items.append(Image(path, 2))
            raise RuntimeError('load failed after insertion')
        if self.mode == 'remove_error':
            self.items.append(Image(path, 2))
            raise RuntimeError('load failed before cleanup')
        if self.mode == 'pointer_error':
            self.items.append(Image(path, 2))
            return BadPointer()
        if self.mode == 'extract_error':
            image = Image(path, 2)
            self.items.append(image)
            return image
        if self.mode == 'ambiguous':
            self.items.extend((Image(path + '-a', 2), Image(path + '-b', 3)))
            raise RuntimeError('ambiguous load failure')
        if self.mode == 'ambiguous_pointer':
            self.items.extend((Image(path + '-a', 2), Image(path + '-b', 3)))
            return BadPointer()
        if self.mode == 'snapshot_error':
            image = Image(path, 2)
            self.items.append(image)
            self.fail_snapshot = True
            return image
        if self.mode in ('remove_existing',):
            image = Image(path, 2)
            self.items.pop(0)
            self.items.append(image)
            return image
        if self.mode in ('shared_stray', 'stray_remove_error'):
            self.items.append(Image(path + '-stray', 2))
            return self.items[0]
        if self.mode == 'pointer_mismatch':
            self.items.append(Image(path, 2))
            return Image(path + '-returned', 3)
        if self.mode in ('cleanup_noop', 'cleanup_collateral'):
            image = Image(path, 2)
            self.items.append(image)
            return image
        if self.mode == 'shared':
            return self.items[0]
        raise RuntimeError('unknown test mode')
    def remove(self, image):
        if self.mode in ('remove_error', 'stray_remove_error'):
            raise RuntimeError('image cleanup failed')
        if self.mode == 'cleanup_noop':
            return
        if self.mode == 'cleanup_collateral':
            self.items = [item for item in self.items if item is not image and item.name != 'existing']
            return
        self.items.remove(image)

def make_images(mode):
    return Images(mode)
",
            )
            .expect("fake image source has no interior NUL");
            py.run(code.as_c_str(), Some(&globals), None)?;
            let make_images = globals.get_item("make_images")?.ok_or_else(|| {
                BlError::ValueError("fake image factory was not created".to_owned())
            })?;

            for mode in ["call_error", "pointer_error", "extract_error"] {
                let images = make_images.call1((mode,))?;
                let result: Result<LoadedImage<()>> =
                    load_image_with_ownership(&images, "texture.png", |_| {
                        Err(BlError::TypeError(
                            "injected image extraction failure".to_owned(),
                        ))
                    });
                assert!(result.is_err(), "{mode} must fail");
                assert!(matches!(
                    &result,
                    Err(BlError::PartialMutation { operation, .. })
                        if *operation == "load shader image"
                ));
                let items = images.getattr(intern!(py, "items"))?;
                assert_eq!(items.len()?, 1, "{mode} must remove its unique new image");
                assert_eq!(
                    items
                        .get_item(0)?
                        .getattr(intern!(py, "name"))?
                        .extract::<String>()?,
                    "existing",
                    "{mode} must preserve the pre-existing image"
                );
            }

            let images = make_images.call1(("shared",))?;
            let result: Result<LoadedImage<()>> =
                load_image_with_ownership(&images, "texture.png", |_| {
                    Err(BlError::TypeError(
                        "injected shared extraction failure".to_owned(),
                    ))
                });
            assert!(result.is_err(), "shared extraction must fail");
            assert!(matches!(
                &result,
                Err(BlError::PartialMutation { operation, .. })
                    if *operation == "load shader image"
            ));
            let items = images.getattr(intern!(py, "items"))?;
            assert_eq!(items.len()?, 1);
            assert_eq!(
                items
                    .get_item(0)?
                    .getattr(intern!(py, "name"))?
                    .extract::<String>()?,
                "existing"
            );

            let images = make_images.call1(("ambiguous",))?;
            let result: Result<LoadedImage<()>> =
                load_image_with_ownership(&images, "texture.png", |_| {
                    Err(BlError::TypeError(
                        "injected ambiguous load failure".to_owned(),
                    ))
                });
            assert!(result.is_err(), "ambiguous load must fail");
            assert!(matches!(
                &result,
                Err(BlError::PartialMutation { operation, .. })
                    if *operation == "load shader image"
            ));
            let items = images.getattr(intern!(py, "items"))?;
            assert_eq!(
                items.len()?,
                3,
                "ambiguous ownership must not remove any image"
            );
            assert_eq!(
                items
                    .try_iter()?
                    .map(|image| Ok(image?.getattr(intern!(py, "name"))?.extract::<String>()?))
                    .collect::<Result<Vec<_>>>()?,
                ["existing", "texture.png-a", "texture.png-b"]
            );

            let images = make_images.call1(("ambiguous_pointer",))?;
            let result: Result<LoadedImage<()>> =
                load_image_with_ownership(&images, "texture.png", |_| Ok(()));
            assert!(matches!(
                &result,
                Err(BlError::PartialMutation { operation, .. })
                    if *operation == "load shader image"
            ));
            let items = images.getattr(intern!(py, "items"))?;
            assert_eq!(items.len()?, 3);
            assert_eq!(
                items
                    .try_iter()?
                    .map(|image| Ok(image?.getattr(intern!(py, "name"))?.extract::<String>()?))
                    .collect::<Result<Vec<_>>>()?,
                ["existing", "texture.png-a", "texture.png-b"]
            );

            let images = make_images.call1(("remove_error",))?;
            let result: Result<LoadedImage<()>> =
                load_image_with_ownership(&images, "texture.png", |_| {
                    Err(BlError::TypeError(
                        "injected image extraction failure".to_owned(),
                    ))
                });
            assert!(matches!(
                &result,
                Err(BlError::PartialMutation { operation, source, .. })
                    if *operation == "load shader image"
                        && matches!(source.as_ref(), BlError::PrimaryAndCleanup { primary, cleanup }
                            if matches!(primary.as_ref(), BlError::PyError(_))
                                && matches!(cleanup.as_ref(), BlError::PyError(_)))
            ));
            assert_eq!(images.getattr(intern!(py, "items"))?.len()?, 2);

            let images = make_images.call1(("snapshot_error",))?;
            let result: Result<LoadedImage<()>> =
                load_image_with_ownership(&images, "texture.png", |_| Ok(()));
            assert!(matches!(
                &result,
                Err(BlError::PartialMutation { operation, .. })
                    if *operation == "load shader image"
            ));
            assert_eq!(
                images.getattr(intern!(py, "items"))?.len()?,
                2,
                "cleanup cannot claim success when the post-load snapshot is unavailable"
            );

            let images = make_images.call1(("shared_stray",))?;
            let result: Result<LoadedImage<()>> =
                load_image_with_ownership(&images, "texture.png", |_| Ok(()));
            assert!(matches!(
                &result,
                Err(BlError::PartialMutation { operation, .. })
                    if *operation == "load shader image"
            ));
            assert_eq!(
                images.getattr(intern!(py, "items"))?.len()?,
                2,
                "returned/existing identity mismatch must retain the unexpected addition"
            );

            let images = make_images.call1(("pointer_mismatch",))?;
            let result: Result<LoadedImage<()>> =
                load_image_with_ownership(&images, "texture.png", |_| Ok(()));
            assert!(matches!(
                &result,
                Err(BlError::PartialMutation { operation, .. })
                    if *operation == "load shader image"
            ));
            assert_eq!(
                images.getattr(intern!(py, "items"))?.len()?,
                2,
                "returned pointer mismatch must retain the unowned addition"
            );

            let images = make_images.call1(("remove_existing",))?;
            let result: Result<LoadedImage<()>> =
                load_image_with_ownership(&images, "texture.png", |_| Ok(()));
            assert!(matches!(
                &result,
                Err(BlError::PartialMutation { operation, .. })
                    if *operation == "load shader image"
            ));
            assert_eq!(
                images.getattr(intern!(py, "items"))?.len()?,
                1,
                "a load that removed an existing image must not clean its replacement"
            );

            let images = make_images.call1(("stray_remove_error",))?;
            let result: Result<LoadedImage<()>> =
                load_image_with_ownership(&images, "texture.png", |_| Ok(()));
            assert!(matches!(
                &result,
                Err(BlError::PartialMutation { operation, .. })
                    if *operation == "load shader image"
            ));
            let items = images.getattr(intern!(py, "items"))?;
            assert_eq!(items.len()?, 2);
            assert_eq!(
                items
                    .try_iter()?
                    .map(|image| Ok(image?.getattr(intern!(py, "name"))?.extract::<String>()?))
                    .collect::<Result<Vec<_>>>()?,
                ["existing", "texture.png-stray"]
            );

            for mode in ["cleanup_noop", "cleanup_collateral"] {
                let images = make_images.call1((mode,))?;
                let result: Result<LoadedImage<()>> =
                    load_image_with_ownership(&images, "texture.png", |_| {
                        Err(BlError::TypeError("injected extraction failure".to_owned()))
                    });
                assert!(matches!(
                    &result,
                    Err(BlError::PartialMutation { operation, source, .. })
                        if *operation == "load shader image"
                            && matches!(source.as_ref(), BlError::PrimaryAndCleanup { cleanup, .. }
                                if matches!(cleanup.as_ref(), BlError::ValueError(message)
                                    if message.contains("image rollback")))
                ));
                let expected_len = if mode == "cleanup_noop" { 2 } else { 0 };
                assert_eq!(
                    images.getattr(intern!(py, "items"))?.len()?,
                    expected_len,
                    "{mode} cleanup outcome"
                );
            }
            Ok(())
        })
        .expect("image ownership test must initialize Python");
    }

    #[test]
    fn texture_property_setters_reject_faults_and_silent_readback_mismatches() {
        use pyo3::types::PyDict;
        use std::ffi::CString;

        let _python = crate::utils::test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let globals = PyDict::new(py);
            let code = CString::new(
                r"class Colorspace:
    def __init__(self, mode):
        self.mode = mode
        self._name = 'sRGB'
    @property
    def name(self):
        return self._name
    @name.setter
    def name(self, value):
        if self.mode == 'error':
            raise RuntimeError('colorspace setter failed')
        if self.mode != 'mismatch':
            self._name = value

class Image:
    def __init__(self, mode, pointer=11):
        self.colorspace_settings = Colorspace(mode)
        self.pointer = pointer
    def as_pointer(self):
        return self.pointer

class Node:
    def __init__(self, mode):
        self.mode = mode
        self._image = None
    @property
    def image(self):
        return self._image
    @image.setter
    def image(self, value):
        if self.mode == 'error':
            raise RuntimeError('image setter failed')
        if self.mode != 'mismatch':
            self._image = value

def make_image(mode):
    return Image(mode)

def make_node(mode):
    return Node(mode)
",
            )
            .expect("fake texture setter source has no interior NUL");
            py.run(code.as_c_str(), Some(&globals), None)?;
            let make_image = globals
                .get_item("make_image")?
                .ok_or_else(|| BlError::ValueError("fake image factory missing".to_owned()))?;
            let make_node = globals
                .get_item("make_node")?
                .ok_or_else(|| BlError::ValueError("fake node factory missing".to_owned()))?;

            let image = make_image.call1(("ok",))?;
            set_image_non_color(&image)?;
            let image = make_image.call1(("mismatch",))?;
            let error = set_image_non_color(&image).expect_err("silent colorspace no-op");
            assert!(matches!(
                error,
                BlError::ValueError(message)
                    if message.contains("shader image colorspace readback mismatch")
            ));
            let image = make_image.call1(("error",))?;
            assert!(matches!(
                set_image_non_color(&image),
                Err(BlError::PyError(_))
            ));

            let image = make_image.call1(("ok",))?;
            let node = make_node.call1(("ok",))?;
            bind_image_with_readback(&node, &image)?;
            let node = make_node.call1(("mismatch",))?;
            let error =
                bind_image_with_readback(&node, &image).expect_err("silent image binding no-op");
            assert!(matches!(
                error,
                BlError::ValueError(message)
                    if message.contains("shader image binding readback mismatch")
            ));
            let node = make_node.call1(("error",))?;
            assert!(matches!(
                bind_image_with_readback(&node, &image),
                Err(BlError::PyError(_))
            ));
            Ok(())
        })
        .expect("texture setter readback test must initialize Python");
    }

    #[test]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the f32 narrowing models Blender's 32-bit scalar storage"
    )]
    fn shader_readback_postcondition_accepts_exact_float_storage_rounding() {
        let expected_scalar = 0.7_f64;
        let actual_scalar = f64::from(expected_scalar as f32);
        require_shader_readback(
            "set material PBR",
            "Roughness",
            &expected_scalar,
            actual_scalar,
        )
        .expect("the scalar's exact f32 storage representation is valid");

        let expected_color = [0.8_f64, 0.1, 0.25, 1.0];
        let actual_color = expected_color.map(|value| f64::from(value as f32));
        require_shader_readback(
            "set material PBR",
            "Base Color",
            &expected_color,
            actual_color,
        )
        .expect("each color component's exact f32 storage representation is valid");
    }

    trait FakeShaderSocket: PyTypeMarker {
        type Value: std::fmt::Debug;

        fn read(&self, py: Python<'_>) -> PyResult<Self::Value>;
        fn write(&self, py: Python<'_>, value: &Self::Value) -> PyResult<()>;

        fn clone_socket(&self, py: Python<'_>) -> Self {
            self.clone_ref(py)
        }
    }

    impl FakeShaderSocket for NodeSocketColor {
        type Value = [f64; 4];

        fn read(&self, py: Python<'_>) -> PyResult<Self::Value> {
            self.default_value(py)
        }

        fn write(&self, py: Python<'_>, value: &Self::Value) -> PyResult<()> {
            self.set_default_value(py, value)
        }
    }

    impl FakeShaderSocket for NodeSocketFloatFactor {
        type Value = f64;

        fn read(&self, py: Python<'_>) -> PyResult<Self::Value> {
            self.default_value(py)
        }

        fn write(&self, py: Python<'_>, value: &Self::Value) -> PyResult<()> {
            self.set_default_value(py, *value)
        }
    }

    impl FakeShaderSocket for NodeSocketFloat {
        type Value = f64;

        fn read(&self, py: Python<'_>) -> PyResult<Self::Value> {
            self.default_value(py)
        }

        fn write(&self, py: Python<'_>, value: &Self::Value) -> PyResult<()> {
            self.set_default_value(py, *value)
        }
    }

    fn fake_shader_write<'py, S>(
        socket: &S,
        py: Python<'py>,
        operation: &'static str,
        name: &'static str,
        value: S::Value,
        previous: S::Value,
    ) -> ShaderInputWrite<'py>
    where
        S: FakeShaderSocket + 'py,
        S::Value: ShaderReadbackValue + 'py,
    {
        let apply_socket = socket.clone_socket(py);
        let rollback_socket = socket.clone_socket(py);
        ShaderInputWrite::new(
            move || {
                apply_socket.write(py, &value)?;
                require_shader_readback(operation, name, &value, apply_socket.read(py)?)
            },
            move || {
                rollback_socket.write(py, &previous)?;
                require_shader_readback(operation, name, &previous, rollback_socket.read(py)?)
            },
        )
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one embedded Python fixture drives every material and world failure case"
    )]
    #[allow(
        clippy::float_cmp,
        reason = "fake sockets return stored values unchanged, so exact equality proves restore"
    )]
    fn fake_python_socket_setters_restore_each_material_and_world_failure() {
        use pyo3::types::PyDict;
        use std::ffi::CString;

        let _python = crate::utils::test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let sys = py.import("sys")?;
            let modules_object = sys.getattr("modules")?;
            let modules = modules_object
                .cast::<PyDict>()
                .map_err(|_| BlError::TypeError("sys.modules was not a dict".to_owned()))?;
            let previous_bpy = modules.get_item("bpy")?;
            let previous_bpy_types = modules.get_item("bpy.types")?;
            let globals = PyDict::new(py);
            let code = CString::new(
                r"import sys, types
class Controller:
    def __init__(self, fail_at, fail_restore, clamp, silent_restore):
        self.calls = 0
        self.fail_at = fail_at
        self.fail_restore = fail_restore
        self.clamp = clamp
        self.silent_restore = silent_restore
class ColorSocket:
    def __init__(self, controller):
        self.controller = controller
        self.value = [0.1, 0.2, 0.3, 0.4]
        self.initial = list(self.value)
    @property
    def default_value(self):
        return list(self.value)
    @default_value.setter
    def default_value(self, value):
        candidate = list(value)
        if self.controller.fail_restore and candidate == self.initial:
            raise RuntimeError('restore setter failed')
        if self.controller.silent_restore and candidate == self.initial:
            return
        self.value = candidate
        call = self.controller.calls
        self.controller.calls += 1
        if call == self.controller.fail_at:
            raise RuntimeError('apply setter failed')
class FloatFactorSocket:
    def __init__(self, controller, initial):
        self.controller = controller
        self.value = initial
        self.initial = initial
    @property
    def default_value(self):
        return self.value
    @default_value.setter
    def default_value(self, value):
        if self.controller.fail_restore and value == self.initial:
            raise RuntimeError('restore setter failed')
        if self.controller.silent_restore and value == self.initial:
            return
        if self.controller.clamp:
            value = min(1.0, value)
        self.value = value
        call = self.controller.calls
        self.controller.calls += 1
        if call == self.controller.fail_at:
            raise RuntimeError('apply setter failed')
class FloatSocket(FloatFactorSocket):
    pass
def make_sockets(fail_at, fail_restore=False, clamp=False, silent_restore=False):
    controller = Controller(fail_at, fail_restore, clamp, silent_restore)
    return (ColorSocket(controller), FloatFactorSocket(controller, 0.2),
            FloatFactorSocket(controller, 0.3), FloatSocket(controller, 1.0))
fake_bpy = types.ModuleType('bpy')
fake_types = types.ModuleType('bpy.types')
fake_types.NodeSocketColor = ColorSocket
fake_types.NodeSocketFloatFactor = FloatFactorSocket
fake_types.NodeSocketFloat = FloatSocket
fake_bpy.types = fake_types
sys.modules['bpy'] = fake_bpy
sys.modules['bpy.types'] = fake_types
",
            )
            .expect("fake socket source has no interior NUL");
            py.run(code.as_c_str(), Some(&globals), None)?;
            let fake_bpy = globals
                .get_item("fake_bpy")?
                .ok_or_else(|| BlError::ValueError("fake bpy module was not created".to_owned()))?;
            let fake_types = globals
                .get_item("fake_types")?
                .ok_or_else(|| BlError::ValueError("fake bpy types was not created".to_owned()))?;
            modules.set_item("bpy", &fake_bpy)?;
            modules.set_item("bpy.types", &fake_types)?;
            let make_sockets = globals.get_item("make_sockets")?.ok_or_else(|| {
                BlError::ValueError("fake socket factory was not created".to_owned())
            })?;

            let result = (|| -> Result<()> {
                let material_color = [0.9, 0.8, 0.7, 1.0];
                for fail_at in 0_usize..3 {
                    let sockets = make_sockets.call1((fail_at, false))?;
                    let color: NodeSocketColor = sockets.get_item(0)?.extract()?;
                    let metallic: NodeSocketFloatFactor = sockets.get_item(1)?.extract()?;
                    let roughness: NodeSocketFloatFactor = sockets.get_item(2)?.extract()?;
                    let color_previous = color.default_value(py)?;
                    let metallic_previous = metallic.default_value(py)?;
                    let roughness_previous = roughness.default_value(py)?;

                    let result = execute_shader_writes(
                        "set material PBR",
                        [
                            fake_shader_write(
                                &color,
                                py,
                                "set material PBR",
                                "Base Color",
                                material_color,
                                color_previous,
                            ),
                            fake_shader_write(
                                &metallic,
                                py,
                                "set material PBR",
                                "Metallic",
                                0.6,
                                metallic_previous,
                            ),
                            fake_shader_write(
                                &roughness,
                                py,
                                "set material PBR",
                                "Roughness",
                                0.7,
                                roughness_previous,
                            ),
                        ],
                    );
                    assert!(matches!(
                        result,
                        Err(BlError::PartialMutation {
                            operation: "set material PBR",
                            completed_steps,
                            ..
                        }) if completed_steps == fail_at
                    ));
                    assert_eq!(color.default_value(py)?, color_previous);
                    assert_eq!(metallic.default_value(py)?, metallic_previous);
                    assert_eq!(roughness.default_value(py)?, roughness_previous);
                }

                for fail_at in 0_usize..2 {
                    let sockets = make_sockets.call1((fail_at, false))?;
                    let color: NodeSocketColor = sockets.get_item(0)?.extract()?;
                    let strength: NodeSocketFloat = sockets.get_item(3)?.extract()?;
                    let color_previous = color.default_value(py)?;
                    let strength_previous = strength.default_value(py)?;

                    let result = execute_shader_writes(
                        "set world background",
                        [
                            fake_shader_write(
                                &color,
                                py,
                                "set world background",
                                "Color",
                                [0.8, 0.7, 0.6, 1.0],
                                color_previous,
                            ),
                            fake_shader_write(
                                &strength,
                                py,
                                "set world background",
                                "Strength",
                                2.0,
                                strength_previous,
                            ),
                        ],
                    );
                    assert!(matches!(
                        result,
                        Err(BlError::PartialMutation {
                            operation: "set world background",
                            completed_steps,
                            ..
                        }) if completed_steps == fail_at
                    ));
                    assert_eq!(color.default_value(py)?, color_previous);
                    assert_eq!(strength.default_value(py)?, strength_previous);
                }

                let sockets = make_sockets.call1((99_usize, false, true))?;
                let metallic: NodeSocketFloatFactor = sockets.get_item(1)?.extract()?;
                let previous = metallic.default_value(py)?;
                let error = execute_shader_writes(
                    "set material PBR",
                    [fake_shader_write(
                        &metallic,
                        py,
                        "set material PBR",
                        "Metallic",
                        2.0,
                        previous,
                    )],
                )
                .expect_err("a silently clamped descriptor must be rejected");
                assert!(matches!(
                    error,
                    BlError::PartialMutation {
                        operation: "set material PBR",
                        completed_steps: 0,
                        ..
                    }
                ));
                assert_eq!(metallic.default_value(py)?, previous);

                let sockets = make_sockets.call1((99_usize, true))?;
                let color: NodeSocketColor = sockets.get_item(0)?.extract()?;
                let previous = color.default_value(py)?;
                let apply = color.clone_ref(py);
                let rollback = color.clone_ref(py);
                let error = execute_shader_writes(
                    "set material PBR",
                    [ShaderInputWrite::new(
                        move || {
                            apply.set_default_value(py, &[0.6, 0.5, 0.4, 1.0])?;
                            Err(BlError::ValueError("primary socket failure".to_owned()))
                        },
                        move || {
                            rollback.set_default_value(py, &previous)?;
                            require_shader_readback(
                                "restore material PBR",
                                "Base Color",
                                &previous,
                                rollback.default_value(py)?,
                            )
                        },
                    )],
                )
                .expect_err("primary socket failure must be reported");
                let mut messages = Vec::new();
                diagnostics(&error, &mut messages);
                assert_eq!(messages.len(), 2);
                assert!(messages[0].contains("primary socket failure"));
                assert!(messages[1].contains("restore setter failed"));
                assert!(matches!(
                    error,
                    BlError::PrimaryAndCleanup { primary, cleanup }
                        if matches!(*primary, BlError::PartialMutation {
                            operation: "set material PBR",
                            completed_steps: 0,
                            ..
                        })
                        && matches!(*cleanup, BlError::PyError(_))
                ));

                let sockets = make_sockets.call1((99_usize, false, false, true))?;
                let color: NodeSocketColor = sockets.get_item(0)?.extract()?;
                let previous = color.default_value(py)?;
                let apply = color.clone_ref(py);
                let rollback = color.clone_ref(py);
                let error = execute_shader_writes(
                    "set material PBR",
                    [ShaderInputWrite::new(
                        move || {
                            apply.set_default_value(py, &[0.6, 0.5, 0.4, 1.0])?;
                            Err(BlError::ValueError("primary socket failure".to_owned()))
                        },
                        move || {
                            rollback.set_default_value(py, &previous)?;
                            require_shader_readback(
                                "restore material PBR",
                                "Base Color",
                                &previous,
                                rollback.default_value(py)?,
                            )
                        },
                    )],
                )
                .expect_err("a silent rollback no-op must be rejected");
                assert!(matches!(
                    error,
                    BlError::PrimaryAndCleanup { primary, cleanup }
                        if matches!(*primary, BlError::PartialMutation {
                            operation: "set material PBR",
                            completed_steps: 0,
                            ..
                        })
                        && matches!(&*cleanup, BlError::ValueError(message)
                            if message.contains("restore material PBR Base Color readback mismatch"))
                ));
                Ok(())
            })();

            match previous_bpy {
                Some(previous) => modules.set_item("bpy", previous)?,
                None => modules.del_item("bpy")?,
            }
            match previous_bpy_types {
                Some(previous) => modules.set_item("bpy.types", previous)?,
                None => modules.del_item("bpy.types")?,
            }
            result
        })
        .expect("fake Python socket transaction test must initialize Python");
    }
}
