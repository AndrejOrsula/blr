//! Receiver-scoped Blender context and mode operations.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
};

use blr_sys::bpy::types::{Object, Object_mode, ViewLayer, ViewLayerMethods};
use blr_sys::{PyObjectBase, PyTypeMarker};
use pyo3::{intern, prelude::*, types::PyDict};

use crate::runtime::SessionAccess;
use crate::types::temp_override::TempOverride;
use crate::utils::pyx::{finish_with_cleanup, rna_pointer, single_object_override};
use crate::{
    bpy,
    enums::{OriginCenter, OriginType},
    error::BlError,
    result::Result,
};

struct ObjectContextSnapshot {
    selected: Vec<Object>,
    active: Option<Object>,
}

impl ObjectContextSnapshot {
    fn clone_ref(&self, py: Python<'_>) -> Self {
        Self {
            selected: self
                .selected
                .iter()
                .map(|object| object.clone_ref(py))
                .collect(),
            active: self.active.as_ref().map(|object| object.clone_ref(py)),
        }
    }
}

thread_local! {
    /// Original selections held while one receiver remains in a non-Object mode. Blender cannot
    /// reselect other objects without adding them to multi-object Edit Mode, so restoration is
    /// deferred until that receiver returns to Object mode.
    static MODE_CONTEXT_SNAPSHOTS: RefCell<HashMap<usize, ObjectContextSnapshot>> =
        RefCell::new(HashMap::new());
}

fn set_selected(
    py: Python<'_>,
    object: &Object,
    selected: bool,
    view_layer: &ViewLayer,
) -> Result<()> {
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "state"), selected)?;
    kwargs.set_item(intern!(py, "view_layer"), view_layer.bind(py))?;
    object
        .bind(py)
        .call_method(intern!(py, "select_set"), (), Some(&kwargs))?;
    Ok(())
}

fn restore_selection(
    py: Python<'_>,
    view_layer: &ViewLayer,
    selected_before: &[Object],
) -> Result<()> {
    let selected_before_ids = selected_before
        .iter()
        .map(|object| rna_pointer(object.bind(py).as_any()))
        .collect::<Result<HashSet<_>>>()?;
    let mut result = Ok(());

    match bpy::context_manifest::selected_objects(py) {
        Ok(current) => {
            for object in current {
                let should_remain = rna_pointer(object.bind(py).as_any())
                    .map(|identity| selected_before_ids.contains(&identity));
                let step = should_remain.and_then(|should_remain| {
                    if should_remain {
                        Ok(())
                    } else {
                        set_selected(py, &object, false, view_layer)
                    }
                });
                result = finish_with_cleanup(result, step);
            }
        }
        Err(error) => result = Err(error),
    }

    for object in selected_before {
        result = finish_with_cleanup(result, set_selected(py, object, true, view_layer));
    }
    result
}

fn set_active_object(
    py: Python<'_>,
    view_layer: &ViewLayer,
    active: Option<&Object>,
) -> Result<()> {
    let objects = view_layer.objects(py)?;
    match active {
        Some(active) => objects
            .bind(py)
            .setattr(intern!(py, "active"), active.bind(py))?,
        None => objects.bind(py).setattr(intern!(py, "active"), py.None())?,
    }
    Ok(())
}

fn restore_object_context(
    py: Python<'_>,
    view_layer: &ViewLayer,
    snapshot: &ObjectContextSnapshot,
) -> Result<()> {
    finish_with_cleanup(
        restore_selection(py, view_layer, &snapshot.selected),
        set_active_object(py, view_layer, snapshot.active.as_ref()),
    )
}

fn isolate_receiver_selection(
    object: &Object,
    py: Python<'_>,
) -> Result<(ViewLayer, ObjectContextSnapshot)> {
    let view_layer = bpy::context::view_layer(py)?
        .ok_or_else(|| BlError::ValueError("There is no active view layer".to_owned()))?;
    let snapshot = ObjectContextSnapshot {
        selected: bpy::context_manifest::selected_objects(py)?,
        active: bpy::context_manifest::active_object(py)?,
    };
    let receiver_id = rna_pointer(object.bind(py).as_any())?;

    let mut setup = Ok(());
    let mut receiver_selected = false;
    for selected in &snapshot.selected {
        match rna_pointer(selected.bind(py).as_any()) {
            Ok(identity) if identity == receiver_id => receiver_selected = true,
            Ok(_) => {
                setup = finish_with_cleanup(setup, set_selected(py, selected, false, &view_layer));
            }
            Err(error) => setup = finish_with_cleanup(setup, Err(error)),
        }
    }
    if !receiver_selected {
        setup = finish_with_cleanup(setup, set_selected(py, object, true, &view_layer));
    }
    setup = finish_with_cleanup(setup, set_active_object(py, &view_layer, Some(object)));
    if let Err(error) = setup {
        return finish_with_cleanup(
            Err(error),
            restore_object_context(py, &view_layer, &snapshot),
        );
    }

    let isolated = bpy::context_manifest::selected_objects(py)?;
    let isolated_ids = isolated
        .iter()
        .map(|selected| rna_pointer(selected.bind(py).as_any()))
        .collect::<Result<Vec<_>>>()?;
    if isolated_ids.len() != 1 || isolated_ids[0] != receiver_id {
        return finish_with_cleanup(
            Err(BlError::ValueError(
                "failed to isolate the receiver as the sole selected object".to_owned(),
            )),
            restore_object_context(py, &view_layer, &snapshot),
        );
    }

    let isolated_active = bpy::context_manifest::active_object(py)?
        .ok_or_else(|| BlError::ValueError("isolated receiver is not active".to_owned()))?;
    if rna_pointer(isolated_active.bind(py).as_any())? != receiver_id {
        return finish_with_cleanup(
            Err(BlError::ValueError(
                "failed to isolate the receiver as the active object".to_owned(),
            )),
            restore_object_context(py, &view_layer, &snapshot),
        );
    }

    Ok((view_layer, snapshot))
}

fn run_receiver_override_parts<'py, R>(
    object: &Object,
    access: SessionAccess<'_, 'py>,
    operation: impl FnOnce(Python<'py>) -> Result<R>,
) -> Result<(Result<R>, Result<()>)> {
    let py = access.raw_python();
    let overrides = single_object_override(py, object.bind(py).as_any())?;
    let mut guard = TempOverride::new(access, &overrides)?;
    let primary = operation(py);
    let cleanup = guard.close(access);
    Ok((primary, cleanup))
}

fn with_receiver_operator<'py, R>(
    object: &Object,
    access: SessionAccess<'_, 'py>,
    operation: impl FnOnce(Python<'py>) -> Result<R>,
) -> Result<R> {
    let py = access.raw_python();
    let (view_layer, snapshot) = isolate_receiver_selection(object, py)?;
    let primary = match run_receiver_override_parts(object, access, operation) {
        Ok((primary, cleanup)) => finish_with_cleanup(primary, cleanup),
        Err(error) => Err(error),
    };
    finish_with_cleanup(primary, restore_object_context(py, &view_layer, &snapshot))
}

fn saved_mode_context(py: Python<'_>, receiver_id: usize) -> Option<ObjectContextSnapshot> {
    MODE_CONTEXT_SNAPSHOTS.with(|snapshots| {
        snapshots
            .borrow()
            .get(&receiver_id)
            .map(|snapshot| snapshot.clone_ref(py))
    })
}

fn save_mode_context(receiver_id: usize, snapshot: ObjectContextSnapshot) {
    MODE_CONTEXT_SNAPSHOTS.with(|snapshots| {
        snapshots
            .borrow_mut()
            .entry(receiver_id)
            .or_insert(snapshot);
    });
}

fn clear_mode_context(receiver_id: usize) {
    MODE_CONTEXT_SNAPSHOTS.with(|snapshots| {
        snapshots.borrow_mut().remove(&receiver_id);
    });
}

pub(super) fn set_active(object: &Object, access: SessionAccess<'_, '_>) -> Result<()> {
    let py = access.raw_python();
    let view_layer = bpy::context::view_layer(py)?.ok_or_else(|| {
        BlError::ValueError("There is no view layer in the current context".to_owned())
    })?;
    view_layer
        .objects(py)?
        .bind(py)
        .setattr(intern!(py, "active"), object.bind(py))?;
    Ok(())
}

pub(super) fn set_mode(
    object: &Object,
    access: SessionAccess<'_, '_>,
    mode: Object_mode,
) -> Result<()> {
    let py = access.raw_python();
    let receiver_id = rna_pointer(object.bind(py).as_any())?;
    let returning_to_object = matches!(mode, Object_mode::Object);
    let saved_context = saved_mode_context(py, receiver_id);
    let (view_layer, context_before) = isolate_receiver_selection(object, py)?;
    let operation = run_receiver_override_parts(object, access, |py| {
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "mode"), mode.as_py_name())?;
        kwargs.set_item(intern!(py, "toggle"), false)?;
        bpy::ops_call(py, "object", "mode_set", &kwargs).map(|_| ())
    });

    match operation {
        Err(error) => finish_with_cleanup(
            Err(error),
            restore_object_context(py, &view_layer, &context_before),
        ),
        Ok((Err(primary), override_cleanup)) => {
            let cleanup = finish_with_cleanup(
                override_cleanup,
                restore_object_context(py, &view_layer, &context_before),
            );
            finish_with_cleanup(Err(primary), cleanup)
        }
        Ok((Ok(()), override_cleanup)) if returning_to_object => {
            let restore_to = saved_context.as_ref().unwrap_or(&context_before);
            let context_cleanup = restore_object_context(py, &view_layer, restore_to);
            if context_cleanup.is_ok() && saved_context.is_some() {
                clear_mode_context(receiver_id);
            }
            let cleanup = finish_with_cleanup(override_cleanup, context_cleanup);
            finish_with_cleanup(Ok(()), cleanup)
        }
        Ok((Ok(()), override_cleanup)) => {
            if saved_context.is_none() {
                save_mode_context(receiver_id, context_before);
            }
            finish_with_cleanup(Ok(()), override_cleanup)
        }
    }
}

pub(super) fn set_origin(
    object: &Object,
    access: SessionAccess<'_, '_>,
    r#type: OriginType,
    center: OriginCenter,
) -> Result<()> {
    with_receiver_operator(object, access, |py| {
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "type"), r#type)?;
        kwargs.set_item(intern!(py, "center"), center)?;
        bpy::ops_call(py, "object", "origin_set", &kwargs).map(|_| ())
    })
}

pub(super) fn force_object_mode(access: SessionAccess<'_, '_>) -> Result<()> {
    if let Some(object) = bpy::context_manifest::active_object(access.raw_python())? {
        set_mode(&object, access, Object_mode::Object)?;
    }
    Ok(())
}
