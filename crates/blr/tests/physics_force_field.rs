//! Live force-field round-trip (`#[ignore]`: needs a bpy runtime).
mod common;

use blr::blr_sys::bpy::types::{Modifier, Texture};
use blr::prelude::*;
use common::restore_ops;
use pyo3::{intern, prelude::*, types::PyDict};
use std::ffi::CString;

fn install_failing_force_field_ops(py: Python<'_>) -> BlResult<Bound<'_, PyAny>> {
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

fn install_failing_strength_setter<'py>(
    py: Python<'py>,
    field: &FieldSettings,
) -> BlResult<(Bound<'py, PyAny>, Bound<'py, PyAny>, Bound<'py, PyAny>)> {
    let rna_type = field.bind(py).get_type().into_any();
    let original_setattr = rna_type.getattr(intern!(py, "__setattr__"))?;
    let globals = PyDict::new(py);
    globals.set_item(intern!(py, "_field_type"), &rna_type)?;
    globals.set_item(intern!(py, "_original_setattr"), &original_setattr)?;
    let code = CString::new(concat!(
        "_failure_state = {'failed': False, 'calls': 0, 'values': []}\n",
        "def _injected_field_setattr(self, name, value):\n",
        "    _original_setattr(self, name, value)\n",
        "    if name == 'strength':\n",
        "        _failure_state['calls'] += 1\n",
        "        _failure_state['values'].append(getattr(self, name))\n",
        "    if name == 'strength' and not _failure_state['failed']:\n",
        "        _failure_state['failed'] = True\n",
        "        raise RuntimeError('injected force-field strength setter failure')\n",
        "_field_type.__setattr__ = _injected_field_setattr\n",
    ))
    .expect("failing strength-setter source has no interior NUL");
    py.run(code.as_c_str(), Some(&globals), None)?;
    let state = globals
        .get_item(intern!(py, "_failure_state"))?
        .ok_or_else(|| BlError::ValueError("force-field injection state missing".to_owned()))?;
    Ok((rna_type, original_setattr, state))
}

/// Fails the first forward `strength` write, then fails the rollback's final non-TEXTURE `type`
/// restore. Rollback first stages the field through TEXTURE, which makes Blender remove the owned
/// Surface modifier; the failed final type restore leaves no replacement modifier.
fn install_failing_surface_rollback_setter<'py>(
    py: Python<'py>,
    field: &FieldSettings,
) -> BlResult<(Bound<'py, PyAny>, Bound<'py, PyAny>, Bound<'py, PyAny>)> {
    let rna_type = field.bind(py).get_type().into_any();
    let original_setattr = rna_type.getattr(intern!(py, "__setattr__"))?;
    let globals = PyDict::new(py);
    globals.set_item(intern!(py, "_field_type"), &rna_type)?;
    globals.set_item(intern!(py, "_original_setattr"), &original_setattr)?;
    let code = CString::new(concat!(
        "_failure_state = {'strength_failed': False, 'type_failed': False, 'types': []}\n",
        "def _injected_field_setattr(self, name, value):\n",
        "    if name == 'type':\n",
        "        _failure_state['types'].append(str(value))\n",
        "        if (_failure_state['strength_failed'] and not _failure_state['type_failed']\n",
        "                and str(value) != 'TEXTURE'):\n",
        "            _failure_state['type_failed'] = True\n",
        "            raise RuntimeError('injected force-field type restore failure')\n",
        "    _original_setattr(self, name, value)\n",
        "    if name == 'strength' and not _failure_state['strength_failed']:\n",
        "        _failure_state['strength_failed'] = True\n",
        "        raise RuntimeError('injected force-field strength setter failure')\n",
        "_field_type.__setattr__ = _injected_field_setattr\n",
    ))
    .expect("failing Surface-rollback setter source has no interior NUL");
    py.run(code.as_c_str(), Some(&globals), None)?;
    let state = globals
        .get_item(intern!(py, "_failure_state"))?
        .ok_or_else(|| BlError::ValueError("force-field injection state missing".to_owned()))?;
    Ok((rna_type, original_setattr, state))
}

fn surface_modifier_pointers(object: &Object, py: Python<'_>) -> BlResult<Vec<usize>> {
    object
        .modifiers(py)?
        .iter(py)?
        .into_iter()
        .filter(|modifier| matches!(modifier.r#type(py), Ok(Modifier_type::Surface)))
        .map(|modifier| {
            Ok(modifier
                .bind(py)
                .call_method0(intern!(py, "as_pointer"))?
                .extract::<usize>()?)
        })
        .collect()
}

#[test]
#[ignore = "requires a Blender runtime"]
#[allow(
    clippy::float_cmp,
    reason = "f32-representable field values round-trip unchanged through Blender"
)]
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
                    .strength(5.0)
                    .distance_max(12.0)
                    .use_max_distance(false),
            )
            .unwrap();
        assert!(matches!(
            field.r#type(py).unwrap(),
            FieldSettings_type::Wind
        ));
        assert_eq!(field.strength(py).unwrap(), 5.0);
        assert!(!field.use_max_distance(py).unwrap());
        assert_eq!(field.distance_max(py).unwrap(), 12.0);
        assert!(obj.force_field(access).unwrap().is_some());

        let updated = obj
            .set_force_field(
                access,
                &ForceFieldSpec::default()
                    .kind(FieldSettings_type::Force)
                    .strength(7.0)
                    .use_max_distance(false)
                    .distance_max(18.0)
                    .use_max_distance(false)
                    .use_max_distance(true),
            )
            .unwrap();
        assert!(matches!(
            updated.r#type(py).unwrap(),
            FieldSettings_type::Force
        ));
        assert_eq!(updated.strength(py).unwrap(), 7.0);
        assert!(updated.use_max_distance(py).unwrap());
        assert_eq!(updated.distance_max(py).unwrap(), 18.0);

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
#[allow(
    clippy::float_cmp,
    reason = "rejected input must leave the stored strength bit-identical"
)]
fn force_field_invalid_seed_is_rejected_before_mutation() {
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
        // Raw/generated RNA can legitimately retain a texture on a non-TEXTURE field.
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

        let strength_before = field.strength(py)?;
        let seed_before = field.seed(py)?;
        let error = object
            .set_force_field(
                access,
                &ForceFieldSpec::default()
                    .kind(FieldSettings_type::Wind)
                    .seed(i64::MAX),
            )
            .expect_err("out-of-range seed must fail during numeric preflight");
        assert!(matches!(error, BlError::ValueError(_)));

        let restored_field = object
            .field(py)?
            .ok_or_else(|| BlError::ValueError("force-field settings disappeared".to_owned()))?;
        assert!(matches!(
            restored_field.r#type(py)?,
            FieldSettings_type::Force
        ));
        assert_eq!(restored_field.strength(py)?, strength_before);
        assert_eq!(restored_field.seed(py)?, seed_before);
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
    .expect("force-field preflight proof must complete");
}

#[test]
#[ignore = "requires a Blender runtime"]
#[allow(
    clippy::float_cmp,
    reason = "rollback must restore the exact prior strength value"
)]
fn force_field_injected_setter_failure_restores_prior_values() {
    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let session = BlenderSession::from_attached(py)?;
        let access = session.access(py)?;
        let object = Object::new_empty(access, [0.0; 3], [0.0; 3])?;
        let field = object.set_force_field(access, &ForceFieldSpec::default().strength(2.0))?;
        let (rna_type, original_setattr, failure_state) =
            install_failing_strength_setter(py, &field)?;

        let result = object.set_force_field(
            access,
            &ForceFieldSpec::default()
                .kind(FieldSettings_type::Wind)
                .strength(8.0),
        );
        rna_type.setattr(intern!(py, "__setattr__"), &original_setattr)?;
        let error = result.expect_err("injected setter failure must be reported");
        assert!(matches!(error, BlError::PartialMutation { .. }));
        assert!(
            error
                .to_string()
                .contains("injected force-field strength setter failure")
        );

        let restored = object
            .field(py)?
            .ok_or_else(|| BlError::ValueError("force-field settings disappeared".to_owned()))?;
        assert!(matches!(restored.r#type(py)?, FieldSettings_type::Force));
        assert_eq!(restored.strength(py)?, 2.0);
        assert_eq!(
            failure_state
                .call_method1(intern!(py, "__getitem__"), ("calls",))?
                .extract::<usize>()?,
            2
        );
        let observed_values = failure_state
            .call_method1(intern!(py, "__getitem__"), ("values",))?
            .extract::<Vec<f64>>()?;
        assert_eq!(observed_values, [8.0, 2.0]);
        Ok(())
    })
    .expect("injected force-field setter rollback proof must complete");
}

#[test]
#[ignore = "requires a Blender runtime"]
fn force_field_surface_rollback_without_replacement_reports_cleanup_error() {
    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let session = BlenderSession::from_attached(py)?;
        let access = session.access(py)?;
        let object =
            Object::new_mesh_primitive_cube(access, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3])?;
        let field = object.set_force_field(
            access,
            &ForceFieldSpec::default()
                .strength(2.0)
                .shape(FieldSettings_shape::Surface),
        )?;
        let owned_before = surface_modifier_pointers(&object, py)?;
        assert_eq!(
            owned_before.len(),
            1,
            "facade must own exactly one Surface modifier"
        );

        let (rna_type, original_setattr, failure_state) =
            install_failing_surface_rollback_setter(py, &field)?;
        let result = object.set_force_field(
            access,
            &ForceFieldSpec::default()
                .strength(8.0)
                .shape(FieldSettings_shape::Surface),
        );
        rna_type.setattr(intern!(py, "__setattr__"), &original_setattr)?;

        // The rollback reached the injected restore failure: forward FORCE, staged TEXTURE, then
        // the failed final FORCE restore.
        let types = failure_state
            .call_method1(intern!(py, "__getitem__"), ("types",))?
            .extract::<Vec<String>>()?;
        assert_eq!(types, ["FORCE", "TEXTURE", "FORCE"]);
        let error = result.expect_err("injected forward and rollback failures must be reported");
        let BlError::PrimaryAndCleanup { primary, cleanup } = &error else {
            panic!("expected primary and cleanup diagnostics, got {error:?}");
        };
        assert!(
            matches!(&**primary, BlError::PartialMutation { .. }),
            "unexpected primary error: {primary:?}"
        );
        assert!(
            primary
                .to_string()
                .contains("injected force-field strength setter failure"),
            "unexpected primary error: {primary}"
        );
        let cleanup = cleanup.to_string();
        assert!(
            cleanup.contains("injected force-field type restore failure"),
            "unexpected cleanup error: {cleanup}"
        );
        assert!(
            cleanup.contains("force-field rollback did not restore its owned Surface modifier"),
            "unexpected cleanup error: {cleanup}"
        );

        // Truthful partial state: the owned modifier is gone and no replacement was claimed.
        let remaining = surface_modifier_pointers(&object, py)?;
        assert!(
            remaining.is_empty(),
            "failed rollback must leave no Surface modifier, got {remaining:?}"
        );
        let retained = object
            .field(py)?
            .ok_or_else(|| BlError::ValueError("force-field settings disappeared".to_owned()))?;
        assert!(matches!(retained.r#type(py)?, FieldSettings_type::Texture));

        // The cleared owner record does not block recovery: a new Surface field owns its new
        // modifier and can be cleared again.
        object.set_force_field(
            access,
            &ForceFieldSpec::default().shape(FieldSettings_shape::Surface),
        )?;
        assert_eq!(surface_modifier_pointers(&object, py)?.len(), 1);
        object.clear_force_field(access)?;
        let remaining = surface_modifier_pointers(&object, py)?;
        assert!(
            remaining.is_empty(),
            "clearing the recovered field must remove its Surface modifier, got {remaining:?}"
        );
        assert!(object.force_field(access)?.is_none());
        Ok(())
    })
    .expect("Surface rollback cleanup proof must complete");
}

#[test]
#[ignore = "requires a Blender runtime"]
#[allow(
    clippy::float_cmp,
    reason = "collision transitions must leave the stored field strength unchanged"
)]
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
            let kwargs = PyDict::new(py);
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
            let kwargs = PyDict::new(py);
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

/// Ownership recorded for a facade-created Surface modifier must not transfer to a user's
/// Surface modifier that Blender allocates at the same address after the owned one was removed
/// outside the facade.
#[test]
#[ignore = "requires a Blender runtime"]
fn force_field_rejects_reused_surface_modifier_pointer() {
    reused_surface_modifier_probe("renamed", |attempt| format!("UserSurface{attempt}"));
}

/// The same, when the user's replacement takes Blender's default name "Surface", which
/// address-and-name ownership could not tell apart.
#[test]
#[ignore = "requires a Blender runtime"]
fn force_field_rejects_reused_surface_modifier_pointer_named_surface() {
    reused_surface_modifier_probe("default name", |_| "Surface".to_owned());
}

/// Removes the facade-owned Surface modifier outside the facade, adds a user Surface modifier
/// named `user_name(attempt)`, and requires a destructive field transition to reject it and keep
/// it. Address reuse is up to Blender's allocator, so up to 32 attempts look for a replacement at
/// the removed modifier's address; the property is asserted on the last replacement either way,
/// and the output records whether reuse was observed.
fn reused_surface_modifier_probe(label: &str, user_name: impl Fn(usize) -> String) {
    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let session = BlenderSession::from_attached(py)?;
        let access = session.access(py)?;
        let object =
            Object::new_mesh_primitive_cube(access, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3])?;
        let modifiers = object.modifiers(py)?;
        let attempts = 32;
        for attempt in 0..attempts {
            object.set_force_field(
                access,
                &ForceFieldSpec::default().shape(FieldSettings_shape::Surface),
            )?;
            let [owned_pointer] = surface_modifier_pointers(&object, py)?[..] else {
                return Err(BlError::ValueError(
                    "expected exactly one facade-created Surface modifier".to_owned(),
                ));
            };
            let owned = modifiers
                .iter(py)?
                .into_iter()
                .find(|modifier| matches!(modifier.r#type(py), Ok(Modifier_type::Surface)))
                .ok_or_else(|| BlError::ValueError("owned Surface modifier missing".to_owned()))?;
            assert_eq!(
                owned.name(py)?,
                "Surface (blr)",
                "the facade marks the modifier it creates"
            );
            modifiers
                .bind(py)
                .call_method1(intern!(py, "remove"), (owned.bind(py),))?;
            drop(owned);

            let name = user_name(attempt);
            let foreign: Modifier = modifiers
                .bind(py)
                .call_method1(intern!(py, "new"), (name.as_str(), "SURFACE"))?
                .extract()?;
            let foreign_pointer: usize = foreign
                .bind(py)
                .call_method0(intern!(py, "as_pointer"))?
                .extract()?;
            let reused = foreign_pointer == owned_pointer;
            if !reused && attempt + 1 < attempts {
                modifiers
                    .bind(py)
                    .call_method1(intern!(py, "remove"), (foreign.bind(py),))?;
                continue;
            }

            let transition = object.set_force_field(
                access,
                &ForceFieldSpec::default().kind(FieldSettings_type::Texture),
            );
            let preserved = surface_modifier_pointers(&object, py)?.contains(&foreign_pointer);
            eprintln!(
                "BLR_LIVE_NOTE: {label} user modifier {name:?}; address reuse observed: {reused} \
                 (attempt {attempt}); transition {transition:?}; preserved: {preserved}"
            );
            let error = transition
                .expect_err("a replacement Surface modifier must not be deleted as facade-owned");
            assert!(
                error
                    .to_string()
                    .contains("foreign or ambiguous Surface modifier"),
                "unexpected rejection: {error}"
            );
            assert!(
                preserved,
                "the rejected transition must keep the user's modifier"
            );
            return Ok(());
        }
        unreachable!("the last attempt always asserts");
    })
    .unwrap_or_else(|error| panic!("{label} Surface replacement probe: {error}"));
}
