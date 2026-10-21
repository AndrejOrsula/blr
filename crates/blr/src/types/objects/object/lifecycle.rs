//! Object construction, lookup, deletion, and typed data access.

use blr_sys::{
    PyCollection, PyObjectBase,
    bpy::types::{
        BlendDataMethods, Camera, Collection, IDMethods, Light, Light_type, Object, Object_type,
        ObjectMethods,
    },
};
use pyo3::{intern, prelude::*, types::PyDict};

use crate::runtime::SessionAccess;
use crate::types::objects::creation::{
    armature_object, collection_instance, operator_created_object,
};
use crate::{
    bpy,
    enums::Alignment,
    error::BlError,
    result::Result,
    utils::{pyx::rna_pointer, transaction},
};

use super::context;

fn transform_kwargs(
    py: Python<'_>,
    location: [f64; 3],
    rotation: [f64; 3],
) -> Result<Bound<'_, PyDict>> {
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "align"), Alignment::World)?;
    kwargs.set_item(intern!(py, "location"), location)?;
    kwargs.set_item(intern!(py, "rotation"), rotation)?;
    kwargs.set_item(intern!(py, "scale"), [1.0_f64, 1.0, 1.0])?;
    Ok(kwargs)
}

fn with_object_transform_preflight<T>(
    operation: &'static str,
    location: [f64; 3],
    rotation: [f64; 3],
    apply: impl FnOnce() -> Result<T>,
) -> Result<T> {
    crate::types::objects::primitives::mesh::validate_transform(
        operation, location, rotation, [1.0; 3],
    )?;
    apply()
}

fn data_contains_object(
    objects: &PyCollection<Object>,
    py: Python<'_>,
    requested_pointer: usize,
    requested_uid: i64,
) -> Result<bool> {
    for candidate in objects.iter(py)? {
        if rna_pointer(candidate.bind(py).as_any())? == requested_pointer
            && candidate.session_uid(py)? == requested_uid
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn new_camera(
    access: SessionAccess<'_, '_>,
    location: [f64; 3],
    rotation: [f64; 3],
) -> Result<Object> {
    let py = access.checked_python()?;
    with_object_transform_preflight("camera_add", location, rotation, || {
        context::force_object_mode(access)?;
        let kwargs = transform_kwargs(py, location, rotation)?;
        kwargs.set_item(intern!(py, "enter_editmode"), false)?;
        operator_created_object(access, "object", "camera_add", &kwargs)
    })
}

pub(super) fn new_empty(
    access: SessionAccess<'_, '_>,
    location: [f64; 3],
    rotation: [f64; 3],
) -> Result<Object> {
    let py = access.checked_python()?;
    with_object_transform_preflight("empty_add", location, rotation, || {
        context::force_object_mode(access)?;
        let kwargs = transform_kwargs(py, location, rotation)?;
        kwargs.set_item(intern!(py, "type"), "PLAIN_AXES")?;
        kwargs.set_item(intern!(py, "radius"), 1.0_f64)?;
        operator_created_object(access, "object", "empty_add", &kwargs)
    })
}

pub(super) fn new_light(
    access: SessionAccess<'_, '_>,
    r#type: Light_type,
    location: [f64; 3],
    rotation: [f64; 3],
) -> Result<Object> {
    let py = access.checked_python()?;
    with_object_transform_preflight("light_add", location, rotation, || {
        context::force_object_mode(access)?;
        let kwargs = transform_kwargs(py, location, rotation)?;
        kwargs.set_item(intern!(py, "type"), r#type.as_py_name())?;
        kwargs.set_item(intern!(py, "radius"), 1.0_f64)?;
        operator_created_object(access, "object", "light_add", &kwargs)
    })
}

pub(super) fn new_mesh(
    access: SessionAccess<'_, '_>,
    location: [f64; 3],
    rotation: [f64; 3],
) -> Result<Object> {
    let py = access.checked_python()?;
    with_object_transform_preflight("add", location, rotation, || {
        context::force_object_mode(access)?;
        let kwargs = transform_kwargs(py, location, rotation)?;
        kwargs.set_item(intern!(py, "type"), Object_type::Mesh.as_py_name())?;
        kwargs.set_item(intern!(py, "radius"), 1.0_f64)?;
        kwargs.set_item(intern!(py, "enter_editmode"), false)?;
        operator_created_object(access, "object", "add", &kwargs)
    })
}

pub(super) fn new_pointcloud(
    access: SessionAccess<'_, '_>,
    location: [f64; 3],
    rotation: [f64; 3],
) -> Result<Object> {
    let py = access.checked_python()?;
    with_object_transform_preflight("pointcloud_random_add", location, rotation, || {
        context::force_object_mode(access)?;
        let kwargs = transform_kwargs(py, location, rotation)?;
        // pointcloud_add is preference-gated; this operator is always present in Blender 5.2.
        operator_created_object(access, "object", "pointcloud_random_add", &kwargs)
    })
}

pub(super) fn new_text(
    access: SessionAccess<'_, '_>,
    location: [f64; 3],
    rotation: [f64; 3],
) -> Result<Object> {
    let py = access.checked_python()?;
    with_object_transform_preflight("text_add", location, rotation, || {
        context::force_object_mode(access)?;
        let kwargs = transform_kwargs(py, location, rotation)?;
        kwargs.set_item(intern!(py, "radius"), 1.0_f64)?;
        kwargs.set_item(intern!(py, "enter_editmode"), false)?;
        operator_created_object(access, "object", "text_add", &kwargs)
    })
}

pub(super) fn new_volume(
    access: SessionAccess<'_, '_>,
    location: [f64; 3],
    rotation: [f64; 3],
) -> Result<Object> {
    let py = access.checked_python()?;
    with_object_transform_preflight("volume_add", location, rotation, || {
        context::force_object_mode(access)?;
        let kwargs = transform_kwargs(py, location, rotation)?;
        operator_created_object(access, "object", "volume_add", &kwargs)
    })
}

fn get_object_by_name(
    objects: &PyCollection<Object>,
    py: Python<'_>,
    name: &str,
) -> Result<Option<Object>> {
    Ok(objects.get_by_key(py, name)?)
}

pub(super) fn try_from_name(access: SessionAccess<'_, '_>, name: &str) -> Result<Option<Object>> {
    let py = access.checked_python()?;
    let objects = bpy::data(py)?.objects(py)?;
    get_object_by_name(&objects, py, name)
}

pub(super) fn from_name(access: SessionAccess<'_, '_>, name: &str) -> Result<Object> {
    try_from_name(access, name)?
        .ok_or_else(|| BlError::ValueError(format!("There is no object named '{name}'")))
}

pub(super) fn try_from_active(access: SessionAccess<'_, '_>) -> Result<Option<Object>> {
    bpy::context_manifest::active_object(access.checked_python()?)
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "consumes the handle to mirror the public `ObjectExt::delete(self)` contract"
)]
pub(super) fn delete(object: Object, access: SessionAccess<'_, '_>) -> Result<()> {
    let token = context::token_for_access(&object, access)?;
    let py = access.checked_python()?;
    let objects = bpy::data(py)?.objects(py)?;
    let requested_pointer = rna_pointer(object.bind(py).as_any())?;
    // Reject a stale/foreign wrapper before touching any deferred context or evaluated cache. The
    // collection scan uses RNA identity, not the mutable object name.
    if !data_contains_object(&objects, py, requested_pointer, token.session_uid)? {
        return Err(BlError::ValueError(
            "cannot delete object: it is not present in bpy.data.objects".to_owned(),
        ));
    }
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "do_unlink"), true)?;
    // `remove(do_unlink=True)` is irreversible. A Python error can arrive after Blender has
    // removed the ID, so classify both dispatch and postcondition failures structurally.
    let removal = transaction::run("object.delete", |runner| {
        runner.irreversible_step(|| {
            let result = objects.bind(py).call_method(
                intern!(py, "remove"),
                (object.bind(py),),
                Some(&kwargs),
            );
            crate::types::objects::mesh_geometry::invalidate_after_dispatch(result)
                .map(|_| ())
                .map_err(Into::into)
        })?;
        // Deletion is also used with an attached Session-owned document. Preserve the exact
        // epoch check while allowing either Ready ownership kind; `ensure_document_epoch` is
        // intentionally stricter and accepts only Project ownership.
        access.ensure_live()?;
        let actual_epoch = crate::runtime::current_document_epoch()?;
        if actual_epoch != token.document_epoch {
            return Err(BlError::StaleDocument {
                expected_epoch: token.document_epoch,
                actual_epoch: Some(actual_epoch),
            });
        }
        if data_contains_object(&objects, py, requested_pointer, token.session_uid)? {
            return Err(BlError::ValueError(
                "object.remove reported success but the object remains in bpy.data.objects"
                    .to_owned(),
            ));
        }
        Ok(())
    });

    // The removal dispatch was attempted after a successful membership proof. Consume every
    // snapshot referencing the deleted identity; evaluated reservations were poisoned immediately
    // after dispatch, before the postcondition readback above.
    context::clear_mode_context_for_object(token);
    crate::types::objects::physics::invalidate_surface_modifier_owner_for_object(
        token.document_epoch,
        token.session_uid,
    );
    removal
}

pub(super) fn object_type(object: &Object, access: SessionAccess<'_, '_>) -> Result<Object_type> {
    Ok(object.r#type(access.checked_python()?)?)
}

pub(super) fn camera_data(object: &Object, access: SessionAccess<'_, '_>) -> Result<Camera> {
    let py = access.checked_python()?;
    Ok(object
        .data(py)?
        .ok_or_else(|| {
            BlError::ValueError("Object has no data block, so it is not a camera".to_owned())
        })?
        .downcast::<Camera>(py)?)
}

pub(super) fn light_data(object: &Object, access: SessionAccess<'_, '_>) -> Result<Light> {
    let py = access.checked_python()?;
    Ok(object
        .data(py)?
        .ok_or_else(|| {
            BlError::ValueError("Object has no data block, so it is not a light".to_owned())
        })?
        .downcast::<Light>(py)?)
}

pub(super) fn new_collection_instance(
    access: SessionAccess<'_, '_>,
    collection: &Collection,
    location: [f64; 3],
) -> Result<Object> {
    collection_instance(access, collection, location)
}

pub(super) fn new_armature(
    access: SessionAccess<'_, '_>,
    location: [f64; 3],
    rotation: [f64; 3],
) -> Result<Object> {
    armature_object(access, location, rotation)
}

#[cfg(test)]
mod tests {
    use super::{get_object_by_name, with_object_transform_preflight};
    use crate::error::BlError;
    use blr_sys::{PyCollection, bpy::types::Object};
    use pyo3::{ffi::c_str, prelude::*, types::PyDict};
    use std::cell::Cell;
    use std::process::Command;

    #[test]
    fn constructor_transform_validation_precedes_the_side_effect_closure() {
        for invalid in [
            ([f64::NAN, 0.0, 0.0], [0.0; 3]),
            ([0.0; 3], [0.0, f64::INFINITY, 0.0]),
            ([f64::MAX, 0.0, 0.0], [0.0; 3]),
        ] {
            let called = Cell::new(false);
            let error = with_object_transform_preflight("empty_add", invalid.0, invalid.1, || {
                called.set(true);
                Ok(())
            })
            .expect_err("invalid transform must fail preflight");
            assert!(matches!(error, BlError::ValueError(_)));
            assert!(
                !called.get(),
                "invalid input reached the side-effect closure"
            );
        }

        let called = Cell::new(false);
        with_object_transform_preflight("empty_add", [1.0; 3], [0.0; 3], || {
            called.set(true);
            Ok(())
        })
        .expect("finite in-range transform should reach the constructor");
        assert!(called.get());
    }

    #[test]
    fn object_name_lookup_errors_and_absence_do_not_import_bpy() {
        const CHILD: &str = "BLR_OBJECT_LOOKUP_CHILD";
        if std::env::var_os(CHILD).is_some() {
            Python::initialize();
            Python::attach(|py| {
                let audit = PyModule::from_code(
                    py,
                    c_str!("attempts = []\ndef hook(event, args):\n    if event == 'import' and args and (args[0] == 'bpy' or args[0].startswith('bpy.')):\n        attempts.append(args[0])\n        raise RuntimeError('blocked bpy import')\n"),
                    c_str!("lookup_import_guard.py"),
                    c_str!("lookup_import_guard"),
                )
                .unwrap();
                py.import("sys")
                    .unwrap()
                    .call_method1("addaudithook", (audit.getattr("hook").unwrap(),))
                    .unwrap();

                let values = PyDict::new(py);
                let objects =
                    PyCollection::<Object>::__from_obj(values.clone().unbind().into_any());
                assert!(
                    get_object_by_name(&objects, py, "missing")
                        .unwrap()
                        .is_none()
                );

                let failing_lookup = PyModule::from_code(
                    py,
                    c_str!("class BrokenLookup(dict):\n    def __getitem__(self, key):\n        raise RuntimeError('lookup failed')\n"),
                    c_str!("lookup_failure.py"),
                    c_str!("lookup_failure"),
                )
                .unwrap()
                .getattr("BrokenLookup")
                .unwrap()
                .call0()
                .unwrap();
                let objects =
                    PyCollection::<Object>::__from_obj(failing_lookup.unbind().into_any());
                let error = get_object_by_name(&objects, py, "broken")
                    .expect_err("Python lookup failure must propagate");
                assert!(matches!(error, BlError::PyError(_)));
                assert_eq!(audit.getattr("attempts").unwrap().len().unwrap(), 0);
                println!("BLR_LOOKUP_NO_BPY_IMPORT");
            });
            return;
        }

        let executable = std::env::current_exe().unwrap();
        let ordinary = Command::new(&executable)
            .args(["--exact", "types::objects::object::lifecycle::tests::object_name_lookup_errors_and_absence_do_not_import_bpy", "--nocapture"])
            .env(CHILD, "ordinary")
            .output()
            .expect("lookup probe child should run");
        assert!(
            ordinary.status.success(),
            "{}",
            String::from_utf8_lossy(&ordinary.stderr)
        );
        assert!(String::from_utf8_lossy(&ordinary.stdout).contains("BLR_LOOKUP_NO_BPY_IMPORT"));
    }
}
