//! Live force-field round-trip (`#[ignore]`: needs a bpy runtime).
use blr::CollisionSettingsMethods;
use blr::raw::blr_sys::bpy::types::ObjectMethods;
mod common;

use blr::blr_sys::bpy::types::{Modifier, Texture};
use blr::bpy;
use blr::prelude::{
    BlError, BlResult, BlenderSession, CollisionSpec, FieldSettings, FieldSettings_shape,
    FieldSettings_type, FieldSettingsMethods, ForceFieldSpec, Modifier_type, ModifierMethods,
    Object, ObjectExt, ObjectPhysicsExt, ObjectPrimitivesExt, PyObjectBase,
};
use pyo3::intern;
use pyo3::prelude::{Bound, PyAny, Python};
use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods};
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
#[expect(
    clippy::too_many_lines,
    reason = "linear live-Blender scenario reads clearest as one sequence"
)]
fn force_field_round_trip() {
    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py).expect("round-trip operation failed");
        let access = session.access(py).expect("round-trip operation failed");
        let obj =
            Object::new_empty(access, [0.0; 3], [0.0; 3]).expect("round-trip operation failed");
        assert!(
            obj.force_field(access)
                .expect("round-trip operation failed")
                .is_none(),
            "new object must start without an active force field"
        );

        let field = obj
            .set_force_field(
                access,
                &ForceFieldSpec::default()
                    .kind(FieldSettings_type::Wind)
                    .strength(5.0)
                    .distance_max(12.0)
                    .use_max_distance(false),
            )
            .expect("round-trip operation failed");
        assert!(
            matches!(
                field.r#type(py).expect("round-trip operation failed"),
                FieldSettings_type::Wind
            ),
            "initial force-field kind must be Wind"
        );
        assert_eq!(
            field.strength(py).expect("round-trip operation failed"),
            5.0
        );
        assert!(
            !field
                .use_max_distance(py)
                .expect("round-trip operation failed"),
            "initial force field must not use maximum distance"
        );
        assert_eq!(
            field.distance_max(py).expect("round-trip operation failed"),
            12.0
        );
        assert!(
            obj.force_field(access)
                .expect("round-trip operation failed")
                .is_some(),
            "setting the field must activate the force-field role"
        );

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
            .expect("round-trip operation failed");
        assert!(
            matches!(
                updated.r#type(py).expect("round-trip operation failed"),
                FieldSettings_type::Force
            ),
            "updated force-field kind must be Force"
        );
        assert_eq!(
            updated.strength(py).expect("round-trip operation failed"),
            7.0
        );
        assert!(
            updated
                .use_max_distance(py)
                .expect("round-trip operation failed"),
            "updated force field must use maximum distance"
        );
        assert_eq!(
            updated
                .distance_max(py)
                .expect("round-trip operation failed"),
            18.0
        );

        obj.clear_force_field(access)
            .expect("round-trip operation failed");
        assert!(
            matches!(
                obj.field(py)
                    .expect("round-trip operation failed")
                    .expect("field allocation must remain")
                    .r#type(py)
                    .expect("round-trip operation failed"),
                FieldSettings_type::None
            ),
            "clearing the force field must set its retained settings type to None"
        );
        assert!(
            obj.force_field(access)
                .expect("round-trip operation failed")
                .is_none(),
            "clearing the force field must deactivate its role"
        );
    });
}

#[test]
#[ignore = "requires a Blender runtime"]
fn force_field_getter_hides_retained_inactive_settings() {
    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py).expect("inactive-field operation failed");
        let access = session.access(py).expect("inactive-field operation failed");
        let object =
            Object::new_empty(access, [0.0; 3], [0.0; 3]).expect("inactive-field operation failed");

        object
            .set_force_field(access, &ForceFieldSpec::default())
            .expect("inactive-field operation failed");
        object
            .clear_force_field(access)
            .expect("inactive-field operation failed");

        // Blender intentionally retains the shared `Object.pd` allocation after a field is
        // disabled. The ergonomic getter reports the active role, not pointer presence.
        assert!(
            object
                .field(py)
                .expect("inactive-field operation failed")
                .is_some(),
            "inactive force-field settings allocation must remain accessible"
        );
        assert!(
            object
                .force_field(access)
                .expect("inactive-field operation failed")
                .is_none(),
            "inactive field must not be reported as an active force field"
        );
    });
}

#[test]
#[ignore = "requires a Blender runtime"]
fn force_field_surface_modifier_round_trip_owns_exact_modifier() {
    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py).expect("Surface transition failed");
        let access = session.access(py).expect("Surface transition failed");
        let object =
            Object::new_mesh_primitive_cube(access, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3])
                .expect("Surface transition failed");

        object
            .set_force_field(
                access,
                &ForceFieldSpec::default().shape(FieldSettings_shape::Surface),
            )
            .expect("Surface transition failed");
        let surface_before = object
            .modifiers(py)
            .expect("Surface transition failed")
            .iter(py)
            .expect("Surface transition failed")
            .into_iter()
            .find(|modifier| matches!(modifier.r#type(py), Ok(Modifier_type::Surface)))
            .expect("facade-created Surface modifier");
        let pointer_before: usize = surface_before
            .bind(py)
            .call_method0(intern!(py, "as_pointer"))
            .expect("Surface transition failed")
            .extract()
            .expect("Surface transition failed");

        object
            .set_force_field(
                access,
                &ForceFieldSpec::default().shape(FieldSettings_shape::Point),
            )
            .expect("Surface transition failed");
        assert!(
            !object
                .modifiers(py)
                .expect("Surface transition failed")
                .iter(py)
                .expect("Surface transition failed")
                .into_iter()
                .any(|modifier| matches!(modifier.r#type(py), Ok(Modifier_type::Surface))),
            "switching to Point shape must remove the owned Surface modifier"
        );

        object
            .set_force_field(
                access,
                &ForceFieldSpec::default().shape(FieldSettings_shape::Surface),
            )
            .expect("Surface transition failed");
        let surface_after = object
            .modifiers(py)
            .expect("Surface transition failed")
            .iter(py)
            .expect("Surface transition failed")
            .into_iter()
            .find(|modifier| matches!(modifier.r#type(py), Ok(Modifier_type::Surface)))
            .expect("facade-created Surface modifier after reactivation");
        let pointer_after: usize = surface_after
            .bind(py)
            .call_method0(intern!(py, "as_pointer"))
            .expect("Surface transition failed")
            .extract()
            .expect("Surface transition failed");
        assert_ne!(pointer_before, 0);
        assert_ne!(pointer_after, 0);

        object
            .clear_force_field(access)
            .expect("Surface transition failed");
        assert!(
            !object
                .modifiers(py)
                .expect("Surface transition failed")
                .iter(py)
                .expect("Surface transition failed")
                .into_iter()
                .any(|modifier| matches!(modifier.r#type(py), Ok(Modifier_type::Surface))),
            "clearing a Surface field must remove its owned modifier"
        );
        assert!(
            object
                .force_field(access)
                .expect("Surface transition failed")
                .is_none(),
            "clearing a Surface field must deactivate the force-field role"
        );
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
        assert!(
            matches!(field.r#type(py)?, FieldSettings_type::Force),
            "fixture must retain the Force kind before preflight"
        );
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
        assert_eq!(
            users_before, 1,
            "fixture texture must have one user before preflight"
        );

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
        assert!(
            matches!(error, BlError::ValueError(_)),
            "out-of-range seed must be rejected as a value error"
        );

        let restored_field = object
            .field(py)?
            .ok_or_else(|| BlError::ValueError("force-field settings disappeared".to_owned()))?;
        assert!(
            matches!(restored_field.r#type(py)?, FieldSettings_type::Force),
            "preflight failure must preserve the original Force kind"
        );
        assert_eq!(
            restored_field.strength(py)?,
            strength_before,
            "preflight failure must preserve force-field strength"
        );
        assert_eq!(
            restored_field.seed(py)?,
            seed_before,
            "preflight failure must preserve force-field seed"
        );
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
        assert_eq!(
            pointer_after, pointer_before,
            "preflight failure must preserve the assigned texture identity"
        );
        assert_eq!(
            users_after, users_before,
            "preflight failure must preserve texture user count"
        );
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
        assert!(
            matches!(error, BlError::PartialMutation { .. }),
            "setter failure with rollback must report partial mutation"
        );
        assert!(
            error
                .to_string()
                .contains("injected force-field strength setter failure"),
            "reported error must include the injected strength setter failure"
        );

        let restored = object
            .field(py)?
            .ok_or_else(|| BlError::ValueError("force-field settings disappeared".to_owned()))?;
        assert!(
            matches!(restored.r#type(py)?, FieldSettings_type::Force),
            "rollback must restore the original Force kind"
        );
        assert_eq!(
            restored.strength(py)?,
            2.0,
            "rollback must restore the original strength"
        );
        assert_eq!(
            failure_state
                .call_method1(intern!(py, "__getitem__"), ("calls",))?
                .extract::<usize>()?,
            2,
            "injected setter must run once for forward write and once for rollback"
        );
        let observed_values = failure_state
            .call_method1(intern!(py, "__getitem__"), ("values",))?
            .extract::<Vec<f64>>()?;
        assert_eq!(
            observed_values,
            [8.0, 2.0],
            "setter observations must show attempted value followed by restored value"
        );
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
        assert_eq!(
            types,
            ["FORCE", "TEXTURE", "FORCE"],
            "rollback must stage through TEXTURE",
        );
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
        assert!(
            matches!(retained.r#type(py)?, FieldSettings_type::Texture),
            "failed rollback must retain the staged Texture type"
        );

        // The cleared owner record does not block recovery: a new Surface field owns its new
        // modifier and can be cleared again.
        object.set_force_field(
            access,
            &ForceFieldSpec::default().shape(FieldSettings_shape::Surface),
        )?;
        assert_eq!(
            surface_modifier_pointers(&object, py)?.len(),
            1,
            "recovered Surface field must own one modifier"
        );
        object.clear_force_field(access)?;
        let remaining = surface_modifier_pointers(&object, py)?;
        assert!(
            remaining.is_empty(),
            "clearing the recovered field must remove its Surface modifier, got {remaining:?}"
        );
        assert!(
            object.force_field(access)?.is_none(),
            "clearing recovered field must deactivate it"
        );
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
#[expect(
    clippy::too_many_lines,
    reason = "the fixture checks both roles across reactivation and modifier removal"
)]
fn force_field_and_collision_roles_survive_shared_pd_transitions() {
    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py).expect("collision operation failed");
        let access = session.access(py).expect("collision operation failed");
        let object =
            Object::new_mesh_primitive_cube(access, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3])
                .expect("collision operation failed");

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
            .expect("collision operation failed");
        object
            .set_force_field(
                access,
                &ForceFieldSpec::default()
                    .kind(FieldSettings_type::Wind)
                    .strength(4.0),
            )
            .expect("collision operation failed");
        object
            .clear_force_field(access)
            .expect("collision operation failed");

        let collision = object
            .collision_settings(access)
            .expect("collision operation failed")
            .expect("collision role");
        assert!(
            (collision.damping(py).expect("collision property query") - 0.37).abs() < 1e-6,
            "collision damping must survive force-field clearing"
        );
        assert!(
            (collision
                .thickness_outer(py)
                .expect("collision property query")
                - 0.11)
                .abs()
                < 1e-6,
            "outer collision thickness must survive force-field clearing"
        );
        assert!(
            !collision.r#use(py).expect("collision property query"),
            "collision must remain disabled after force-field clearing"
        );
        assert!(
            (collision
                .thickness_inner(py)
                .expect("collision property query")
                - 0.13)
                .abs()
                < 1e-6,
            "inner collision thickness must survive force-field clearing"
        );
        assert!(
            (collision
                .cloth_friction(py)
                .expect("collision property query")
                - 2.7)
                .abs()
                < 1e-6,
            "cloth friction must survive force-field clearing"
        );
        assert!(
            (collision.stickiness(py).expect("collision property query") - 0.21).abs() < 1e-6,
            "collision stickiness must survive force-field clearing"
        );
        assert!(
            (collision
                .permeability(py)
                .expect("collision property query")
                - 0.31)
                .abs()
                < 1e-6,
            "collision permeability must survive force-field clearing"
        );
        assert!(
            object
                .force_field(access)
                .expect("collision operation failed")
                .is_none(),
            "cleared force field must remain inactive while collision is configured"
        );

        object
            .set_force_field(access, &ForceFieldSpec::default().strength(2.0))
            .expect("collision operation failed");
        let collision = object
            .collision_settings(access)
            .expect("collision operation failed")
            .expect("collision role after field reactivation");
        assert!(
            (collision.damping(py).expect("collision property query") - 0.37).abs() < 1e-6,
            "collision damping must survive force-field reactivation"
        );
        assert!(
            (collision
                .thickness_outer(py)
                .expect("collision property query")
                - 0.11)
                .abs()
                < 1e-6,
            "outer collision thickness must survive force-field reactivation"
        );
        assert!(
            !collision.r#use(py).expect("collision property query"),
            "collision must remain disabled after force-field reactivation"
        );
        assert!(
            (collision
                .thickness_inner(py)
                .expect("collision property query")
                - 0.13)
                .abs()
                < 1e-6,
            "inner collision thickness must survive force-field reactivation"
        );
        assert!(
            (collision
                .cloth_friction(py)
                .expect("collision property query")
                - 2.7)
                .abs()
                < 1e-6,
            "cloth friction must survive force-field reactivation"
        );
        assert!(
            (collision.stickiness(py).expect("collision property query") - 0.21).abs() < 1e-6,
            "collision stickiness must survive force-field reactivation"
        );
        assert!(
            (collision
                .permeability(py)
                .expect("collision property query")
                - 0.31)
                .abs()
                < 1e-6,
            "collision permeability must survive force-field reactivation"
        );
        let collision_modifier = object
            .modifiers(py)
            .expect("collision operation failed")
            .iter(py)
            .expect("collision operation failed")
            .into_iter()
            .find(|modifier| matches!(modifier.r#type(py), Ok(Modifier_type::Collision)))
            .expect("collision modifier");
        object
            .remove_modifier(access, &collision_modifier)
            .expect("collision operation failed");

        // Removing collision clears only `pd.deflect`; the field role remains active.
        assert!(
            object
                .collision(py)
                .expect("collision role query")
                .is_some(),
            "collision allocation must remain",
        );
        assert!(
            object
                .collision_settings(access)
                .expect("collision settings query")
                .is_none(),
            "collision role must be inactive",
        );
        let field = object
            .force_field(access)
            .expect("collision operation failed")
            .expect("force-field role");
        assert!(
            matches!(
                field.r#type(py).expect("force-field type query"),
                FieldSettings_type::Force
            ),
            "force-field role must remain active",
        );
        assert_eq!(
            field.strength(py).expect("force-field strength query"),
            2.0,
            "force-field strength must remain 2.0",
        );
    });
}

#[test]
#[ignore = "requires a Blender runtime"]
fn force_field_rejects_surface_removal_and_preserves_pointer() {
    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py).expect("Surface rejection fixture failed");
        let access = session
            .access(py)
            .expect("Surface rejection fixture failed");
        let object =
            Object::new_mesh_primitive_cube(access, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3])
                .expect("Surface rejection fixture failed");
        // Blender's `object.modifier_add` operator does not accept the generated Surface type;
        // create the pre-existing RNA modifier through the collection API instead.
        let surface: Modifier = object
            .modifiers(py)
            .expect("Surface rejection fixture failed")
            .bind(py)
            .call_method1(intern!(py, "new"), ("ForeignSurface", "SURFACE"))
            .expect("Surface rejection fixture failed")
            .extract()
            .expect("Surface rejection fixture failed");
        let surface_pointer = surface
            .bind(py)
            .call_method0(intern!(py, "as_pointer"))
            .expect("Surface rejection fixture failed")
            .extract::<usize>()
            .expect("Surface rejection fixture failed");

        let error = object
            .set_force_field(access, &ForceFieldSpec::default())
            .expect_err("a transition that can remove a pre-existing Surface must be rejected");
        assert!(
            error
                .to_string()
                .contains("foreign or ambiguous Surface modifier"),
            "transition must reject the pre-existing foreign Surface modifier"
        );
        assert!(
            object
                .field(py)
                .expect("Surface rejection fixture failed")
                .is_none(),
            "rejected Surface transition must leave field settings unallocated"
        );
        let surface_after = object
            .modifiers(py)
            .expect("Surface rejection fixture failed")
            .iter(py)
            .expect("Surface rejection fixture failed")
            .into_iter()
            .find(|modifier| matches!(modifier.r#type(py), Ok(Modifier_type::Surface)))
            .expect("pre-existing Surface modifier");
        let surface_after_pointer = surface_after
            .bind(py)
            .call_method0(intern!(py, "as_pointer"))
            .expect("Surface rejection fixture failed")
            .extract::<usize>()
            .expect("Surface rejection fixture failed");
        assert_eq!(surface_after_pointer, surface_pointer);
    });
}

#[test]
#[ignore = "requires a Blender runtime"]
fn force_field_preserves_selected_and_active_objects() {
    use blr::raw::blr_sys::bpy::types::ViewLayerMethods;

    Python::initialize();
    Python::attach(|py| {
        let session =
            BlenderSession::from_attached(py).expect("selection fixture operation failed");
        let access = session
            .access(py)
            .expect("selection fixture operation failed");
        let receiver = Object::new_empty(access, [0.0; 3], [0.0; 3])
            .expect("selection fixture operation failed");
        let other = Object::new_empty(access, [2.0, 0.0, 0.0], [0.0; 3])
            .expect("selection fixture operation failed");
        let view_layer = bpy::context::view_layer(py)
            .expect("selection fixture operation failed")
            .expect("active view layer required");

        let deselect = |object: &Object| {
            let kwargs = PyDict::new(py);
            kwargs
                .set_item(intern!(py, "state"), false)
                .expect("selection fixture operation failed");
            kwargs
                .set_item(intern!(py, "view_layer"), view_layer.bind(py))
                .expect("selection fixture operation failed");
            object
                .bind(py)
                .call_method(intern!(py, "select_set"), (), Some(&kwargs))
                .expect("selection fixture operation failed");
        };
        for selected in
            bpy::context_manifest::selected_objects(py).expect("selection fixture operation failed")
        {
            deselect(&selected);
        }
        let select = |object: &Object| {
            let kwargs = PyDict::new(py);
            kwargs
                .set_item(intern!(py, "state"), true)
                .expect("selection fixture operation failed");
            kwargs
                .set_item(intern!(py, "view_layer"), view_layer.bind(py))
                .expect("selection fixture operation failed");
            object
                .bind(py)
                .call_method(intern!(py, "select_set"), (), Some(&kwargs))
                .expect("selection fixture operation failed");
        };
        select(&receiver);
        select(&other);
        view_layer
            .objects(py)
            .expect("selection fixture operation failed")
            .bind(py)
            .setattr(intern!(py, "active"), other.bind(py))
            .expect("selection fixture operation failed");

        let selected_before = bpy::context_manifest::selected_objects(py)
            .expect("selection fixture operation failed");
        let active_before =
            bpy::context_manifest::active_object(py).expect("selection fixture operation failed");
        receiver
            .set_force_field(access, &ForceFieldSpec::default())
            .expect("selection fixture operation failed");

        let selected_after = bpy::context_manifest::selected_objects(py)
            .expect("selection fixture operation failed");
        assert_eq!(
            selected_after.len(),
            selected_before.len(),
            "force-field creation must preserve selected object count"
        );
        for (before, after) in selected_before.iter().zip(selected_after.iter()) {
            assert!(
                after.bind(py).is(before.bind(py).as_any()),
                "force-field creation must preserve each selected object"
            );
        }
        let active_after =
            bpy::context_manifest::active_object(py).expect("selection fixture operation failed");
        match (active_before, active_after) {
            (Some(before), Some(after)) => assert!(
                after.bind(py).is(before.bind(py).as_any()),
                "force-field creation must preserve the active object"
            ),
            (None, None) => {}
            (before, after) => panic!("active object changed: {before:?} -> {after:?}"),
        }
    });
}

#[test]
#[ignore = "requires a Blender runtime"]
fn force_field_operator_failure_preserves_selected_and_active_objects() {
    use blr::raw::blr_sys::bpy::types::ViewLayerMethods;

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
        common::restore_ops(py, &original_ops)?;
        let error = result.expect_err("injected force-field operator must fail");
        assert!(
            matches!(&error, BlError::PartialMutation { .. }),
            "operator failure after mutation must report partial mutation"
        );
        assert!(
            error
                .to_string()
                .contains("injected force-field toggle failure"),
            "unexpected force-field error: {error}"
        );

        let selected_after = bpy::context_manifest::selected_objects(py)?;
        assert_eq!(
            selected_after.len(),
            selected_before.len(),
            "failed force-field creation must preserve selected object count"
        );
        for (before, after) in selected_before.iter().zip(selected_after.iter()) {
            assert!(
                after.bind(py).is(before.bind(py).as_any()),
                "failed force-field creation must preserve each selected object"
            );
        }
        let active_after = bpy::context_manifest::active_object(py)?;
        match (active_before, active_after) {
            (Some(before), Some(after)) => assert!(
                after.bind(py).is(before.bind(py).as_any()),
                "failed force-field creation must preserve the active object"
            ),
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
