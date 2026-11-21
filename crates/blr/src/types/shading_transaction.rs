//! Private transactional texture-graph construction shared by materials and worlds.

use std::collections::BTreeMap;
use std::path::Path;

use blr_sys::bpy::types::{
    Image, Node, NodeSocketColor, NodeSocketColorMethods, NodeSocketFloat, NodeSocketFloatFactor,
    NodeSocketFloatFactorMethods, NodeSocketFloatMethods, ShaderNodeNormalMap,
    ShaderNodeTexEnvironment, ShaderNodeTexImage, ShaderNodeTree,
};
use blr_sys::{PyObjectBase, PyTypeMarker};
use pyo3::intern;
use pyo3::prelude::{Bound, Py, PyAny, PyResult, Python};
use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods};

use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::types::nodes::{NodeExt, NodeTreeExt};
use crate::types::objects::mesh_geometry;
use crate::utils::transaction::DispatchOutcome;
use crate::utils::{python_helpers, transaction};
use std::fmt::Debug;
use std::result;

pub(crate) fn validate_shader_inputs(values: &[f64]) -> Result<()> {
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
fn partial_image_load(source: BlError) -> BlError {
    if matches!(&source, BlError::PartialMutation { .. }) {
        source
    } else {
        BlError::PartialMutation {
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
        snapshot.insert(python_helpers::rna_pointer(&image)?, image.unbind());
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
    let pointer = python_helpers::rna_pointer(image.bind(py))?;
    let before = snapshot_images(images)?;
    if !before.contains_key(&pointer) {
        return Err(BlError::ValueError(format!(
            "image rollback target {pointer} was absent before removal"
        )));
    }
    let mut expected = before;
    expected.remove(&pointer);
    images.call_method1(intern!(py, "remove"), (image.bind(py),))?;
    let after = snapshot_images(images)?;
    if after.contains_key(&pointer) {
        return Err(BlError::ValueError(format!(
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
        return Err(BlError::ValueError(format!(
            "image rollback changed unrelated identity (expected {expected_pointers:?}, got {actual_pointers:?})"
        )));
    }
    Ok(())
}

fn image_load_error(
    images: &Bound<'_, PyAny>,
    primary: BlError,
    owned_image: Option<Py<PyAny>>,
) -> BlError {
    let error = match owned_image {
        Some(image) => match remove_raw_image(images, &image) {
            Ok(()) => primary,
            Err(cleanup) => BlError::PrimaryAndCleanup {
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
            let primary = BlError::from(error);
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
                Err(snapshot_error) => Err(partial_image_load(BlError::PrimaryAndCleanup {
                    primary: Box::new(primary),
                    cleanup: Box::new(snapshot_error),
                })),
            };
        }
    };

    let loaded_pointer = python_helpers::rna_pointer(loaded.bind(py));
    let (loaded_pointer, after) = match (loaded_pointer, after) {
        (Err(pointer_error), Err(snapshot_error)) => {
            return Err(partial_image_load(BlError::PrimaryAndCleanup {
                primary: Box::new(pointer_error),
                cleanup: Box::new(snapshot_error),
            }));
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
        return Err(partial_image_load(BlError::ValueError(format!(
            "image load removed pre-existing image identity {:?}",
            delta.removed
        ))));
    }
    if delta.added.len() > 1 {
        return Err(partial_image_load(BlError::ValueError(format!(
            "image load produced {} new image datablocks; ownership is ambiguous",
            delta.added.len()
        ))));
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
                return Err(partial_image_load(BlError::ValueError(format!(
                    "image load returned existing identity {pointer}, but added {:?}",
                    delta.added
                ))));
            }
            None
        }
        Ok(pointer) if delta.added == [pointer] => Some(loaded.clone_ref(py)),
        Ok(pointer) => {
            return Err(partial_image_load(BlError::ValueError(format!(
                "image load returned identity {pointer}, expected sole addition {:?}",
                delta.added
            ))));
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
            let error = BlError::ValueError(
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
        return Err(BlError::ValueError(format!(
            "shader image colorspace readback mismatch: expected \"Non-Color\", got {actual:?}"
        )));
    }
    Ok(())
}

fn bind_image_with_readback(node: &Bound<'_, PyAny>, image: &Bound<'_, PyAny>) -> Result<()> {
    let py = node.py();
    let expected = python_helpers::rna_pointer(image)?;
    node.setattr(intern!(py, "image"), image)?;
    let assigned = node.getattr(intern!(py, "image"))?;
    let actual = if assigned.is_none() {
        None
    } else {
        Some(python_helpers::rna_pointer(&assigned)?)
    };
    if actual != Some(expected) {
        return Err(BlError::ValueError(format!(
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
        let py = self.access.checked_python()?;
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
        // Refcount-only clone; this does not inspect Blender state.
        image.clone_ref(self.access.raw_python())
    }

    fn remove_image(&self, image: &Self::Image) -> Result<()> {
        let py = self.access.checked_python()?;
        let images = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "images"))?;
        remove_raw_image(&images, image.__pyo3_obj())
    }

    fn set_non_color(&self, image: &Self::Image) -> Result<()> {
        let py = self.access.checked_python()?;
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
        // Refcount-only clone; this does not inspect Blender state.
        node.clone_ref(self.access.raw_python())
    }

    fn remove_node(&self, node: &Self::Node) -> Result<()> {
        self.tree.remove_node(self.access, node)
    }

    fn bind_image(&self, node: &Self::Node, image: &Self::Image) -> Result<()> {
        let py = self.access.checked_python()?;
        bind_image_with_readback(node.bind(py), image.bind(py))
    }

    fn link(&self, from: &Self::Node, output: &str, to: &Self::Node, input: &str) -> Result<()> {
        self.tree.link(self.access, from, output, to, input)?;
        Ok(())
    }

    fn target(&self) -> Self::Node {
        // Refcount-only clone; this does not inspect Blender state.
        self.target.clone_ref(self.access.raw_python())
    }

    fn preflight_target_input(&self, input: &str) -> Result<()> {
        self.target.input(self.access, input).map(|_| ())
    }
}

/// Runs one Python dispatch that may change Blender's dependency graph, then invalidates every
/// outstanding evaluated-mesh reservation before the dispatch result is returned.
///
/// Invalidation happens on success and on error alike, because Blender may apply an assignment and
/// still report a failure. The caller therefore handles the result, including any readback, only
/// after stale evaluated temporaries can no longer be used. [`ShaderInputWrite`] routes every
/// shader-socket write and restoration through this helper, so no shader setter can skip it.
pub(crate) fn dispatch_and_invalidate<T, E>(
    dispatch: impl FnOnce() -> result::Result<T, E>,
) -> DispatchOutcome<T>
where
    BlError: From<E>,
{
    mesh_geometry::fenced_outcome(dispatch)
}

/// A shader socket whose unlinked default value can be assigned and read back.
pub(crate) trait ShaderSocketDefault {
    /// Rust representation of the socket's `default_value`.
    type Value: ShaderReadbackValue + Debug;

    fn read_default(&self, py: Python<'_>) -> PyResult<Self::Value>;
    fn write_default(&self, py: Python<'_>, value: &Self::Value) -> PyResult<()>;
}

impl ShaderSocketDefault for NodeSocketColor {
    type Value = [f64; 4];

    fn read_default(&self, py: Python<'_>) -> PyResult<Self::Value> {
        self.default_value(py)
    }

    fn write_default(&self, py: Python<'_>, value: &Self::Value) -> PyResult<()> {
        self.set_default_value(py, value)
    }
}

impl ShaderSocketDefault for NodeSocketFloatFactor {
    type Value = f64;

    fn read_default(&self, py: Python<'_>) -> PyResult<Self::Value> {
        self.default_value(py)
    }

    fn write_default(&self, py: Python<'_>, value: &Self::Value) -> PyResult<()> {
        self.set_default_value(py, *value)
    }
}

impl ShaderSocketDefault for NodeSocketFloat {
    type Value = f64;

    fn read_default(&self, py: Python<'_>) -> PyResult<Self::Value> {
        self.default_value(py)
    }

    fn write_default(&self, py: Python<'_>, value: &Self::Value) -> PyResult<()> {
        self.set_default_value(py, *value)
    }
}

/// One shader-input write with its exact inverse.
///
/// The inverse is registered before the write because Blender may apply a value and still report
/// an error. Such a failed write is therefore surfaced as
/// [`crate::error::BlError::PartialMutation`], while the inverse restores the value captured from
/// the exact returned RNA socket.
///
/// Both directions separate the Blender assignment dispatch from its readback postcondition. The
/// constructors run each dispatch through [`dispatch_and_invalidate`], so every attempted write or
/// restoration invalidates outstanding evaluated-mesh reservations before its result or readback is
/// handled; a setter cannot opt out by constructing its closures differently.
pub(crate) struct ShaderInputWrite<'scope> {
    apply: Box<dyn FnOnce() -> DispatchOutcome<()> + 'scope>,
    rollback: Box<dyn FnOnce() -> Result<()> + 'scope>,
}

impl<'scope> ShaderInputWrite<'scope> {
    /// Builds a write from its assignment dispatches and their readback postconditions.
    ///
    /// `write` and `restore` are the closures that call into Blender; `verify_write` and
    /// `verify_restore` run only after the matching dispatch returned successfully and the
    /// evaluated-mesh reservations were invalidated.
    pub(crate) fn new(
        write: impl FnOnce() -> Result<()> + 'scope,
        verify_write: impl FnOnce() -> Result<()> + 'scope,
        restore: impl FnOnce() -> Result<()> + 'scope,
        verify_restore: impl FnOnce() -> Result<()> + 'scope,
    ) -> Self {
        Self {
            apply: Box::new(move || {
                dispatch_and_invalidate(write)
                    .map_attempted(|result| result.and_then(|()| verify_write()))
            }),
            rollback: Box::new(move || {
                dispatch_and_invalidate(restore).into_result()?;
                verify_restore()
            }),
        }
    }

    /// Builds the assignment of `value` to `socket`'s default and the restoration of `previous`
    /// through the same exact RNA socket, each followed by a readback that must match.
    ///
    /// `operation` labels the write's readback diagnostics and `restore_operation` the
    /// restoration's; `name` is the socket name used in both.
    pub(crate) fn socket<S>(
        py: Python<'scope>,
        socket: &'scope S,
        operation: &'static str,
        restore_operation: &'static str,
        name: &'static str,
        value: S::Value,
        previous: S::Value,
    ) -> Self
    where
        S: ShaderSocketDefault,
        S::Value: Copy + 'scope,
    {
        Self::new(
            move || Ok(socket.write_default(py, &value)?),
            move || require_shader_readback(operation, name, &value, socket.read_default(py)?),
            move || Ok(socket.write_default(py, &previous)?),
            move || {
                require_shader_readback(
                    restore_operation,
                    name,
                    &previous,
                    socket.read_default(py)?,
                )
            },
        )
    }
}

/// Executes a bounded sequence of shader-input writes with exact value restoration on failure.
pub(crate) fn execute_shader_writes<'a>(
    operation: &'static str,
    writes: impl IntoIterator<Item = ShaderInputWrite<'a>>,
) -> Result<()> {
    transaction::run(operation, |runner| {
        for write in writes {
            let ShaderInputWrite { apply, rollback } = write;
            runner.non_restorable_dispatch_with_rollback(apply, rollback)?;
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
    T: ShaderReadbackValue + Debug,
{
    if T::matches(expected, &actual) {
        return Ok(());
    }
    Err(BlError::ValueError(format!(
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
        BlError::ValueError(format!(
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
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeSet;

    use crate::types::objects::mesh_geometry::EvaluatedMeshReservation;

    use super::*;
    use crate::utils::test_tracing;
    use std::{mem, thread};

    #[test]
    fn blocked_shader_write_discards_its_unneeded_inverse() {
        let rollback_calls = Cell::new(0);
        let calls = &rollback_calls;
        let write = ShaderInputWrite {
            apply: Box::new(|| {
                DispatchOutcome::Blocked(BlError::DependencyError(
                    "leading fence failed".to_owned(),
                ))
            }),
            rollback: Box::new(move || {
                calls.set(calls.get() + 1);
                Ok(())
            }),
        };

        let result = execute_shader_writes("blocked shader write", [write]);
        assert!(
            matches!(
                result,
                Err(BlError::DependencyError(message)) if message == "leading fence failed"
            ),
            "blocked shader write must preserve the fence error"
        );
        assert_eq!(rollback_calls.get(), 0);
    }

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
            other @ (BlError::BuilderUninitializedFieldError(_)
            | BlError::DependencyError(_)
            | BlError::IoError(_)
            | BlError::PyError(_)
            | BlError::TypeError(_)
            | BlError::ResourceClosed { .. }
            | BlError::WrongOwner { .. }
            | BlError::StaleDocument { .. }
            | BlError::PrimaryAndValidation { .. }
            | BlError::PartialMutation { .. }
            | BlError::OperatorOutcome(_)
            | BlError::OperatorAdapter(_)
            | BlError::ValueError(_)) => output.push(other.to_string()),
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
        assert!(
            messages[0].contains("step 6 failed"),
            "failed step must be reported"
        );
        assert!(
            messages[1].contains("rollback node normal failed"),
            "normal node rollback failure must be reported"
        );
        assert!(
            messages[2].contains("rollback node image failed"),
            "image node rollback failure must be reported"
        );
        assert!(
            messages[3].contains("rollback image failed"),
            "image rollback failure must be reported"
        );
    }

    #[test]
    fn texture_plan_success_keeps_resources_without_rollback() {
        let backend = RecordingBackend::default();
        execute_texture_plan(&backend, "texture.png", TexturePlan::Normal)
            .expect("a valid normal texture plan should succeed");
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
        assert!(
            state.nodes.is_empty(),
            "failed binding must roll back its node"
        );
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
            assert!(
                matches!(error, BlError::PartialMutation { .. }),
                "borrowed graph failure must report partial mutation"
            );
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
            matches!(error, BlError::ValueError(message) if message == "target input is unavailable"),
            "missing target input must fail during preflight"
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
        assert!(
            matches!(
                error,
                BlError::PartialMutation {
                    operation: "install shader texture",
                    completed_steps: 1,
                    source,
                } if matches!(&*source, BlError::ValueError(message)
                    if message == "cannot assign Non-Color to a pre-existing image datablock")
            ),
            "pre-existing data image must be rejected after load"
        );
        let state = backend.state.borrow();
        assert_eq!(
            state.attempt, 1,
            "no colorspace or graph write followed the load"
        );
        assert_eq!(state.images, BTreeSet::from(["texture.png".to_owned()]));
        assert!(
            state.nodes.is_empty(),
            "rejected data map must not create nodes"
        );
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

        let _python = test_tracing::python_test_lock();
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
                ), "{mode} load failure must be reported as partial mutation");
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
            ), "shared image extraction failure must be partial mutation");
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
            ), "ambiguous image load must be partial mutation");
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
            ), "ambiguous pointer ownership must be partial mutation");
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
            ), "image cleanup failure must be reported with both errors");
            assert_eq!(images.getattr(intern!(py, "items"))?.len()?, 2);

            let images = make_images.call1(("snapshot_error",))?;
            let result: Result<LoadedImage<()>> =
                load_image_with_ownership(&images, "texture.png", |_| Ok(()));
            assert!(matches!(
                &result,
                Err(BlError::PartialMutation { operation, .. })
                    if *operation == "load shader image"
            ), "unavailable post-load snapshot must be partial mutation");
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
            ), "unexpected image addition must be retained and reported");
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
            ), "unowned returned image must be retained and reported");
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
            ), "removed pre-existing image must be reported");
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
            ), "stray image cleanup failure must be reported");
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
                ), "{mode} cleanup failure must retain the primary load error");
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

        let _python = test_tracing::python_test_lock();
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
            assert!(
                matches!(
                    error,
                    BlError::ValueError(message)
                        if message.contains("shader image colorspace readback mismatch")
                ),
                "colorspace setter failure must be reported"
            );
            let image = make_image.call1(("error",))?;
            assert!(
                matches!(set_image_non_color(&image), Err(BlError::PyError(_))),
                "colorspace assignment error must propagate"
            );

            let image = make_image.call1(("ok",))?;
            let node = make_node.call1(("ok",))?;
            bind_image_with_readback(&node, &image)?;
            let node = make_node.call1(("mismatch",))?;
            let error =
                bind_image_with_readback(&node, &image).expect_err("silent image binding no-op");
            assert!(
                matches!(
                    error,
                    BlError::ValueError(message)
                        if message.contains("shader image binding readback mismatch")
                ),
                "image binding mismatch must be reported"
            );
            let node = make_node.call1(("error",))?;
            assert!(
                matches!(
                    bind_image_with_readback(&node, &image),
                    Err(BlError::PyError(_))
                ),
                "image binding error must propagate"
            );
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

    /// Python source for fake `bpy.types` socket classes. Generated socket wrappers extract these
    /// plain Python objects, and `make_sockets` returns (Color, Metallic, Roughness, Strength)
    /// sockets that share one failure controller.
    const FAKE_SHADER_SOCKETS: &str = r"import sys, types
class Controller:
    def __init__(self, fail_at, fail_restore, clamp, silent_restore):
        self.calls = 0
        self.fail_at = fail_at
        self.fail_restore = fail_restore
        self.clamp = clamp
        self.silent_restore = silent_restore
        self.probe = None
    def observe(self):
        if self.probe is not None:
            self.probe()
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
        self.controller.observe()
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
        self.controller.observe()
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
def make_sockets(fail_at, *, fail_restore=False, clamp=False, silent_restore=False):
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
";

    /// Restores the `bpy` entries of `sys.modules` captured before the fake socket module was
    /// installed. Restoration runs at most once: explicitly on the normal path, where its error is
    /// returned, or from [`Drop`] after an early error return or a panicking test, where a failure
    /// is discarded so unwinding never panics again.
    struct RestoreBpyModules<'py> {
        modules: Bound<'py, PyDict>,
        previous: [(&'static str, Option<Bound<'py, PyAny>>); 2],
        attempted: bool,
    }

    impl<'py> RestoreBpyModules<'py> {
        fn capture(modules: &Bound<'py, PyDict>) -> PyResult<Self> {
            Ok(Self {
                modules: modules.clone(),
                previous: [
                    ("bpy", modules.get_item("bpy")?),
                    ("bpy.types", modules.get_item("bpy.types")?),
                ],
                attempted: false,
            })
        }

        fn restore(&mut self) -> PyResult<()> {
            if mem::replace(&mut self.attempted, true) {
                return Ok(());
            }
            for (name, previous) in &self.previous {
                match previous {
                    Some(previous) => self.modules.set_item(name, previous)?,
                    None if self.modules.contains(name)? => self.modules.del_item(name)?,
                    None => {}
                }
            }
            Ok(())
        }
    }

    impl Drop for RestoreBpyModules<'_> {
        fn drop(&mut self) {
            // The primary error or panic is already propagating on this path.
            let _ = self.restore();
        }
    }

    fn make_sockets_with_options<'py>(
        py: Python<'py>,
        make_sockets: &Bound<'py, PyAny>,
        fail_at: usize,
        options: &[(&str, bool)],
    ) -> PyResult<Bound<'py, PyAny>> {
        let kwargs = PyDict::new(py);
        for &(name, value) in options {
            kwargs.set_item(name, value)?;
        }
        make_sockets.call((fail_at,), Some(&kwargs))
    }

    /// Runs `test` with the fake socket module installed, then restores the previous modules,
    /// including when `test` panics.
    fn with_fake_shader_sockets(
        test: impl for<'py> FnOnce(Python<'py>, &Bound<'py, PyAny>) -> Result<()>,
    ) {
        let _python = test_tracing::python_test_lock();
        with_fake_shader_sockets_locked(test);
    }

    /// Runs the fixture while the caller holds `python_test_lock`.
    ///
    /// The lock-free worker path is used only when the parent test owns the guard across the
    /// worker join and module-restoration checks.
    fn with_fake_shader_sockets_locked(
        test: impl for<'py> FnOnce(Python<'py>, &Bound<'py, PyAny>) -> Result<()>,
    ) {
        use std::ffi::CString;

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let sys = py.import("sys")?;
            let modules_object = sys.getattr("modules")?;
            let modules = modules_object
                .cast::<PyDict>()
                .map_err(|_| BlError::TypeError("sys.modules was not a dict".to_owned()))?;
            let mut restore = RestoreBpyModules::capture(modules)?;
            let globals = PyDict::new(py);
            let code =
                CString::new(FAKE_SHADER_SOCKETS).expect("fake socket source has no interior NUL");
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

            let result = test(py, &make_sockets);
            restore.restore()?;
            result
        })
        .expect("fake Python socket transaction test must initialize Python");
    }

    /// Identities of the `bpy` entries in `sys.modules` while the caller holds the test lock.
    fn bpy_module_identities_locked() -> [Option<usize>; 2] {
        Python::initialize();
        Python::attach(|py| {
            let modules = py
                .import("sys")
                .and_then(|sys| sys.getattr("modules"))
                .expect("sys.modules");
            ["bpy", "bpy.types"].map(|name| {
                modules
                    .get_item(name)
                    .ok()
                    .map(|module| module.as_ptr() as usize)
            })
        })
    }

    #[test]
    fn fake_socket_fixture_restores_modules_when_its_test_panics() {
        let python_guard = test_tracing::python_test_lock();
        let before = bpy_module_identities_locked();
        let worker = thread::spawn(|| {
            with_fake_shader_sockets_locked(|_py, _make_sockets| {
                panic!("injected fixture test panic")
            });
        });
        let panic = worker
            .join()
            .expect_err("the fixture worker must propagate the injected panic");
        let panic_message = panic
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| panic.downcast_ref::<String>().map(String::as_str));
        assert_eq!(
            panic_message,
            Some("injected fixture test panic"),
            "the fixture worker must propagate the expected panic payload"
        );
        assert_eq!(
            bpy_module_identities_locked(),
            before,
            "a panicking fixture test must not leak the fake bpy modules"
        );
        drop(python_guard);
        let _reacquired = test_tracing::python_test_lock();
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one scenario drives every material and world failure case through the fake sockets"
    )]
    #[allow(
        clippy::float_cmp,
        reason = "fake sockets return stored values unchanged, so exact equality proves restore"
    )]
    fn fake_python_socket_setters_restore_each_material_and_world_failure() {
        with_fake_shader_sockets(|py, make_sockets| {
            let material_color = [0.9, 0.8, 0.7, 1.0];
            for fail_at in 0_usize..3 {
                let sockets = make_sockets.call1((fail_at,))?;
                let color: NodeSocketColor = sockets.get_item(0)?.extract()?;
                let metallic: NodeSocketFloatFactor = sockets.get_item(1)?.extract()?;
                let roughness: NodeSocketFloatFactor = sockets.get_item(2)?.extract()?;
                let color_previous = color.default_value(py)?;
                let metallic_previous = metallic.default_value(py)?;
                let roughness_previous = roughness.default_value(py)?;

                let result = execute_shader_writes(
                    "set material PBR",
                    [
                        ShaderInputWrite::socket(
                            py,
                            &color,
                            "set material PBR",
                            "restore material PBR",
                            "Base Color",
                            material_color,
                            color_previous,
                        ),
                        ShaderInputWrite::socket(
                            py,
                            &metallic,
                            "set material PBR",
                            "restore material PBR",
                            "Metallic",
                            0.6,
                            metallic_previous,
                        ),
                        ShaderInputWrite::socket(
                            py,
                            &roughness,
                            "set material PBR",
                            "restore material PBR",
                            "Roughness",
                            0.7,
                            roughness_previous,
                        ),
                    ],
                );
                assert!(
                    matches!(
                        result,
                        Err(BlError::PartialMutation {
                            operation: "set material PBR",
                            completed_steps,
                            ..
                        }) if completed_steps == fail_at
                    ),
                    "PBR write failure must report completed mutations"
                );
                assert_eq!(color.default_value(py)?, color_previous);
                assert_eq!(metallic.default_value(py)?, metallic_previous);
                assert_eq!(roughness.default_value(py)?, roughness_previous);
            }

            for fail_at in 0_usize..2 {
                let sockets = make_sockets.call1((fail_at,))?;
                let color: NodeSocketColor = sockets.get_item(0)?.extract()?;
                let strength: NodeSocketFloat = sockets.get_item(3)?.extract()?;
                let color_previous = color.default_value(py)?;
                let strength_previous = strength.default_value(py)?;

                let result = execute_shader_writes(
                    "set world background",
                    [
                        ShaderInputWrite::socket(
                            py,
                            &color,
                            "set world background",
                            "restore world background",
                            "Color",
                            [0.8, 0.7, 0.6, 1.0],
                            color_previous,
                        ),
                        ShaderInputWrite::socket(
                            py,
                            &strength,
                            "set world background",
                            "restore world background",
                            "Strength",
                            2.0,
                            strength_previous,
                        ),
                    ],
                );
                assert!(
                    matches!(
                        result,
                        Err(BlError::PartialMutation {
                            operation: "set world background",
                            completed_steps,
                            ..
                        }) if completed_steps == fail_at
                    ),
                    "world background failure must report completed mutations"
                );
                assert_eq!(color.default_value(py)?, color_previous);
                assert_eq!(strength.default_value(py)?, strength_previous);
            }

            let sockets = make_sockets_with_options(py, make_sockets, 99, &[("clamp", true)])?;
            let metallic: NodeSocketFloatFactor = sockets.get_item(1)?.extract()?;
            let previous = metallic.default_value(py)?;
            let error = execute_shader_writes(
                "set material PBR",
                [ShaderInputWrite::socket(
                    py,
                    &metallic,
                    "set material PBR",
                    "restore material PBR",
                    "Metallic",
                    2.0,
                    previous,
                )],
            )
            .expect_err("a silently clamped descriptor must be rejected");
            assert!(
                matches!(
                    error,
                    BlError::PartialMutation {
                        operation: "set material PBR",
                        completed_steps: 0,
                        ..
                    }
                ),
                "clamped metallic write must be rejected as partial mutation"
            );
            assert_eq!(metallic.default_value(py)?, previous);

            let sockets =
                make_sockets_with_options(py, make_sockets, 99, &[("fail_restore", true)])?;
            let color: NodeSocketColor = sockets.get_item(0)?.extract()?;
            let previous = color.default_value(py)?;
            let error = execute_shader_writes(
                "set material PBR",
                [ShaderInputWrite::new(
                    || Ok(color.set_default_value(py, &[0.6, 0.5, 0.4, 1.0])?),
                    || Err(BlError::ValueError("primary socket failure".to_owned())),
                    || Ok(color.set_default_value(py, &previous)?),
                    || {
                        require_shader_readback(
                            "restore material PBR",
                            "Base Color",
                            &previous,
                            color.default_value(py)?,
                        )
                    },
                )],
            )
            .expect_err("primary socket failure must be reported");
            let mut messages = Vec::new();
            diagnostics(&error, &mut messages);
            assert_eq!(messages.len(), 2);
            assert!(
                messages[0].contains("primary socket failure"),
                "primary socket error must be first"
            );
            assert!(
                messages[1].contains("restore setter failed"),
                "restore setter error must be second"
            );
            assert!(
                matches!(
                    error,
                    BlError::PrimaryAndCleanup { primary, cleanup }
                        if matches!(*primary, BlError::PartialMutation {
                            operation: "set material PBR",
                            completed_steps: 0,
                            ..
                        })
                        && matches!(*cleanup, BlError::PyError(_))
                ),
                "socket write and restore failures must both be preserved"
            );

            let sockets =
                make_sockets_with_options(py, make_sockets, 99, &[("silent_restore", true)])?;
            let color: NodeSocketColor = sockets.get_item(0)?.extract()?;
            let previous = color.default_value(py)?;
            let error = execute_shader_writes(
                "set material PBR",
                [ShaderInputWrite::new(
                    || Ok(color.set_default_value(py, &[0.6, 0.5, 0.4, 1.0])?),
                    || Err(BlError::ValueError("primary socket failure".to_owned())),
                    || Ok(color.set_default_value(py, &previous)?),
                    || {
                        require_shader_readback(
                            "restore material PBR",
                            "Base Color",
                            &previous,
                            color.default_value(py)?,
                        )
                    },
                )],
            )
            .expect_err("a silent rollback no-op must be rejected");
            assert!(
                matches!(
                    error,
                    BlError::PrimaryAndCleanup { primary, cleanup }
                        if matches!(*primary, BlError::PartialMutation {
                            operation: "set material PBR",
                            completed_steps: 0,
                            ..
                        })
                        && matches!(&*cleanup, BlError::ValueError(message)
                            if message.contains("restore material PBR Base Color readback mismatch"))
                ),
                "silent socket restore must report both failures"
            );
            Ok(())
        });
    }

    /// Reserves a fresh evaluated-mesh slot, distinct per `slot`, and proves it starts outstanding.
    fn outstanding_reservation(slot: usize) -> EvaluatedMeshReservation {
        let reservation = EvaluatedMeshReservation::reserve(
            0x5e16_0000_0000_0001,
            0x5e16,
            usize::MAX - 0x5e16_0000 - slot,
        )
        .expect("fresh evaluated-mesh reservation");
        assert!(
            reservation
                .is_active()
                .expect("fresh reservation health check must succeed"),
            "reservation {slot} must start outstanding"
        );
        reservation
    }

    /// A socket setter is a Python callback (`update=` in Blender), so it must already observe
    /// every outstanding reservation as stale while the write runs, not only afterwards.
    #[test]
    fn shader_socket_setter_callbacks_observe_invalidated_reservations() {
        use pyo3::types::PyCFunction;
        use std::sync::{Arc, Mutex};

        with_fake_shader_sockets(|py, make_sockets| {
            let sockets = make_sockets.call1((99_usize,))?;
            let color_socket = sockets.get_item(0)?;
            let color: NodeSocketColor = color_socket.extract()?;
            let reservation = Arc::new(outstanding_reservation(7));
            let observed = Arc::new(Mutex::new(Vec::new()));
            let probe = {
                let reservation = Arc::clone(&reservation);
                let observed = Arc::clone(&observed);
                PyCFunction::new_closure(py, None, None, move |_args, _kwargs| {
                    observed
                        .lock()
                        .expect("probe record lock")
                        .push(reservation.is_active());
                })?
            };
            color_socket
                .getattr("controller")?
                .setattr("probe", probe)?;

            let previous = color.default_value(py)?;
            execute_shader_writes(
                "set material base color",
                [ShaderInputWrite::socket(
                    py,
                    &color,
                    "set material base color",
                    "restore material base color",
                    "Base Color",
                    [0.9, 0.8, 0.7, 1.0],
                    previous,
                )],
            )?;
            let observed = observed.lock().expect("probe record lock");
            assert_eq!(observed.len(), 1, "the setter callback must run once");
            assert!(
                !*observed[0]
                    .as_ref()
                    .expect("reservation state must be readable inside the callback"),
                "the setter callback must observe the reservation as invalidated"
            );
            assert!(
                !reservation
                    .is_active()
                    .expect("reservation state must be readable after the setter"),
                "reservation must be invalidated after the setter"
            );
            Ok(())
        });
    }

    /// Builds `set_pbr`'s three socket writes against the fake Principled BSDF sockets.
    fn fake_pbr_writes<'a>(
        py: Python<'a>,
        color: &'a NodeSocketColor,
        metallic: &'a NodeSocketFloatFactor,
        roughness: &'a NodeSocketFloatFactor,
        request: ([f64; 4], f64, f64),
    ) -> Result<[ShaderInputWrite<'a>; 3]> {
        Ok([
            ShaderInputWrite::socket(
                py,
                color,
                "set material PBR",
                "restore material PBR",
                "Base Color",
                request.0,
                color.default_value(py)?,
            ),
            ShaderInputWrite::socket(
                py,
                metallic,
                "set material PBR",
                "restore material PBR",
                "Metallic",
                request.1,
                metallic.default_value(py)?,
            ),
            ShaderInputWrite::socket(
                py,
                roughness,
                "set material PBR",
                "restore material PBR",
                "Roughness",
                request.2,
                roughness.default_value(py)?,
            ),
        ])
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "each write, failure and restoration path is observed against its own reservation"
    )]
    #[allow(
        clippy::float_cmp,
        reason = "fake sockets return stored values unchanged, so exact equality proves restore"
    )]
    fn shader_socket_writes_and_restorations_invalidate_evaluated_reservations() {
        with_fake_shader_sockets(|py, make_sockets| {
            let pbr_request = ([0.9, 0.8, 0.7, 1.0], 0.6, 0.7);

            // Successful set_pbr: reading previous values and building the writes are preflight
            // and keep the reservation; the committed writes invalidate it.
            let sockets = make_sockets.call1((99_usize,))?;
            let color: NodeSocketColor = sockets.get_item(0)?.extract()?;
            let metallic: NodeSocketFloatFactor = sockets.get_item(1)?.extract()?;
            let roughness: NodeSocketFloatFactor = sockets.get_item(2)?.extract()?;
            let success = outstanding_reservation(0);
            let writes = fake_pbr_writes(py, &color, &metallic, &roughness, pbr_request)?;
            assert!(
                success
                    .is_active()
                    .expect("preflight reservation health check must succeed"),
                "write construction must not invalidate"
            );
            execute_shader_writes("set material PBR", writes)?;
            assert!(
                !success
                    .is_active()
                    .expect("successful write reservation health check must succeed"),
                "a successful set_pbr must invalidate an outstanding reservation"
            );

            // A failing later write and the restorations of every earlier socket.
            let sockets = make_sockets.call1((2_usize,))?;
            let color: NodeSocketColor = sockets.get_item(0)?.extract()?;
            let metallic: NodeSocketFloatFactor = sockets.get_item(1)?.extract()?;
            let roughness: NodeSocketFloatFactor = sockets.get_item(2)?.extract()?;
            let previous = (
                color.default_value(py)?,
                metallic.default_value(py)?,
                roughness.default_value(py)?,
            );
            let failure = outstanding_reservation(1);
            let error = execute_shader_writes(
                "set material PBR",
                fake_pbr_writes(py, &color, &metallic, &roughness, pbr_request)?,
            )
            .expect_err("the injected Roughness setter failure must fail");
            assert!(
                matches!(
                    error,
                    BlError::PartialMutation {
                        operation: "set material PBR",
                        completed_steps: 2,
                        ..
                    }
                ),
                "failed PBR write must report completed mutations"
            );
            assert_eq!(
                (
                    color.default_value(py)?,
                    metallic.default_value(py)?,
                    roughness.default_value(py)?,
                ),
                previous
            );
            assert!(
                !failure
                    .is_active()
                    .expect("failed set_pbr reservation health check must succeed"),
                "a failing set_pbr must invalidate an outstanding reservation"
            );

            // Each direction of each set_pbr write in isolation: a failing write dispatch, its
            // successful restoration, a write rejected by readback, a failing restoration and a
            // restoration rejected by readback each invalidate on their own.
            for (index, slot) in [(0_usize, 10_usize), (1, 20), (2, 30)] {
                let sockets = make_sockets.call1((0_usize,))?;
                let color: NodeSocketColor = sockets.get_item(0)?.extract()?;
                let metallic: NodeSocketFloatFactor = sockets.get_item(1)?.extract()?;
                let roughness: NodeSocketFloatFactor = sockets.get_item(2)?.extract()?;
                let writes = fake_pbr_writes(py, &color, &metallic, &roughness, pbr_request)?;
                let ShaderInputWrite { apply, rollback } =
                    writes.into_iter().nth(index).expect("three PBR writes");
                let failed_write = outstanding_reservation(slot);
                assert!(
                    matches!(
                        apply(),
                        DispatchOutcome::Attempted(Err(BlError::PyError(_)))
                    ),
                    "failed socket dispatch must be observed"
                );
                assert!(
                    !failed_write
                        .is_active()
                        .expect("failed write reservation health check must succeed"),
                    "failed write {index} must invalidate before its error is handled"
                );
                let restoration = outstanding_reservation(slot + 1);
                rollback().expect("restoration after a failed write");
                assert!(
                    !restoration
                        .is_active()
                        .expect("restoration reservation health check must succeed"),
                    "restoration {index} must invalidate"
                );
            }

            let sockets = make_sockets_with_options(py, make_sockets, 99, &[("clamp", true)])?;
            let metallic: NodeSocketFloatFactor = sockets.get_item(1)?.extract()?;
            let previous = metallic.default_value(py)?;
            let ShaderInputWrite { apply, rollback } = ShaderInputWrite::socket(
                py,
                &metallic,
                "set material PBR",
                "restore material PBR",
                "Metallic",
                2.0,
                previous,
            );
            let clamped = outstanding_reservation(40);
            assert!(
                matches!(
                    apply(),
                    DispatchOutcome::Attempted(Err(
                        BlError::ValueError(message)
                    ))
                        if message.contains("set material PBR Metallic readback mismatch")
                ),
                "clamped socket write must be rejected"
            );
            assert!(
                !clamped
                    .is_active()
                    .expect("clamped write reservation health check must succeed"),
                "a write rejected by readback must still invalidate"
            );
            let restoration = outstanding_reservation(41);
            rollback().expect("restoration after a clamped write");
            assert_eq!(metallic.default_value(py)?, previous);
            assert!(
                !restoration
                    .is_active()
                    .expect("clamped write restoration health check must succeed"),
                "restoration must invalidate"
            );

            let sockets =
                make_sockets_with_options(py, make_sockets, 99, &[("fail_restore", true)])?;
            let roughness: NodeSocketFloatFactor = sockets.get_item(2)?.extract()?;
            let previous = roughness.default_value(py)?;
            let ShaderInputWrite { apply, rollback } = ShaderInputWrite::socket(
                py,
                &roughness,
                "set material PBR",
                "restore material PBR",
                "Roughness",
                0.7,
                previous,
            );
            apply().into_result()?;
            let failed_restore = outstanding_reservation(50);
            assert!(
                matches!(rollback(), Err(BlError::PyError(_))),
                "restore setter error must propagate"
            );
            assert!(
                !failed_restore
                    .is_active()
                    .expect("failed restoration reservation health check must succeed"),
                "a failing restoration must still invalidate"
            );

            let sockets =
                make_sockets_with_options(py, make_sockets, 99, &[("silent_restore", true)])?;
            let color: NodeSocketColor = sockets.get_item(0)?.extract()?;
            let previous = color.default_value(py)?;
            let ShaderInputWrite { apply, rollback } = ShaderInputWrite::socket(
                py,
                &color,
                "set material PBR",
                "restore material PBR",
                "Base Color",
                [0.6, 0.5, 0.4, 1.0],
                previous,
            );
            apply().into_result()?;
            let silent_restore = outstanding_reservation(60);
            assert!(
                matches!(
                    rollback(),
                    Err(BlError::ValueError(message))
                        if message.contains("restore material PBR Base Color readback mismatch")
                ),
                "silent restore must be rejected by readback"
            );
            assert!(
                !silent_restore
                    .is_active()
                    .expect("silent restoration reservation health check must succeed"),
                "a restoration rejected by readback must still invalidate"
            );

            // Invalidation precedes each readback postcondition in both directions: each verify
            // closure observes its own reservation, taken just before its dispatch, as invalid.
            let sockets = make_sockets.call1((99_usize,))?;
            let color: NodeSocketColor = sockets.get_item(0)?.extract()?;
            let previous = color.default_value(py)?;
            let held = RefCell::new(None::<EvaluatedMeshReservation>);
            let observed = RefCell::new(Vec::new());
            let observe = || {
                let invalidated = held.borrow().as_ref().is_some_and(|reservation| {
                    !reservation
                        .is_active()
                        .expect("observed reservation health check must succeed")
                });
                observed.borrow_mut().push(invalidated);
                Ok(())
            };
            let ShaderInputWrite { apply, rollback } = ShaderInputWrite::new(
                || Ok(color.set_default_value(py, &[0.6, 0.5, 0.4, 1.0])?),
                observe,
                || Ok(color.set_default_value(py, &previous)?),
                observe,
            );
            held.replace(Some(outstanding_reservation(70)));
            apply().into_result()?;
            held.replace(Some(outstanding_reservation(71)));
            rollback()?;
            assert_eq!(*observed.borrow(), [true, true]);
            Ok(())
        });
    }
}
