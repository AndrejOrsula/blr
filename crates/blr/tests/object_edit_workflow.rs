//! Isolated live-Blender coverage for project-owned object inventory and checked local edits.

use blr::bpy;
use blr::prelude::{
    BlError, BlResult, BlenderSession, Object, Object_rotation_mode, PrimitiveUvs, TempOverride,
};
use blr::project::{
    BlendProject, ObjectEditState, ObjectInventoryScope, ObjectNameSelection, ObjectRotation,
    ObjectTransform, ObjectTransformEdit,
};
use blr::raw::blr_sys::bpy::types::IDMethods;
use blr_sys::PyObjectBase;
use blr_sys::bpy::types::Scene;
use pyo3::intern;
use pyo3::prelude::{Bound, PyAny, PyModule, PyResult, Python};
use pyo3::types::{PyAnyMethods, PyDict, PyType};
use std::collections::BTreeSet;

fn start_project(py: Python<'_>) -> BlResult<(BlenderSession, BlendProject)> {
    let session = BlenderSession::from_attached(py)?;
    let project = BlendProject::empty(&session)?;
    Ok((session, project))
}

fn selected_uids(py: Python<'_>) -> BlResult<BTreeSet<i64>> {
    let mut selected = BTreeSet::new();
    for object in bpy::context_manifest::selected_objects(py)? {
        selected.insert(object.session_uid(py)?);
    }
    Ok(selected)
}

fn active_uid(py: Python<'_>) -> BlResult<Option<i64>> {
    bpy::context_manifest::active_object(py)?
        .as_ref()
        .map(|object| object.session_uid(py).map_err(Into::into))
        .transpose()
}

fn transform_with_location(observed: ObjectTransform, location: [f64; 3]) -> ObjectTransform {
    ObjectTransform {
        location,
        ..observed
    }
}

fn inject_object_setter_failure<'py>(
    py: Python<'py>,
    object: &Bound<'py, PyAny>,
    property: &str,
) -> PyResult<(Bound<'py, PyType>, Bound<'py, PyAny>)> {
    let object_type = object.get_type();
    let original = object_type.getattr(intern!(py, "__setattr__"))?;
    let module = PyModule::from_code(
        py,
        c"def injected(self, name, value):\n    if name == failed_property:\n        raise RuntimeError('injected object setter failure')\n    return original(self, name, value)\n",
        c"blr_object_edit_setter_failure.py",
        c"blr_object_edit_setter_failure",
    )?;
    module.setattr(intern!(py, "original"), &original)?;
    module.setattr(intern!(py, "failed_property"), property)?;
    object_type.setattr(
        intern!(py, "__setattr__"),
        module.getattr(intern!(py, "injected"))?,
    )?;
    Ok((object_type, original))
}

fn inject_object_readback_failure<'py>(
    py: Python<'py>,
    object: &Bound<'py, PyAny>,
    property: &str,
    fail_on_call: usize,
) -> PyResult<(Bound<'py, PyType>, Bound<'py, PyAny>, Bound<'py, PyModule>)> {
    let object_type = object.get_type();
    let original = object_type.getattr(intern!(py, "__getattribute__"))?;
    let module = PyModule::from_code(
        py,
        c"calls = 0\ndef injected(self, name):\n    global calls\n    if name == failed_property:\n        calls += 1\n        if calls == fail_on_call:\n            raise RuntimeError('injected object readback failure')\n    return original(self, name)\n",
        c"blr_object_edit_readback_failure.py",
        c"blr_object_edit_readback_failure",
    )?;
    module.setattr(intern!(py, "original"), &original)?;
    module.setattr(intern!(py, "failed_property"), property)?;
    module.setattr(intern!(py, "fail_on_call"), fail_on_call)?;
    object_type.setattr(
        intern!(py, "__getattribute__"),
        module.getattr(intern!(py, "injected"))?,
    )?;
    Ok((object_type, original, module))
}

fn assert_edit_partial(error: BlError, completed_steps: usize, message: &str) {
    match error {
        BlError::PartialMutation {
            operation: "BlendProject::set_object_transform",
            completed_steps: actual,
            source,
        } => {
            assert_eq!(
                actual, completed_steps,
                "reported completed steps must match the edits applied"
            );
            assert!(source.to_string().contains(message), "{source:?}");
        }
        other => panic!("expected checked edit partial mutation, got {other:?}"),
    }
}

#[test]
#[ignore = "requires live Blender; run this case in its own native test process"]
fn inventories_are_owned_scoped_bounded_and_names_do_not_prove_truncated_uniqueness() -> BlResult<()>
{
    use blr::raw::blr_sys::bpy::types::BlendDataMethods;

    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let (_session, project) = start_project(py)?;
        // A fresh unattached object is present in bpy.data.objects but absent from the scene.
        let data = bpy::data(py)?;
        let object_collection = data.objects(py)?;
        let kwargs = PyDict::new(py);
        let raw_orphan = object_collection.bind(py).call_method(
            intern!(py, "new"),
            ("Edit Data Orphan", py.None()),
            Some(&kwargs),
        )?;
        let _: i64 = raw_orphan.getattr(intern!(py, "session_uid"))?.extract()?;
        let raw_second_orphan = object_collection.bind(py).call_method(
            intern!(py, "new"),
            ("Edit Data Orphan 2", py.None()),
            Some(&kwargs),
        )?;
        let _: i64 = raw_second_orphan
            .getattr(intern!(py, "session_uid"))?
            .extract()?;

        let scene = project.inventory_objects(ObjectInventoryScope::CurrentScene, 4096)?;
        let document = project.inventory_objects(ObjectInventoryScope::Document, 4096)?;
        assert_eq!(scene.scope(), ObjectInventoryScope::CurrentScene);
        assert_eq!(document.scope(), ObjectInventoryScope::Document);
        assert!(scene.is_complete(), "scene inventory is complete");
        assert!(document.is_complete(), "document inventory is complete");
        assert!(
            !scene
                .objects()
                .iter()
                .any(|item| item.name == "Edit Data Orphan"),
            "scene inventory excludes unattached orphan"
        );
        assert!(
            document
                .objects()
                .iter()
                .any(|item| item.name == "Edit Data Orphan"),
            "document inventory includes unattached orphan"
        );
        assert!(
            document.objects().iter().all(|item| !item.name.is_empty()),
            "document inventory object names are nonempty"
        );
        let selected_orphan = match document.select_unique_name("Edit Data Orphan") {
            ObjectNameSelection::Unique(snapshot) => snapshot.selector,
            other => panic!("expected one captured orphan, got {other:?}"),
        };
        let captured_document_objects = document.into_objects();
        assert!(
            captured_document_objects
                .iter()
                .any(|snapshot| snapshot.selector == selected_orphan),
            "captured document inventory retains selected orphan"
        );

        let truncated = project.inventory_objects(ObjectInventoryScope::Document, 1)?;
        assert_eq!(truncated.objects().len(), 1);
        assert!(
            !truncated.is_complete(),
            "factory document has more than one object"
        );
        assert!(
            matches!(
                truncated.select_unique_name(&truncated.objects()[0].name),
                ObjectNameSelection::Incomplete | ObjectNameSelection::Ambiguous
            ),
            "truncated inventory cannot prove name uniqueness"
        );
        assert_eq!(
            truncated.select_unique_name("Edit Name Certainly Missing"),
            ObjectNameSelection::Incomplete
        );
        assert_eq!(truncated.into_objects().len(), 1);
        Ok(())
    })
}

#[test]
#[ignore = "requires live Blender; run this case in its own native test process"]
fn rename_preserves_selector_but_delete_recreate_and_scene_change_do_not_rebind() -> BlResult<()> {
    use blr::ObjectExt;
    use blr::raw::blr_sys::bpy::types::BlendDataMethods;
    use pyo3::types::PyDictMethods;

    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let (session, project) = start_project(py)?;
        let access = session.access(py)?;
        let object = Object::try_new_empty(access, [0.0; 3], [0.0; 3])?;
        object
            .bind(py)
            .setattr(intern!(py, "name"), "Edit Stable Name")?;
        let inventory = project.inventory_objects(ObjectInventoryScope::CurrentScene, 4096)?;
        let selector = match inventory.select_unique_name("Edit Stable Name") {
            ObjectNameSelection::Unique(item) => item.selector,
            other => panic!("expected one current-scene match, got {other:?}"),
        };

        object
            .bind(py)
            .setattr(intern!(py, "name"), "Edit Renamed")?;
        assert_eq!(
            project
                .inspect_object(selector)?
                .expect("renamed object")
                .name,
            "Edit Renamed"
        );
        let old_uid = object.session_uid(py)?;
        object.delete(session.access(py)?)?;
        assert!(
            project.inspect_object(selector)?.is_none(),
            "deleted selector no longer resolves"
        );
        let replacement = Object::try_new_empty(session.access(py)?, [0.0; 3], [0.0; 3])?;
        replacement
            .bind(py)
            .setattr(intern!(py, "name"), "Edit Stable Name")?;
        assert_ne!(replacement.session_uid(py)?, old_uid);
        assert!(
            project.inspect_object(selector)?.is_none(),
            "replacement object does not rebind deleted selector"
        );

        let scene_selector = match project
            .inventory_objects(ObjectInventoryScope::CurrentScene, 4096)?
            .select_unique_name("Edit Stable Name")
        {
            ObjectNameSelection::Unique(item) => item.selector,
            other => panic!("expected one scene selector, got {other:?}"),
        };
        let other_scene = bpy::data(py)?
            .scenes(py)?
            .bind(py)
            .call_method1(intern!(py, "new"), ("Edit Alternate Scene",))?
            .extract::<Scene>()?;
        let overrides = PyDict::new(py);
        overrides.set_item(intern!(py, "scene"), &other_scene)?;
        let mut scene_override = TempOverride::try_new(session.access(py)?, &overrides)?;
        assert!(
            project.inspect_object(scene_selector)?.is_none(),
            "selector does not resolve in alternate scene"
        );
        scene_override.close(session.access(py)?)?;

        let old_document_selector = scene_selector;
        let _replacement_document = BlendProject::empty(&session)?;
        assert!(
            matches!(
                project.inspect_object(old_document_selector),
                Err(BlError::StaleDocument { .. })
            ),
            "selector is stale after document replacement"
        );
        Ok(())
    })
}

#[test]
#[ignore = "requires live Blender; run this case in its own native test process"]
#[expect(
    clippy::too_many_lines,
    reason = "linear live-Blender scenario covers every rotation mode in one sequence"
)]
fn checked_transform_applies_noops_conflicts_and_preserves_context_for_all_rotation_modes()
-> BlResult<()> {
    use blr::ObjectExt;
    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let (session, project) = start_project(py)?;
        let object = Object::try_new_empty(session.access(py)?, [0.0; 3], [0.0; 3])?;
        object
            .bind(py)
            .setattr(intern!(py, "name"), "Edit Edit Target")?;
        let selector = match project
            .inventory_objects(ObjectInventoryScope::CurrentScene, 4096)?
            .select_unique_name("Edit Edit Target")
        {
            ObjectNameSelection::Unique(item) => item.selector,
            other => panic!("expected one object match, got {other:?}"),
        };
        let before_context = (
            selected_uids(py)?,
            active_uid(py)?,
            bpy::context::mode(py)?,
            bpy::context::scene(py)?
                .map(|s| s.session_uid(py))
                .transpose()?,
        );
        let initial = project
            .inspect_object(selector)?
            .expect("object exists")
            .transform;
        // Checked writes target RNA channels directly and ignore UI transform locks.
        object
            .bind(py)
            .setattr(intern!(py, "lock_location"), (true, false, false))?;
        let target = transform_with_location(initial, [2.0, -1.0, 0.5]);
        let edit = ObjectTransformEdit {
            expected: initial,
            target,
        };
        let applied = project
            .set_object_transform(selector, edit)?
            .expect("object exists");
        assert_eq!(applied.state, ObjectEditState::Applied);
        assert_eq!(applied.observed, target);
        assert_eq!(
            object
                .bind(py)
                .getattr(intern!(py, "lock_location"))?
                .extract::<Vec<bool>>()?,
            vec![true, false, false]
        );
        let repeated = project
            .set_object_transform(selector, edit)?
            .expect("object exists");
        assert_eq!(repeated.state, ObjectEditState::Noop);

        let conflicting_target = transform_with_location(initial, [8.0, 0.0, 0.0]);
        let conflict = project
            .set_object_transform(
                selector,
                ObjectTransformEdit {
                    expected: initial,
                    target: conflicting_target,
                },
            )?
            .expect("object exists");
        assert!(
            matches!(conflict.state, ObjectEditState::Conflict { .. }),
            "stale expected transform reports conflict"
        );
        assert_eq!(conflict.observed, target);

        let modes = [
            (
                Object_rotation_mode::Xyz,
                ObjectRotation::EulerXyz([0.125, 0.25, 0.375]),
            ),
            (
                Object_rotation_mode::Xzy,
                ObjectRotation::EulerXzy([0.125, 0.25, 0.375]),
            ),
            (
                Object_rotation_mode::Yxz,
                ObjectRotation::EulerYxz([0.125, 0.25, 0.375]),
            ),
            (
                Object_rotation_mode::Yzx,
                ObjectRotation::EulerYzx([0.125, 0.25, 0.375]),
            ),
            (
                Object_rotation_mode::Zxy,
                ObjectRotation::EulerZxy([0.125, 0.25, 0.375]),
            ),
            (
                Object_rotation_mode::Zyx,
                ObjectRotation::EulerZyx([0.125, 0.25, 0.375]),
            ),
            (
                Object_rotation_mode::Quaternion,
                ObjectRotation::QuaternionWxyz([1.0, 0.0, 0.0, 0.0]),
            ),
            (
                Object_rotation_mode::AxisAngle,
                ObjectRotation::AxisAngle([0.0; 4]),
            ),
        ];
        for (mode, rotation) in modes {
            let observed = project
                .inspect_object(selector)?
                .expect("object exists")
                .transform;
            let target = ObjectTransform {
                rotation_mode: mode,
                rotation,
                ..observed
            };
            let report = project
                .set_object_transform(
                    selector,
                    ObjectTransformEdit {
                        expected: observed,
                        target,
                    },
                )?
                .expect("object exists");
            assert_eq!(report.state, ObjectEditState::Applied);
            assert_eq!(report.observed, target);
        }
        let after_context = (
            selected_uids(py)?,
            active_uid(py)?,
            bpy::context::mode(py)?,
            bpy::context::scene(py)?
                .map(|s| s.session_uid(py))
                .transpose()?,
        );
        assert_eq!(after_context, before_context);
        Ok(())
    })
}

#[test]
#[ignore = "requires live Blender; run this case in its own native test process"]
fn preflight_and_noop_preserve_held_evaluated_mesh_before_setter_invalidation() -> BlResult<()> {
    use blr::{MeshGeometryExt, ObjectExt, ObjectPrimitivesExt};

    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let (session, project) = start_project(py)?;
        let access = session.access(py)?;
        let object = Object::try_new_mesh_primitive_cube(
            access,
            1.0,
            PrimitiveUvs::Generate,
            [0.0; 3],
            [0.0; 3],
            [1.0; 3],
        )?;
        object
            .bind(py)
            .setattr(intern!(py, "name"), "Edit Held Mesh")?;
        let selector = match project
            .inventory_objects(ObjectInventoryScope::CurrentScene, 4096)?
            .select_unique_name("Edit Held Mesh")
        {
            ObjectNameSelection::Unique(item) => item.selector,
            other => panic!("expected one object match, got {other:?}"),
        };
        let before = project
            .inspect_object(selector)?
            .expect("object exists")
            .transform;
        let depsgraph = bpy::evaluated_depsgraph_get(py)?;
        let held = object.evaluated_mesh(access, &depsgraph)?;
        let original_positions = held.positions(access)?;

        let invalid = ObjectTransformEdit {
            expected: before,
            target: ObjectTransform {
                location: [f64::INFINITY, 0.0, 0.0],
                ..before
            },
        };
        assert!(
            matches!(
                project.set_object_transform(selector, invalid),
                Err(BlError::ValueError(_))
            ),
            "infinite transform target is rejected before mutation"
        );
        assert_eq!(held.positions(access)?, original_positions);

        let noop = project
            .set_object_transform(
                selector,
                ObjectTransformEdit {
                    expected: before,
                    target: before,
                },
            )?
            .expect("object exists");
        assert_eq!(noop.state, ObjectEditState::Noop);
        assert_eq!(held.positions(access)?, original_positions);

        let target = transform_with_location(before, [3.0, 0.0, 0.0]);
        let applied = project
            .set_object_transform(
                selector,
                ObjectTransformEdit {
                    expected: before,
                    target,
                },
            )?
            .expect("object exists");
        assert_eq!(applied.state, ObjectEditState::Applied);
        assert!(
            matches!(held.positions(access), Err(BlError::ValueError(_))),
            "held evaluated mesh is invalidated after transform write"
        );
        drop(held);
        Ok(())
    })
}

#[test]
#[ignore = "requires live Blender; run this case in its own native test process"]
fn failed_setter_attempt_is_partial_and_invalidates_held_evaluated_mesh() -> BlResult<()> {
    use blr::{MeshGeometryExt, ObjectExt, ObjectPrimitivesExt};

    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let (session, project) = start_project(py)?;
        let object = Object::try_new_mesh_primitive_cube(
            session.access(py)?,
            1.0,
            PrimitiveUvs::Generate,
            [0.0; 3],
            [0.0; 3],
            [1.0; 3],
        )?;
        object
            .bind(py)
            .setattr(intern!(py, "name"), "Edit Failed Setter Mesh")?;
        let selector = match project
            .inventory_objects(ObjectInventoryScope::CurrentScene, 4096)?
            .select_unique_name("Edit Failed Setter Mesh")
        {
            ObjectNameSelection::Unique(item) => item.selector,
            other => panic!("expected one object match, got {other:?}"),
        };
        let before = project
            .inspect_object(selector)?
            .expect("object exists")
            .transform;
        let held =
            object.evaluated_mesh(session.access(py)?, &bpy::evaluated_depsgraph_get(py)?)?;
        let positions = held.positions(session.access(py)?)?;
        let target = transform_with_location(before, [5.0, 0.0, 0.0]);
        let (object_type, original) =
            inject_object_setter_failure(py, object.bind(py).as_any(), "location")?;
        let result = project.set_object_transform(
            selector,
            ObjectTransformEdit {
                expected: before,
                target,
            },
        );
        object_type.setattr(intern!(py, "__setattr__"), original)?;
        assert_edit_partial(
            result.expect_err("injected location write must fail"),
            0,
            "injected object setter failure",
        );
        assert_eq!(
            project
                .inspect_object(selector)?
                .expect("object remains")
                .transform,
            before
        );
        assert!(
            matches!(
                held.positions(session.access(py)?),
                Err(BlError::ValueError(_))
            ),
            "held evaluated mesh is invalidated after failed write attempt"
        );
        assert!(
            !positions.is_empty(),
            "the evaluated mesh must have exposed positions before invalidation"
        );
        drop(held);
        Ok(())
    })
}

#[test]
#[ignore = "requires live Blender; run this case in its own native test process"]
fn invalid_edits_are_rejected_before_context_or_transform_mutation() -> BlResult<()> {
    use blr::ObjectExt;
    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let (session, project) = start_project(py)?;
        let object = Object::try_new_empty(session.access(py)?, [1.0, 0.0, 0.0], [0.0; 3])?;
        object
            .bind(py)
            .setattr(intern!(py, "name"), "Edit Invalid Edit")?;
        let selector = match project
            .inventory_objects(ObjectInventoryScope::CurrentScene, 4096)?
            .select_unique_name("Edit Invalid Edit")
        {
            ObjectNameSelection::Unique(item) => item.selector,
            other => panic!("expected one object match, got {other:?}"),
        };
        let before = project
            .inspect_object(selector)?
            .expect("object exists")
            .transform;
        let context_before = (selected_uids(py)?, active_uid(py)?);

        let invalid = ObjectTransformEdit {
            expected: before,
            target: ObjectTransform {
                location: [f64::NAN, 0.0, 0.0],
                ..before
            },
        };
        assert!(
            matches!(
                project.set_object_transform(selector, invalid),
                Err(BlError::ValueError(_))
            ),
            "nan transform target is rejected before mutation"
        );
        let invalid_mode = ObjectTransformEdit {
            expected: before,
            target: ObjectTransform {
                rotation: ObjectRotation::EulerXzy([0.0; 3]),
                ..before
            },
        };
        assert!(
            matches!(
                project.set_object_transform(selector, invalid_mode),
                Err(BlError::ValueError(_))
            ),
            "rotation mode mismatch is rejected before mutation"
        );
        assert_eq!(
            project
                .inspect_object(selector)?
                .expect("object exists")
                .transform,
            before
        );
        assert_eq!((selected_uids(py)?, active_uid(py)?), context_before);
        Ok(())
    })
}

#[test]
#[ignore = "requires live Blender; run this case in its own native test process"]
#[allow(
    clippy::float_cmp,
    reason = "f32-representable transform values round-trip unchanged through Blender's RNA storage"
)]
fn injected_setter_failure_reports_production_partial_steps_and_applied_prefix() -> BlResult<()> {
    use blr::ObjectExt;
    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let (session, project) = start_project(py)?;
        let object = Object::try_new_empty(session.access(py)?, [0.0; 3], [0.0; 3])?;
        object
            .bind(py)
            .setattr(intern!(py, "name"), "Edit Setter Failure")?;
        let selector = match project
            .inventory_objects(ObjectInventoryScope::CurrentScene, 4096)?
            .select_unique_name("Edit Setter Failure")
        {
            ObjectNameSelection::Unique(item) => item.selector,
            other => panic!("expected one object match, got {other:?}"),
        };
        let before = project
            .inspect_object(selector)?
            .expect("object exists")
            .transform;
        let target = ObjectTransform {
            location: [1.0, 2.0, 3.0],
            scale: [2.0, 2.0, 2.0],
            ..before
        };
        let (object_type, original) =
            inject_object_setter_failure(py, object.bind(py).as_any(), "scale")?;
        let result = project.set_object_transform(
            selector,
            ObjectTransformEdit {
                expected: before,
                target,
            },
        );
        object_type.setattr(intern!(py, "__setattr__"), original)?;
        assert_edit_partial(
            result.expect_err("injected scale write must fail"),
            1,
            "injected object setter failure",
        );
        let observed = project
            .inspect_object(selector)?
            .expect("object remains")
            .transform;
        assert_eq!(observed.location, target.location);
        assert_eq!(observed.scale, before.scale);
        Ok(())
    })
}

#[test]
#[ignore = "requires live Blender; run this case in its own native test process"]
fn injected_readback_failure_reports_production_partial_steps_and_keeps_target() -> BlResult<()> {
    use blr::ObjectExt;
    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let (session, project) = start_project(py)?;
        let object = Object::try_new_empty(session.access(py)?, [0.0; 3], [0.0; 3])?;
        object
            .bind(py)
            .setattr(intern!(py, "name"), "Edit Readback Failure")?;
        let selector = match project
            .inventory_objects(ObjectInventoryScope::CurrentScene, 4096)?
            .select_unique_name("Edit Readback Failure")
        {
            ObjectNameSelection::Unique(item) => item.selector,
            other => panic!("expected one object match, got {other:?}"),
        };
        let before = project
            .inspect_object(selector)?
            .expect("object exists")
            .transform;
        let target = transform_with_location(before, [4.0, -2.0, 1.0]);
        let (object_type, original, module) =
            inject_object_readback_failure(py, object.bind(py).as_any(), "location", 2)?;
        let result = project.set_object_transform(
            selector,
            ObjectTransformEdit {
                expected: before,
                target,
            },
        );
        object_type.setattr(intern!(py, "__getattribute__"), original)?;
        assert_edit_partial(
            result.expect_err("second location read must fail during exact readback"),
            1,
            "injected object readback failure",
        );
        assert_eq!(module.getattr(intern!(py, "calls"))?.extract::<usize>()?, 2);
        assert_eq!(
            project
                .inspect_object(selector)?
                .expect("object remains")
                .transform,
            target
        );
        Ok(())
    })
}
