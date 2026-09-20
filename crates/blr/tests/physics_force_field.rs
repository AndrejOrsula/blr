//! Live force-field round-trip (`#[ignore]`: needs a bpy runtime).
use blr::blr_sys::bpy::types::{Modifier, Texture};
use blr::prelude::*;
use pyo3::{
    intern,
    prelude::*,
    types::{PyAnyMethods, PyDict, PyDictMethods},
};
use std::ffi::CString;

fn install_failing_force_field_ops<'py>(py: Python<'py>) -> BlResult<Bound<'py, PyAny>> {
    let bpy = py.import(intern!(py, "bpy"))?;
    let original_ops = bpy.getattr(intern!(py, "ops"))?;
    let globals = PyDict::new(py);
    globals.set_item(intern!(py, "_original_ops"), &original_ops)?;
    let code = CString::new(concat!(
        "import bpy\n",
        "class FailingForceFieldObjectOps:\n",
        "    def __init__(self, original):\n",
        "        self.original = original\n",
        "    def forcefield_toggle(self, **kwargs):\n",
        "        raise RuntimeError('injected force-field toggle failure')\n",
        "    def __getattr__(self, name):\n",
        "        return getattr(self.original, name)\n",
        "class FailingForceFieldOps:\n",
        "    def __init__(self, original):\n",
        "        self.original = original\n",
        "        self.object = FailingForceFieldObjectOps(original.object)\n",
        "    def __getattr__(self, name):\n",
        "        return getattr(self.original, name)\n",
        "bpy.ops = FailingForceFieldOps(_original_ops)\n",
    ))
    .expect("failing force-field operator source has no interior NUL");
    py.run(code.as_c_str(), Some(&globals), None)?;
    Ok(original_ops)
}

fn restore_ops(py: Python<'_>, original_ops: &Bound<'_, PyAny>) -> BlResult<()> {
    py.import(intern!(py, "bpy"))?
        .setattr(intern!(py, "ops"), original_ops)?;
    Ok(())
}

#[test]
#[ignore = "requires a Blender runtime"]
fn force_field_round_trip() {
    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py).unwrap();
        let access = session.access(py).unwrap();
        let obj = Object::new_empty(access, [0.0; 3], [0.0; 3]).unwrap();
        assert!(obj.force_field(access).unwrap().is_none());

        let field = obj
            .set_force_field(
                access,
                &ForceFieldSpec::default()
                    .kind(FieldSettings_type::Wind)
                    .strength(5.0),
            )
            .unwrap();
        assert!(matches!(
            field.r#type(py).unwrap(),
            FieldSettings_type::Wind
        ));
        assert_eq!(field.strength(py).unwrap(), 5.0);
        assert!(obj.force_field(access).unwrap().is_some());

        let updated = obj
            .set_force_field(
                access,
                &ForceFieldSpec::default()
                    .kind(FieldSettings_type::Force)
                    .strength(7.0),
            )
            .unwrap();
        assert!(matches!(
            updated.r#type(py).unwrap(),
            FieldSettings_type::Force
        ));
        assert_eq!(updated.strength(py).unwrap(), 7.0);

        obj.clear_force_field(access).unwrap();
        assert!(matches!(
            obj.field(py).unwrap().unwrap().r#type(py).unwrap(),
            FieldSettings_type::None
        ));
        assert!(obj.force_field(access).unwrap().is_none());
    });
}

#[test]
#[ignore = "requires a Blender runtime"]
fn force_field_getter_hides_retained_inactive_settings() {
    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py).unwrap();
        let access = session.access(py).unwrap();
        let object = Object::new_empty(access, [0.0; 3], [0.0; 3]).unwrap();

        object
            .set_force_field(access, &ForceFieldSpec::default())
            .unwrap();
        object.clear_force_field(access).unwrap();

        // Blender intentionally retains the shared `Object.pd` allocation after a field is
        // disabled. The ergonomic getter reports the active role, not pointer presence.
        assert!(object.field(py).unwrap().is_some());
        assert!(object.force_field(access).unwrap().is_none());
    });
}

#[test]
#[ignore = "requires a Blender runtime"]
fn force_field_surface_modifier_round_trip_owns_exact_modifier() {
    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py).unwrap();
        let access = session.access(py).unwrap();
        let object =
            Object::new_mesh_primitive_cube(access, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3])
                .unwrap();

        object
            .set_force_field(
                access,
                &ForceFieldSpec::default().shape(FieldSettings_shape::Surface),
            )
            .unwrap();
        let surface_before = object
            .modifiers(py)
            .unwrap()
            .iter(py)
            .unwrap()
            .into_iter()
            .find(|modifier| matches!(modifier.r#type(py), Ok(Modifier_type::Surface)))
            .expect("facade-created Surface modifier");
        let pointer_before: usize = surface_before
            .bind(py)
            .call_method0(intern!(py, "as_pointer"))
            .unwrap()
            .extract()
            .unwrap();

        object
            .set_force_field(
                access,
                &ForceFieldSpec::default().shape(FieldSettings_shape::Point),
            )
            .unwrap();
        assert!(
            !object
                .modifiers(py)
                .unwrap()
                .iter(py)
                .unwrap()
                .into_iter()
                .any(|modifier| matches!(modifier.r#type(py), Ok(Modifier_type::Surface)))
        );

        object
            .set_force_field(
                access,
                &ForceFieldSpec::default().shape(FieldSettings_shape::Surface),
            )
            .unwrap();
        let surface_after = object
            .modifiers(py)
            .unwrap()
            .iter(py)
            .unwrap()
            .into_iter()
            .find(|modifier| matches!(modifier.r#type(py), Ok(Modifier_type::Surface)))
            .expect("facade-created Surface modifier after reactivation");
        let pointer_after: usize = surface_after
            .bind(py)
            .call_method0(intern!(py, "as_pointer"))
            .unwrap()
            .extract()
            .unwrap();
        assert_ne!(pointer_before, 0);
        assert_ne!(pointer_after, 0);

        object.clear_force_field(access).unwrap();
        assert!(
            !object
                .modifiers(py)
                .unwrap()
                .iter(py)
                .unwrap()
                .into_iter()
                .any(|modifier| matches!(modifier.r#type(py), Ok(Modifier_type::Surface)))
        );
        assert!(object.force_field(access).unwrap().is_none());
    });
}

#[test]
#[ignore = "requires a Blender runtime"]
fn force_field_texture_users_restore_after_late_setter_failure() {
    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let session = BlenderSession::from_attached(py)?;
        let access = session.access(py)?;
        let object =
            Object::new_mesh_primitive_cube(access, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3])?;
        object.set_force_field(
            access,
            &ForceFieldSpec::default().kind(FieldSettings_type::Texture),
        )?;

        let data = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?;
        let textures = data.getattr(intern!(py, "textures"))?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "type"), "CLOUDS")?;
        let texture: Texture = textures
            .call_method(
                intern!(py, "new"),
                ("ForceFieldRollbackTexture",),
                Some(&kwargs),
            )?
            .extract()?;
        let field = object
            .field(py)?
            .ok_or_else(|| BlError::ValueError("force-field settings missing".to_owned()))?;
        // Raw/generated RNA can legitimately retain a texture on a non-TEXTURE field. The safe
        // facade must restore this state after a later setter failure as well.
        field.set_texture(py, Some(texture))?;
        field.set_type(py, &FieldSettings_type::Force)?;
        assert!(matches!(field.r#type(py)?, FieldSettings_type::Force));
        let texture_before = field
            .texture(py)?
            .ok_or_else(|| BlError::ValueError("texture assignment did not stick".to_owned()))?;
        let pointer_before = texture_before
            .bind(py)
            .call_method0(intern!(py, "as_pointer"))?
            .extract::<usize>()?;
        let users_before = texture_before
            .bind(py)
            .getattr(intern!(py, "users"))?
            .extract::<i32>()?;
        assert_eq!(users_before, 1);

        // `seed` is range-checked by Blender after the preceding type/strength writes. Those
        // writes can defer releasing a texture, so this exercises the actual RNA rollback path.
        let error = object
            .set_force_field(
                access,
                &ForceFieldSpec::default()
                    .kind(FieldSettings_type::Wind)
                    .seed(i64::MAX),
            )
            .expect_err("out-of-range seed must fail after dispatch");
        assert!(matches!(error, BlError::PartialMutation { .. }));

        let restored_field = object
            .field(py)?
            .ok_or_else(|| BlError::ValueError("force-field settings disappeared".to_owned()))?;
        assert!(matches!(
            restored_field.r#type(py)?,
            FieldSettings_type::Force
        ));
        let restored_texture = restored_field
            .texture(py)?
            .ok_or_else(|| BlError::ValueError("texture rollback lost pointer".to_owned()))?;
        let pointer_after = restored_texture
            .bind(py)
            .call_method0(intern!(py, "as_pointer"))?
            .extract::<usize>()?;
        let users_after = restored_texture
            .bind(py)
            .getattr(intern!(py, "users"))?
            .extract::<i32>()?;
        assert_eq!(pointer_after, pointer_before);
        assert_eq!(users_after, users_before);
        Ok(())
    })
    .expect("texture user-count rollback proof must complete");
}

#[test]
#[ignore = "requires a Blender runtime"]
fn force_field_and_collision_roles_survive_shared_pd_transitions() {
    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py).unwrap();
        let access = session.access(py).unwrap();
        let object =
            Object::new_mesh_primitive_cube(access, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3])
                .unwrap();

        object
            .enable_collision(
                access,
                &CollisionSpec::default()
                    .enabled(false)
                    .damping(0.37)
                    .thickness_outer(0.11)
                    .thickness_inner(0.13)
                    .cloth_friction(2.7)
                    .stickiness(0.21)
                    .permeability(0.31),
            )
            .unwrap();
        object
            .set_force_field(
                access,
                &ForceFieldSpec::default()
                    .kind(FieldSettings_type::Wind)
                    .strength(4.0),
            )
            .unwrap();
        object.clear_force_field(access).unwrap();

        let collision = object
            .collision_settings(access)
            .unwrap()
            .expect("collision role");
        assert!((collision.damping(py).unwrap() - 0.37).abs() < 1e-6);
        assert!((collision.thickness_outer(py).unwrap() - 0.11).abs() < 1e-6);
        assert!(!collision.r#use(py).unwrap());
        assert!((collision.thickness_inner(py).unwrap() - 0.13).abs() < 1e-6);
        assert!((collision.cloth_friction(py).unwrap() - 2.7).abs() < 1e-6);
        assert!((collision.stickiness(py).unwrap() - 0.21).abs() < 1e-6);
        assert!((collision.permeability(py).unwrap() - 0.31).abs() < 1e-6);
        assert!(object.force_field(access).unwrap().is_none());

        object
            .set_force_field(access, &ForceFieldSpec::default().strength(2.0))
            .unwrap();
        let collision = object
            .collision_settings(access)
            .unwrap()
            .expect("collision role after field reactivation");
        assert!((collision.damping(py).unwrap() - 0.37).abs() < 1e-6);
        assert!((collision.thickness_outer(py).unwrap() - 0.11).abs() < 1e-6);
        assert!(!collision.r#use(py).unwrap());
        assert!((collision.thickness_inner(py).unwrap() - 0.13).abs() < 1e-6);
        assert!((collision.cloth_friction(py).unwrap() - 2.7).abs() < 1e-6);
        assert!((collision.stickiness(py).unwrap() - 0.21).abs() < 1e-6);
        assert!((collision.permeability(py).unwrap() - 0.31).abs() < 1e-6);
        let collision_modifier = object
            .modifiers(py)
            .unwrap()
            .iter(py)
            .unwrap()
            .into_iter()
            .find(|modifier| matches!(modifier.r#type(py), Ok(Modifier_type::Collision)))
            .expect("collision modifier");
        object.remove_modifier(access, &collision_modifier).unwrap();

        // Removing collision clears only `pd.deflect`; the field role remains active.
        assert!(object.collision(py).unwrap().is_some());
        assert!(object.collision_settings(access).unwrap().is_none());
        let field = object
            .force_field(access)
            .unwrap()
            .expect("force-field role");
        assert!(matches!(
            field.r#type(py).unwrap(),
            FieldSettings_type::Force
        ));
        assert_eq!(field.strength(py).unwrap(), 2.0);
    });
}

#[test]
#[ignore = "requires a Blender runtime"]
fn force_field_rejects_surface_removal_and_preserves_pointer() {
    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py).unwrap();
        let access = session.access(py).unwrap();
        let object =
            Object::new_mesh_primitive_cube(access, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3])
                .unwrap();
        // Blender's `object.modifier_add` operator does not accept the generated Surface type;
        // create the pre-existing RNA modifier through the collection API instead.
        let surface: Modifier = object
            .modifiers(py)
            .unwrap()
            .bind(py)
            .call_method1(intern!(py, "new"), ("ForeignSurface", "SURFACE"))
            .unwrap()
            .extract()
            .unwrap();
        let surface_pointer = surface
            .bind(py)
            .call_method0(intern!(py, "as_pointer"))
            .unwrap()
            .extract::<usize>()
            .unwrap();

        let error = object
            .set_force_field(access, &ForceFieldSpec::default())
            .expect_err("a transition that can remove a pre-existing Surface must be rejected");
        assert!(
            error
                .to_string()
                .contains("foreign or ambiguous Surface modifier")
        );
        assert!(object.field(py).unwrap().is_none());
        let surface_after = object
            .modifiers(py)
            .unwrap()
            .iter(py)
            .unwrap()
            .into_iter()
            .find(|modifier| matches!(modifier.r#type(py), Ok(Modifier_type::Surface)))
            .expect("pre-existing Surface modifier");
        let surface_after_pointer = surface_after
            .bind(py)
            .call_method0(intern!(py, "as_pointer"))
            .unwrap()
            .extract::<usize>()
            .unwrap();
        assert_eq!(surface_after_pointer, surface_pointer);
    });
}

#[test]
#[ignore = "requires a Blender runtime"]
fn force_field_preserves_selected_and_active_objects() {
    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py).unwrap();
        let access = session.access(py).unwrap();
        let receiver = Object::new_empty(access, [0.0; 3], [0.0; 3]).unwrap();
        let other = Object::new_empty(access, [2.0, 0.0, 0.0], [0.0; 3]).unwrap();
        let view_layer = bpy::context::view_layer(py).unwrap().unwrap();

        let deselect = |object: &Object| {
            let kwargs = pyo3::types::PyDict::new(py);
            kwargs.set_item(intern!(py, "state"), false).unwrap();
            kwargs
                .set_item(intern!(py, "view_layer"), view_layer.bind(py))
                .unwrap();
            object
                .bind(py)
                .call_method(intern!(py, "select_set"), (), Some(&kwargs))
                .unwrap();
        };
        for selected in bpy::context_manifest::selected_objects(py).unwrap() {
            deselect(&selected);
        }
        let select = |object: &Object| {
            let kwargs = pyo3::types::PyDict::new(py);
            kwargs.set_item(intern!(py, "state"), true).unwrap();
            kwargs
                .set_item(intern!(py, "view_layer"), view_layer.bind(py))
                .unwrap();
            object
                .bind(py)
                .call_method(intern!(py, "select_set"), (), Some(&kwargs))
                .unwrap();
        };
        select(&receiver);
        select(&other);
        view_layer
            .objects(py)
            .unwrap()
            .bind(py)
            .setattr(intern!(py, "active"), other.bind(py))
            .unwrap();

        let selected_before = bpy::context_manifest::selected_objects(py).unwrap();
        let active_before = bpy::context_manifest::active_object(py).unwrap();
        receiver
            .set_force_field(access, &ForceFieldSpec::default())
            .unwrap();

        let selected_after = bpy::context_manifest::selected_objects(py).unwrap();
        assert_eq!(selected_after.len(), selected_before.len());
        for (before, after) in selected_before.iter().zip(selected_after.iter()) {
            assert!(after.bind(py).is(before.bind(py).as_any()));
        }
        let active_after = bpy::context_manifest::active_object(py).unwrap();
        match (active_before, active_after) {
            (Some(before), Some(after)) => assert!(after.bind(py).is(before.bind(py).as_any())),
            (None, None) => {}
            (before, after) => panic!("active object changed: {before:?} -> {after:?}"),
        }
    });
}

#[test]
#[ignore = "requires a Blender runtime"]
fn force_field_operator_failure_preserves_selected_and_active_objects() {
    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let session = BlenderSession::from_attached(py)?;
        let access = session.access(py)?;
        let receiver = Object::new_empty(access, [0.0; 3], [0.0; 3])?;
        let other = Object::new_empty(access, [2.0, 0.0, 0.0], [0.0; 3])?;
        let view_layer = bpy::context::view_layer(py)?
            .ok_or_else(|| BlError::ValueError("test requires an active view layer".to_owned()))?;

        for selected in bpy::context_manifest::selected_objects(py)? {
            selected
                .bind(py)
                .call_method1(intern!(py, "select_set"), (false,))?;
        }
        receiver
            .bind(py)
            .call_method1(intern!(py, "select_set"), (true,))?;
        other
            .bind(py)
            .call_method1(intern!(py, "select_set"), (true,))?;
        view_layer
            .objects(py)?
            .bind(py)
            .setattr(intern!(py, "active"), other.bind(py))?;

        let selected_before = bpy::context_manifest::selected_objects(py)?;
        let active_before = bpy::context_manifest::active_object(py)?;
        let original_ops = install_failing_force_field_ops(py)?;
        let result = receiver.set_force_field(access, &ForceFieldSpec::default());
        restore_ops(py, &original_ops)?;
        let error = result.expect_err("injected force-field operator must fail");
        assert!(matches!(&error, BlError::PartialMutation { .. }));
        assert!(
            error
                .to_string()
                .contains("injected force-field toggle failure"),
            "unexpected force-field error: {error}"
        );

        let selected_after = bpy::context_manifest::selected_objects(py)?;
        assert_eq!(selected_after.len(), selected_before.len());
        for (before, after) in selected_before.iter().zip(selected_after.iter()) {
            assert!(after.bind(py).is(before.bind(py).as_any()));
        }
        let active_after = bpy::context_manifest::active_object(py)?;
        match (active_before, active_after) {
            (Some(before), Some(after)) => assert!(after.bind(py).is(before.bind(py).as_any())),
            (None, None) => {}
            (before, after) => panic!("active object changed: {before:?} -> {after:?}"),
        }
        Ok(())
    })
    .expect("injected force-field context regression must complete");
}
