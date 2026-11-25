//! Ergonomics for the generated [`ViewLayer`] newtype.
use crate::bpy;
use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::utils::{python_helpers, transaction};
use blr_sys::bpy::types::{ViewLayer, Window};
use blr_sys::{PyCollection, PyObjectBase, PyTypeMarker};
use pyo3::types::{PyAnyMethods, PyDict};
use pyo3::{Python, intern};

// Re-exported so callers get the generated RNA accessors (objects, name, ...) in scope.
pub use blr_sys::bpy::types::ViewLayerMethods;

/// Blender view-layer pass flags set together by [`ViewLayerExt::set_observation_passes`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ViewLayerPasses {
    /// Enable the depth pass (`use_pass_z`).
    pub depth: bool,
    /// Enable the surface normal pass (`use_pass_normal`).
    pub normal: bool,
    /// Enable the object index pass (`use_pass_object_index`).
    pub object_index: bool,
}

fn combine_cleanup_errors(errors: Vec<BlError>) -> Option<BlError> {
    errors
        .into_iter()
        .reduce(|primary, cleanup| BlError::PrimaryAndCleanup {
            primary: Box::new(primary),
            cleanup: Box::new(cleanup),
        })
}

fn view_layer_pointers(py: Python<'_>, layers: &PyCollection<ViewLayer>) -> Result<Vec<usize>> {
    layers
        .iter(py)?
        .into_iter()
        .map(|layer| python_helpers::rna_pointer(layer.bind(py).as_any()))
        .collect()
}

/// Returns the members of `layers` whose RNA pointer is absent from `previous_pointers`, in
/// collection order, with the error that stopped the scan, if any. Layers identified before a
/// failed pointer read are still returned so the caller can remove them; a failed scan never
/// counts as a complete delta.
fn new_view_layers(
    py: Python<'_>,
    layers: &PyCollection<ViewLayer>,
    previous_pointers: &[usize],
) -> (Vec<ViewLayer>, Result<()>) {
    let mut added = Vec::new();
    let candidates = match layers.iter(py) {
        Ok(candidates) => candidates,
        Err(error) => return (added, Err(error.into())),
    };
    for candidate in candidates {
        match python_helpers::rna_pointer(candidate.bind(py).as_any()) {
            Ok(pointer) if !previous_pointers.contains(&pointer) => added.push(candidate),
            Ok(_) => {}
            Err(error) => return (added, Err(error)),
        }
    }
    (added, Ok(()))
}

fn sole_new_view_layer(py: Python<'_>, added: &[ViewLayer]) -> Result<ViewLayer> {
    match added {
        [created] => Ok(created.clone_ref(py)),
        [] => Err(BlError::ValueError(
            "view_layer_add did not increase the scene view-layer collection".to_owned(),
        )),
        _ => Err(BlError::ValueError(format!(
            "view_layer_add created {} new view layers, expected one",
            added.len()
        ))),
    }
}

fn validate_view_layer_order(expected: &[usize], actual: &[usize]) -> Result<()> {
    if expected == actual {
        Ok(())
    } else {
        Err(BlError::ValueError(format!(
            "view-layer rollback changed collection identity/order: expected {expected:?}, got {actual:?}"
        )))
    }
}

fn restore_view_layer(
    py: Python<'_>,
    window: &Window,
    previous: &ViewLayer,
    layers: &PyCollection<ViewLayer>,
    previous_pointers: &[usize],
) -> Result<()> {
    use blr_sys::bpy::types::WindowMethods;

    let mut errors = Vec::new();
    if let Err(error) = window.set_view_layer(py, previous) {
        errors.push(error.into());
    }
    let expected_pointer = match python_helpers::rna_pointer(previous.bind(py).as_any()) {
        Ok(pointer) => Some(pointer),
        Err(error) => {
            errors.push(error);
            None
        }
    };
    match bpy::context::view_layer(py) {
        Ok(Some(current)) => match python_helpers::rna_pointer(current.bind(py).as_any()) {
            Ok(current_pointer) if Some(current_pointer) != expected_pointer => {
                errors.push(BlError::ValueError(format!(
                    "view-layer rollback restored identity {current_pointer}, expected {expected_pointer:?}"
                )));
            }
            Ok(_) => {}
            Err(error) => errors.push(error),
        },
        Ok(None) => errors.push(BlError::ValueError(
            "view-layer rollback left no active view layer".to_owned(),
        )),
        Err(error) => errors.push(error),
    }
    match layers.len(py) {
        Ok(actual_count) if actual_count != previous_pointers.len() => {
            errors.push(BlError::ValueError(format!(
                "view-layer rollback restored {actual_count} layer(s), expected {}",
                previous_pointers.len()
            )));
        }
        Ok(_) => {}
        Err(error) => errors.push(error.into()),
    }
    match view_layer_pointers(py, layers) {
        Ok(actual) => {
            if let Err(error) = validate_view_layer_order(previous_pointers, &actual) {
                errors.push(error);
            }
        }
        Err(error) => errors.push(error),
    }
    match combine_cleanup_errors(errors) {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// One of the three view-layer passes that render observation toggles, in array order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ObservationPass {
    Depth,
    Normal,
    ObjectIndex,
}

impl ObservationPass {
    const ALL: [Self; 3] = [Self::Depth, Self::Normal, Self::ObjectIndex];

    fn set(self, layer: &ViewLayer, py: Python<'_>, value: bool) -> Result<()> {
        match self {
            Self::Depth => Ok(layer.set_use_pass_z(py, value)?),
            Self::Normal => Ok(layer.set_use_pass_normal(py, value)?),
            Self::ObjectIndex => Ok(layer.set_use_pass_object_index(py, value)?),
        }
    }
}

fn restore_observation_passes<Apply, Readback>(
    values: [bool; 3],
    mut apply: Apply,
    readback: Readback,
) -> Result<()>
where
    Apply: FnMut(ObservationPass, bool) -> Result<()>,
    Readback: FnOnce([bool; 3]) -> Result<()>,
{
    let mut errors = Vec::new();
    for (pass, value) in ObservationPass::ALL.into_iter().zip(values) {
        if let Err(error) = apply(pass, value) {
            errors.push(error);
        }
    }
    if let Err(error) = readback(values) {
        errors.push(error);
    }
    match combine_cleanup_errors(errors) {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn validate_observation_passes(
    layer: &ViewLayer,
    py: Python<'_>,
    expected: [bool; 3],
) -> Result<()> {
    let actual = [
        layer.use_pass_z(py)?,
        layer.use_pass_normal(py)?,
        layer.use_pass_object_index(py)?,
    ];
    if actual == expected {
        Ok(())
    } else {
        Err(BlError::ValueError(format!(
            "view-layer observation pass readback mismatch: expected {expected:?}, got {actual:?}"
        )))
    }
}

fn run_observation_passes<'a, Apply, Restore, Readback>(
    previous: [bool; 3],
    desired: [bool; 3],
    mut apply: Apply,
    restore: Restore,
    readback: Readback,
) -> Result<()>
where
    Apply: FnMut(ObservationPass, bool) -> Result<()> + 'a,
    Restore: FnOnce([bool; 3]) -> Result<()> + 'a,
    Readback: FnOnce([bool; 3]) -> Result<()> + 'a,
{
    transaction::run("set view-layer observation passes", |runner| {
        runner.register_rollback(move || restore(previous));
        for (pass, value) in ObservationPass::ALL.into_iter().zip(desired) {
            runner.non_restorable_step(|| apply(pass, value))?;
        }
        runner.non_restorable_step(|| readback(desired))?;
        Ok(())
    })
}

/// Ergonomic extension methods for [`ViewLayer`].
pub trait ViewLayerExt: Sized {
    /// Adds a new (empty-of-overrides) view layer to the active scene and returns it.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before the operator if the context has no scene, active view
    /// layer, or active window, and propagates Python errors from reading the scene's view layers.
    /// If `bpy.ops.scene.view_layer_add(type='NEW')` fails, does not create exactly one new layer,
    /// or does not leave it active, the error is [`BlError::PartialMutation`] after removal of
    /// every new layer and restoration of the previous active layer are attempted; a cleanup
    /// failure, including a layer count or order that cannot be verified as restored, is paired
    /// with it.
    fn try_new(access: SessionAccess<'_, '_>) -> Result<Self>;
    /// Adds a new view layer copied from the active one.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before the operator if the context has no scene, active view
    /// layer, or active window, and propagates Python errors from reading the scene's view layers.
    /// If `bpy.ops.scene.view_layer_add(type='COPY')` fails, does not create exactly one new layer,
    /// or does not leave it active, the error is [`BlError::PartialMutation`] after removal of
    /// every new layer and restoration of the previous active layer are attempted; a cleanup
    /// failure, including a layer count or order that cannot be verified as restored, is paired
    /// with it.
    fn try_new_copy(access: SessionAccess<'_, '_>) -> Result<ViewLayer>;
    /// Adds a new, empty view layer.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before the operator if the context has no scene, active view
    /// layer, or active window, and propagates Python errors from reading the scene's view layers.
    /// If `bpy.ops.scene.view_layer_add(type='EMPTY')` fails, does not create exactly one new
    /// layer, or does not leave it active, the error is [`BlError::PartialMutation`] after removal
    /// of every new layer and restoration of the previous active layer are attempted; a cleanup
    /// failure, including a layer count or order that cannot be verified as restored, is paired
    /// with it.
    fn try_new_empty(access: SessionAccess<'_, '_>) -> Result<ViewLayer>;
    /// Enables (or disables) the render passes most useful as observation channels in one call:
    /// depth (`use_pass_z`), surface `use_pass_normal`, and `use_pass_object_index` (segmentation
    /// keyed by each object's `pass_index`). The three flags are read back before success is
    /// returned; a write/readback failure is classified as a partial mutation.
    ///
    /// # Errors
    ///
    /// Propagates the Python error if the current pass flags cannot be read. A failed flag write,
    /// or a readback that does not match the requested flags, is reported as
    /// [`BlError::PartialMutation`] after restoring the previous flags is attempted; a restore
    /// failure is paired with it.
    fn set_observation_passes(
        &self,
        access: SessionAccess<'_, '_>,
        passes: ViewLayerPasses,
    ) -> Result<()>;
}

fn add_view_layer(access: SessionAccess<'_, '_>, kind: &str) -> Result<ViewLayer> {
    use blr_sys::bpy::types::SceneMethods;
    use pyo3::types::PyDictMethods;

    let py = access.checked_python()?;
    let scene = bpy::context::scene(py)?.ok_or_else(|| {
        BlError::ValueError("view_layer_add requires a scene in the context".to_owned())
    })?;
    let previous_active = bpy::context::view_layer(py)?.ok_or_else(|| {
        BlError::ValueError("view_layer_add requires an active view layer".to_owned())
    })?;
    let window = bpy::context::window(py)?.ok_or_else(|| {
        BlError::ValueError("view_layer_add requires an active window".to_owned())
    })?;
    // Hold the scene's collection handle before the operator.  Any later collection lookup would
    // itself be a fallible post-create operation with no exact inverse registered yet.
    let layers = scene.view_layers(py)?;
    let previous_count = layers.len(py)?;
    let previous_pointers = view_layer_pointers(py, &layers)?;

    transaction::run("create view layer", |runner| {
        // Capture the exact pre-operation active layer before the operator. Register this restore
        // before the uncertain operator so even a failing operator that changed the active layer
        // gets repaired. The created-layer inverses are registered later and therefore run first.
        let rollback_window = &window;
        let rollback_active = &previous_active;
        let rollback_layers = &layers;
        let rollback_pointers = &previous_pointers;
        runner.register_rollback(move || {
            restore_view_layer(
                py,
                rollback_window,
                rollback_active,
                rollback_layers,
                rollback_pointers,
            )
        });

        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "type"), kind)?;
        runner.non_restorable_step(|| bpy::ops_call(py, "scene", "view_layer_add", &kwargs))?;

        // The operator returns only an enum status. Collect every collection member whose RNA
        // pointer is not a pre-operation identity; this cannot select a pre-existing layer even
        // when Blender uniquifies its name. An exact inverse is registered for each new layer
        // before the delta is required to be a single layer, so a multi-layer delta cannot leak
        // layers. A scan that fails after identifying new layers still removes those; whatever it
        // could not identify is left to the earlier restore, which reports the unverified count
        // and order as a cleanup failure.
        let (added, scan) = new_view_layers(py, &layers, &previous_pointers);
        for layer in &added {
            let rollback_layer = layer.clone_ref(py);
            let rollback_layers = &layers;
            runner.register_rollback(move || {
                rollback_layers
                    .bind(py)
                    .call_method1(intern!(py, "remove"), (rollback_layer.bind(py),))?;
                Ok(())
            });
        }
        runner.non_restorable_step(|| scan)?;
        let created = runner.non_restorable_step(|| sole_new_view_layer(py, &added))?;

        // `view_layer_add` normally makes the new layer active. Check that postcondition only
        // after the exact inverse is installed, so a missing or stale context handoff cannot leak
        // the newly-created layer.
        runner.non_restorable_step(|| {
            let current = bpy::context::view_layer(py)?.ok_or_else(|| {
                BlError::ValueError(
                    "view_layer_add did not leave a view layer in the context".to_owned(),
                )
            })?;
            let current_pointer = python_helpers::rna_pointer(current.bind(py).as_any())?;
            let created_pointer = python_helpers::rna_pointer(created.bind(py).as_any())?;
            if current_pointer != created_pointer {
                return Err(BlError::ValueError(
                    "view_layer_add did not activate the created view layer".to_owned(),
                ));
            }
            if layers.len(py)? != previous_count + 1 {
                return Err(BlError::ValueError(
                    "view_layer_add changed the scene view-layer count unexpectedly".to_owned(),
                ));
            }
            Ok(())
        })?;
        Ok(created)
    })
}

impl ViewLayerExt for ViewLayer {
    fn try_new(access: SessionAccess<'_, '_>) -> Result<Self> {
        add_view_layer(access, "NEW")
    }

    fn try_new_copy(access: SessionAccess<'_, '_>) -> Result<ViewLayer> {
        add_view_layer(access, "COPY")
    }

    fn try_new_empty(access: SessionAccess<'_, '_>) -> Result<ViewLayer> {
        add_view_layer(access, "EMPTY")
    }

    fn set_observation_passes(
        &self,
        access: SessionAccess<'_, '_>,
        passes: ViewLayerPasses,
    ) -> Result<()> {
        let py = access.checked_python()?;
        let previous = [
            self.use_pass_z(py)?,
            self.use_pass_normal(py)?,
            self.use_pass_object_index(py)?,
        ];
        run_observation_passes(
            previous,
            [passes.depth, passes.normal, passes.object_index],
            move |pass, value| pass.set(self, py, value),
            move |values| {
                restore_observation_passes(
                    values,
                    |pass, value| pass.set(self, py, value),
                    move |expected| validate_observation_passes(self, py, expected),
                )
            },
            move |expected| validate_observation_passes(self, py, expected),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::BlenderSession;
    use crate::utils::{test_child, test_tracing};
    use std::cell::RefCell;
    use std::env;
    use std::ffi::CString;
    use std::rc::Rc;

    #[derive(Debug, Default, PartialEq, Eq)]
    struct FakeViewLayerState {
        layers: Vec<usize>,
        active: usize,
        next: usize,
        step: usize,
        fail_at: usize,
        fail_remove: bool,
        passes: [bool; 3],
        fail_restore_at: Option<usize>,
        noop_restore: bool,
        noop_apply_at: Option<usize>,
        fail_readback: bool,
        events: Vec<&'static str>,
    }

    fn fake_step(
        state: &RefCell<FakeViewLayerState>,
        name: &'static str,
        mutate: impl FnOnce(&mut FakeViewLayerState),
    ) -> Result<()> {
        let mut state = state.borrow_mut();
        let step = state.step;
        state.step += 1;
        state.events.push(name);
        mutate(&mut state);
        if step == state.fail_at {
            Err(BlError::ValueError(format!(
                "fake view-layer step {name} failed"
            )))
        } else {
            Ok(())
        }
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
    fn view_layer_restore_requires_exact_pointer_order() {
        assert!(
            validate_view_layer_order(&[101, 202], &[101, 202]).is_ok(),
            "view-layer identity order accepts the unchanged collection"
        );
        let error = validate_view_layer_order(&[101, 202], &[202, 101])
            .expect_err("a collateral reorder must not look restored");
        assert!(
            error.to_string().contains("identity/order"),
            "view-layer reorder reports an identity-order mismatch"
        );
        let error = validate_view_layer_order(&[101, 202], &[101])
            .expect_err("a collateral removal must not look restored");
        assert!(
            error.to_string().contains("identity/order"),
            "view-layer removal reports an identity-order mismatch"
        );
    }

    fn fake_view_layer_plan(
        fail_at: usize,
        fail_remove: bool,
    ) -> (Result<usize>, Rc<RefCell<FakeViewLayerState>>) {
        let state = Rc::new(RefCell::new(FakeViewLayerState {
            layers: vec![101, 202],
            active: 202,
            next: 303,
            fail_at,
            fail_remove,
            ..FakeViewLayerState::default()
        }));
        let result = transaction::run("fake view-layer creation", |runner| {
            let restore_state = Rc::clone(&state);
            runner.register_rollback(move || {
                let mut state = restore_state.borrow_mut();
                state.events.push("restore_active");
                state.active = 202;
                if state.layers.len() != 2 {
                    return Err(BlError::ValueError(
                        "fake view-layer rollback count mismatch".to_owned(),
                    ));
                }
                Ok(())
            });
            let create_state = Rc::clone(&state);
            runner.non_restorable_step(|| {
                fake_step(&create_state, "operator", |state| {
                    let created = state.next;
                    state.next += 1;
                    state.layers.push(created);
                    state.active = created;
                })
            })?;

            let identity_state = Rc::clone(&state);
            let created = runner.non_restorable_step(|| {
                fake_step(&identity_state, "identity", |state| {
                    if state.layers.len() != 3 {
                        state.events.push("bad_identity_count");
                    }
                })?;
                let state = identity_state.borrow();
                if state.layers.len() != 3 {
                    return Err(BlError::ValueError(
                        "fake view-layer identity count mismatch".to_owned(),
                    ));
                }
                Ok(state
                    .layers
                    .last()
                    .copied()
                    .expect("fake operator creates one layer"))
            })?;
            let rollback_state = Rc::clone(&state);
            runner.register_rollback(move || {
                let mut state = rollback_state.borrow_mut();
                state.events.push("remove");
                if state.fail_remove {
                    return Err(BlError::ValueError(
                        "fake view-layer removal failed".to_owned(),
                    ));
                }
                state.layers.retain(|layer| *layer != created);
                state.active = 202;
                Ok(())
            });

            let verify_state = Rc::clone(&state);
            runner.non_restorable_step(|| {
                fake_step(&verify_state, "postcondition", |state| {
                    if state.active != created || state.layers.len() != 3 {
                        state.events.push("bad_postcondition");
                    }
                })?;
                let state = verify_state.borrow();
                if state.active != created || state.layers.len() != 3 {
                    return Err(BlError::ValueError(
                        "fake view-layer postcondition mismatch".to_owned(),
                    ));
                }
                Ok(())
            })?;
            Ok(created)
        });
        (result, state)
    }

    #[test]
    fn creation_failure_matrix_reports_partial_and_removes_exact_layer() {
        for fail_at in 0..=2 {
            let (result, state) = fake_view_layer_plan(fail_at, false);
            let error = result.expect_err("injected view-layer failure must fail");
            assert!(
                has_partial(&error),
                "failure {fail_at} must be structural partial"
            );
            let state = state.borrow();
            match fail_at {
                0 => {
                    assert_eq!(state.events, ["operator", "restore_active"]);
                    assert_eq!(state.layers, [101, 202, 303]);
                    assert_eq!(state.active, 202);
                }
                1 => {
                    assert_eq!(state.events, ["operator", "identity", "restore_active"]);
                    assert_eq!(state.layers, [101, 202, 303]);
                    assert_eq!(state.active, 202);
                }
                2 => {
                    assert_eq!(
                        state.events,
                        [
                            "operator",
                            "identity",
                            "postcondition",
                            "remove",
                            "restore_active"
                        ]
                    );
                    assert_eq!(state.layers, [101, 202]);
                    assert_eq!(state.active, 202);
                }
                _ => unreachable!(),
            }
        }
    }

    #[test]
    fn removal_failure_is_retained_with_partial_primary() {
        let (result, state) = fake_view_layer_plan(2, true);
        let error = result.expect_err("postcondition failure must fail");
        assert!(has_partial(&error), "view-layer removal failure is partial");
        assert!(
            matches!(error, BlError::PrimaryAndCleanup { .. }),
            "view-layer removal failure retains cleanup diagnostics"
        );
        let state = state.borrow();
        assert_eq!(
            state.events,
            [
                "operator",
                "identity",
                "postcondition",
                "remove",
                "restore_active"
            ]
        );
        assert_eq!(state.layers, [101, 202, 303]);
        assert_eq!(state.active, 202);
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the embedded fake `bpy` module source accounts for nearly all of the length"
    )]
    fn install_view_layer_fake(py: Python<'_>) -> Result<()> {
        let source = CString::new(
            r"import sys, types

fake_bpy = types.ModuleType('bpy')
fake_bpy.__path__ = []
fake_bpy.app = types.SimpleNamespace()
fake_bpy.app.version = (5, 3, 0)
fake_bpy.app.handlers = types.SimpleNamespace()
fake_bpy.app.handlers.load_pre = []
fake_bpy.app.handlers.load_post = []
fake_bpy.app.handlers.load_post_fail = []
def persistent(callback):
    callback._bpy_persistent = None
    return callback
fake_bpy.app.handlers.persistent = persistent

stats = {'remove_calls': [], 'created_names': [], 'remove_mode': 'exact', 'active_mode': 'new', 'next_pointer': 303, 'create_count': 1, 'second_failed_reads': 0}

class FakeViewLayer:
    def __init__(self, pointer, name):
        self.pointer = pointer
        self.name = name
        self.failed_reads = 0

    def as_pointer(self):
        if self.failed_reads:
            self.failed_reads -= 1
            raise RuntimeError('injected view-layer pointer read failure')
        return self.pointer

class FakeViewLayers:
    def __init__(self, items):
        self.items = items

    def __iter__(self):
        return iter(self.items)

    def __len__(self):
        return len(self.items)

    def remove(self, target):
        stats['remove_calls'].append(target.as_pointer())
        if stats['remove_mode'] == 'exact':
            self.items.remove(target)
        elif stats['remove_mode'] == 'noop':
            return None
        elif stats['remove_mode'] == 'wrong':
            self.items.pop(0)
        elif stats['remove_mode'] == 'collateral':
            self.items.remove(target)
            self.items.pop(0)
        else:
            raise RuntimeError('unknown fake removal mode')

class FakeScene:
    def __init__(self, view_layers):
        self.view_layers = view_layers

class FakeWindow:
    def __init__(self, context):
        self.context = context

    @property
    def view_layer(self):
        return self.context.view_layer

    @view_layer.setter
    def view_layer(self, value):
        self.context.view_layer = value

class FakeContext:
    def __init__(self):
        self.scene = fake_bpy.scene
        self.view_layer = fake_bpy.sibling
        self.window = FakeWindow(self)

class FakeSceneOps:
    def view_layer_add(self, **kwargs):
        if kwargs['type'] not in ('NEW', 'COPY', 'EMPTY'):
            raise RuntimeError('unexpected view-layer add type')
        for index in range(stats['create_count']):
            pointer = stats['next_pointer']
            stats['next_pointer'] += 1
            created = FakeViewLayer(pointer, 'Layer')
            if index == 1:
                created.failed_reads = stats['second_failed_reads']
            stats['created_names'].append(created.name)
            fake_bpy.scene.view_layers.items.append(created)
        if stats['active_mode'] == 'new':
            fake_bpy.context.view_layer = created
        elif stats['active_mode'] == 'wrong':
            fake_bpy.context.view_layer = fake_bpy.sibling
        else:
            raise RuntimeError('unknown fake active mode')
        return {'FINISHED'}

fake_bpy.base = FakeViewLayer(101, 'Layer')
fake_bpy.sibling = FakeViewLayer(202, 'Sibling')
fake_bpy.scene = FakeScene(FakeViewLayers([fake_bpy.base, fake_bpy.sibling]))
fake_bpy.context = FakeContext()
fake_bpy.ops = types.SimpleNamespace(scene=FakeSceneOps())

def reset(remove_mode, active_mode, create_count=1, second_failed_reads=0):
    stats['remove_calls'] = []
    stats['created_names'] = []
    stats['remove_mode'] = remove_mode
    stats['active_mode'] = active_mode
    stats['create_count'] = create_count
    stats['second_failed_reads'] = second_failed_reads
    fake_bpy.scene.view_layers.items[:] = [fake_bpy.base, fake_bpy.sibling]
    fake_bpy.context.view_layer = fake_bpy.sibling

fake_bpy.stats = stats
fake_bpy.reset = reset
fake_types = types.ModuleType('bpy.types')
fake_types.Context = FakeContext
fake_types.Scene = FakeScene
fake_types.Window = FakeWindow
fake_types.ViewLayer = FakeViewLayer
fake_bpy.types = fake_types
sys.modules['bpy'] = fake_bpy
sys.modules['bpy.types'] = fake_types
",
        )
        .expect("view-layer fake source has no interior NUL");
        py.run(source.as_c_str(), None, None)?;
        Ok(())
    }

    fn reset_view_layer_fake(py: Python<'_>, remove_mode: &str, active_mode: &str) -> Result<()> {
        reset_view_layer_fake_creating(py, remove_mode, active_mode, 1)
    }

    fn reset_view_layer_fake_creating(
        py: Python<'_>,
        remove_mode: &str,
        active_mode: &str,
        create_count: usize,
    ) -> Result<()> {
        reset_view_layer_fake_failing(py, remove_mode, active_mode, create_count, 0)
    }

    /// Like [`reset_view_layer_fake_creating`], but the second layer the operator creates fails its
    /// first `second_failed_reads` pointer reads.
    fn reset_view_layer_fake_failing(
        py: Python<'_>,
        remove_mode: &str,
        active_mode: &str,
        create_count: usize,
        second_failed_reads: usize,
    ) -> Result<()> {
        py.import(intern!(py, "bpy"))?
            .getattr(intern!(py, "reset"))?
            .call1((remove_mode, active_mode, create_count, second_failed_reads))?;
        Ok(())
    }

    fn fake_remove_calls(py: Python<'_>) -> Result<Vec<usize>> {
        Ok(py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "stats"))?
            .get_item(intern!(py, "remove_calls"))?
            .extract()?)
    }

    fn fake_created_names(py: Python<'_>) -> Result<Vec<String>> {
        Ok(py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "stats"))?
            .get_item(intern!(py, "created_names"))?
            .extract()?)
    }

    fn fake_layer_pointers(py: Python<'_>) -> Result<Vec<usize>> {
        use blr_sys::bpy::types::SceneMethods;

        let scene = bpy::context::scene(py)?
            .ok_or_else(|| BlError::ValueError("fake scene is unavailable".to_owned()))?;
        let layers = scene.view_layers(py)?;
        view_layer_pointers(py, &layers)
    }

    fn fake_active_pointer(py: Python<'_>) -> Result<usize> {
        let active = bpy::context::view_layer(py)?.ok_or_else(|| {
            BlError::ValueError("fake active view layer is unavailable".to_owned())
        })?;
        python_helpers::rna_pointer(active.bind(py).as_any())
    }

    #[test]
    fn production_view_layer_creation_uses_exact_identity_and_pairs_inverse_failures() {
        const CHILD: &str = "BLR_VIEW_LAYER_PRODUCTION_IDENTITY_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::scene::view_layer::tests::production_view_layer_creation_uses_exact_identity_and_pairs_inverse_failures",
                CHILD,
                "1",
            );
            return;
        }

        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_view_layer_fake(py)?;
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;

            // The newly-created layer intentionally shares the existing layer's name. The fake
            // operator leaves the old layer active, so success depends on the pointer delta and
            // the inverse must remove the new pointer captured by the production path.
            reset_view_layer_fake(py, "exact", "wrong")?;
            let error = ViewLayer::try_new_copy(access)
                .expect_err("a wrong active handoff must fail the postcondition");
            assert!(
                matches!(error, BlError::PartialMutation { .. }),
                "view-layer activation mismatch is a partial mutation"
            );
            assert_eq!(
                py.import(intern!(py, "bpy"))?
                    .getattr(intern!(py, "base"))?
                    .getattr(intern!(py, "name"))?
                    .extract::<String>()?,
                "Layer"
            );
            assert_eq!(fake_created_names(py)?, ["Layer"]);
            let remove_calls = fake_remove_calls(py)?;
            assert_eq!(remove_calls.len(), 1);
            let created_pointer = remove_calls[0];
            assert!(
                ![101, 202].contains(&created_pointer),
                "view-layer inverse targets a newly created identity"
            );
            assert_eq!(fake_layer_pointers(py)?, [101, 202]);
            assert_eq!(fake_active_pointer(py)?, 202);

            for remove_mode in ["noop", "wrong", "collateral"] {
                reset_view_layer_fake(py, remove_mode, "wrong")?;
                let error = ViewLayer::try_new_empty(access)
                    .expect_err("a failed inverse must retain paired diagnostics");
                assert!(
                    matches!(error, BlError::PrimaryAndCleanup { .. }),
                    "view-layer inverse failure retains cleanup diagnostics"
                );
                assert!(
                    error.to_string().contains("identity/order"),
                    "view-layer inverse failure reports the changed collection"
                );

                let remove_calls = fake_remove_calls(py)?;
                assert_eq!(remove_calls.len(), 1);
                let created_pointer = remove_calls[0];
                assert!(
                    ![101, 202].contains(&created_pointer),
                    "view-layer inverse targets a newly created identity"
                );
                let actual_layers = fake_layer_pointers(py)?;
                match remove_mode {
                    "noop" => assert_eq!(actual_layers, [101, 202, created_pointer]),
                    "wrong" => assert_eq!(actual_layers, [202, created_pointer]),
                    "collateral" => assert_eq!(actual_layers, [202]),
                    _ => unreachable!(),
                }
                assert_eq!(fake_active_pointer(py)?, 202);
            }

            Ok(())
        })
        .expect("production view-layer identity child must complete");
    }

    #[test]
    fn production_view_layer_multi_create_removes_every_identified_layer() {
        const CHILD: &str = "BLR_VIEW_LAYER_MULTI_CREATE_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "types::scene::view_layer::tests::production_view_layer_multi_create_removes_every_identified_layer",
                CHILD,
                "1",
            );
            return;
        }

        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            install_view_layer_fake(py)?;
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;

            // An operator that adds more than one layer must have every new layer removed
            // before the multi-create error is returned. The successful removals leave nothing
            // for the restore validation to pair, so the error stays a plain partial mutation.
            reset_view_layer_fake_creating(py, "exact", "new", 2)?;
            let error = ViewLayer::try_new(access).expect_err("a two-layer delta must fail");
            let BlError::PartialMutation {
                operation,
                completed_steps,
                source,
            } = &error
            else {
                panic!("multi-create cleanup must succeed and keep the partial primary: {error:?}");
            };
            assert_eq!(*operation, "create view layer");
            assert_eq!(*completed_steps, 2);
            assert!(
                source.to_string().contains("created 2 new view layers"),
                "{source}"
            );
            let remove_calls = fake_remove_calls(py)?;
            assert_eq!(remove_calls.len(), 2);
            assert!(
                remove_calls
                    .iter()
                    .all(|pointer| ![101, 202].contains(pointer)),
                "view-layer cleanup removes only newly created identities"
            );
            assert!(
                remove_calls[0] > remove_calls[1],
                "inverses run newest first"
            );
            assert_eq!(fake_layer_pointers(py)?, [101, 202]);
            assert_eq!(fake_active_pointer(py)?, 202);

            // A scan that fails on the second new layer still removes the first one it
            // identified; the layer it could not identify stays for the restore to report.
            reset_view_layer_fake_failing(py, "exact", "new", 2, 1)?;
            let error = ViewLayer::try_new(access).expect_err("a failed identity scan must fail");
            assert!(
                matches!(error, BlError::PrimaryAndCleanup { .. }),
                "{error:?}"
            );
            let message = error.to_string();
            assert!(
                message.contains("injected view-layer pointer read failure"),
                "{message}"
            );
            assert!(message.contains("identity/order"), "{message}");
            let remove_calls = fake_remove_calls(py)?;
            assert_eq!(
                remove_calls.len(),
                1,
                "only the identified layer is removed"
            );
            let unidentified = fake_layer_pointers(py)?;
            assert_eq!(unidentified.len(), 3);
            assert_eq!(unidentified[..2], [101, 202]);
            assert!(
                remove_calls[0] < unidentified[2],
                "the first new layer was removed"
            );
            Ok(())
        })
        .expect("production view-layer multi-create child must complete");
    }

    fn fake_observation_passes(
        fail_at: Option<usize>,
        fail_restore_at: Option<usize>,
        fail_readback: bool,
    ) -> (Result<()>, Rc<RefCell<FakeViewLayerState>>) {
        fake_observation_passes_with_cleanup(fail_at, fail_restore_at, fail_readback, None, false)
    }

    fn fake_observation_passes_with_cleanup(
        fail_at: Option<usize>,
        fail_restore_at: Option<usize>,
        fail_readback: bool,
        noop_apply_at: Option<usize>,
        noop_restore: bool,
    ) -> (Result<()>, Rc<RefCell<FakeViewLayerState>>) {
        let state = Rc::new(RefCell::new(FakeViewLayerState {
            passes: [true, false, true],
            fail_at: fail_at.unwrap_or(usize::MAX),
            fail_restore_at,
            noop_restore,
            noop_apply_at,
            fail_readback,
            ..FakeViewLayerState::default()
        }));
        let previous = [true, false, true];
        let desired = [false, true, false];
        let apply_state = Rc::clone(&state);
        let restore_state = Rc::clone(&state);
        let result = run_observation_passes(
            previous,
            desired,
            move |pass, value| {
                let index = pass as usize;
                let mut state = apply_state.borrow_mut();
                let step = state.step;
                state.step += 1;
                state.events.push(match pass {
                    ObservationPass::Depth => "depth",
                    ObservationPass::Normal => "normal",
                    ObservationPass::ObjectIndex => "object_index",
                });
                if state.noop_apply_at != Some(index) {
                    state.passes[index] = value;
                }
                if Some(step) == fail_at {
                    Err(BlError::ValueError(format!("fake pass {index} failed")))
                } else {
                    Ok(())
                }
            },
            move |values| {
                let readback_state = Rc::clone(&restore_state);
                restore_observation_passes(
                    values,
                    |pass, value| {
                        let index = pass as usize;
                        let mut state = restore_state.borrow_mut();
                        state.events.push("restore");
                        if state.fail_restore_at == Some(index) {
                            return Err(BlError::ValueError(format!(
                                "fake pass restore {index} failed"
                            )));
                        }
                        if !state.noop_restore {
                            state.passes[index] = value;
                        }
                        Ok(())
                    },
                    move |expected| {
                        let mut state = readback_state.borrow_mut();
                        state.events.push("restore_readback");
                        if state.passes != expected {
                            return Err(BlError::ValueError(format!(
                                "fake pass restore readback mismatch: expected {expected:?}, got {:?}",
                                state.passes
                            )));
                        }
                        Ok(())
                    },
                )
            },
            {
                let readback_state = Rc::clone(&state);
                move |expected| {
                    let mut state = readback_state.borrow_mut();
                    state.events.push("readback");
                    if state.fail_readback {
                        return Err(BlError::ValueError("fake pass readback failed".to_owned()));
                    }
                    if state.passes != expected {
                        return Err(BlError::ValueError(format!(
                            "fake pass readback mismatch: expected {expected:?}, got {:?}",
                            state.passes
                        )));
                    }
                    Ok(())
                }
            },
        );
        (result, state)
    }

    #[test]
    fn observation_pass_failure_restores_all_prior_flags() {
        for fail_at in 0..=2 {
            let (result, state) = fake_observation_passes(Some(fail_at), None, false);
            let error = result.expect_err("injected observation-pass failure must fail");
            assert!(
                has_partial(&error),
                "failure {fail_at} must be structural partial"
            );
            let state = state.borrow();
            assert_eq!(state.passes, [true, false, true]);
            assert_eq!(state.events.len(), fail_at + 5);
            assert_eq!(state.events.last(), Some(&"restore_readback"));
        }
    }

    #[test]
    fn observation_pass_cleanup_failure_preserves_primary_and_cleanup() {
        let (result, state) = fake_observation_passes(Some(1), Some(0), false);
        let error = result.expect_err("injected observation-pass failure must fail");
        assert!(
            matches!(error, BlError::PrimaryAndCleanup { .. }),
            "observation-pass restore failure is paired with the primary error"
        );
        assert!(has_partial(&error), "observation-pass failure is partial");
        assert_eq!(state.borrow().passes, [false, false, true]);
    }

    #[test]
    fn observation_pass_success_reads_back_every_requested_flag() {
        let (result, state) = fake_observation_passes(None, None, false);
        result.expect("successful observation pass update must read back");
        let state = state.borrow();
        assert_eq!(state.passes, [false, true, false]);
        assert_eq!(
            state.events,
            ["depth", "normal", "object_index", "readback"]
        );
    }

    #[test]
    fn observation_pass_readback_failure_restores_all_flags_and_is_partial() {
        let (result, state) = fake_observation_passes(None, None, true);
        let error = result.expect_err("readback failure must fail");
        assert!(
            has_partial(&error),
            "observation-pass readback failure is partial"
        );
        assert_eq!(state.borrow().passes, [true, false, true]);
        assert_eq!(
            state.borrow().events,
            [
                "depth",
                "normal",
                "object_index",
                "readback",
                "restore",
                "restore",
                "restore",
                "restore_readback"
            ]
        );
    }

    #[test]
    fn observation_pass_noop_restore_is_reported_with_primary_and_cleanup() {
        let (result, state) = fake_observation_passes_with_cleanup(None, None, true, None, true);
        let error = result.expect_err("a silent restore setter must fail readback");
        assert!(
            matches!(error, BlError::PrimaryAndCleanup { .. }),
            "observation-pass no-op restore is paired with the readback error"
        );
        assert!(
            has_partial(&error),
            "observation-pass restore failure is partial"
        );
        assert_eq!(state.borrow().passes, [false, true, false]);
    }

    #[test]
    fn observation_pass_noop_apply_is_detected_and_restored() {
        let (result, state) =
            fake_observation_passes_with_cleanup(None, None, false, Some(1), false);
        let error = result.expect_err("a silent apply setter must fail readback");
        assert!(
            has_partial(&error),
            "observation-pass no-op apply is partial"
        );
        assert_eq!(state.borrow().passes, [true, false, true]);
    }
}
