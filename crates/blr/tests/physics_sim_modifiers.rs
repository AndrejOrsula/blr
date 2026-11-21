//! Live cloth/collision/soft-body round-trip (`#[ignore]`: needs a bpy runtime).
use blr::prelude::{
    BlError, BlResult, BlenderSession, ClothSettingsMethods, ClothSpec, CollisionSettingsMethods,
    CollisionSpec, Modifier_type, Object, ObjectExt, ObjectPhysicsExt, ObjectPrimitivesExt,
    PrimitiveUvs, SoftBodySettingsMethods, SoftBodySpec,
};
use blr::raw::blr_sys::bpy::types::ObjectMethods;
use blr::runtime::SessionAccess;
use pyo3::intern;
use pyo3::prelude::Python;
use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods};
use std::ffi::CString;

#[test]
#[ignore = "requires a Blender runtime"]
fn sim_modifiers_round_trip() {
    Python::initialize();
    Python::attach(|py| {
        let session =
            BlenderSession::from_attached(py).expect("attached Python session must initialize");
        let access = session
            .access(py)
            .expect("attached Python session must provide access");
        let uvs = PrimitiveUvs::Generate;
        let cloth =
            Object::try_new_mesh_primitive_cube(access, 2.0, uvs, [0.0; 3], [0.0; 3], [1.0; 3])
                .expect("cloth test object must be created");
        let cloth_modifier_count = cloth
            .modifiers(py)
            .expect("cloth modifiers must be readable")
            .len(py)
            .expect("cloth modifier count must be readable");
        assert!(
            cloth
                .cloth_settings(access)
                .expect("cloth settings query must succeed")
                .is_none(),
            "cloth settings must be absent before enabling cloth"
        );
        let cloth_settings = cloth
            .enable_cloth(access, &ClothSpec::default().mass(0.5).quality(7))
            .expect("cloth modifier must be enabled");
        assert_cloth_round_trip(py, access, &cloth, cloth_modifier_count, &cloth_settings);

        let collision_object = Object::try_new_mesh_primitive_cube(
            access,
            2.0,
            uvs,
            [3.0, 0.0, 0.0],
            [0.0; 3],
            [1.0; 3],
        )
        .expect("collision test object must be created");
        let collision_modifier_count = collision_object
            .modifiers(py)
            .expect("collision modifiers must be readable")
            .len(py)
            .expect("collision modifier count must be readable");
        let collision_settings = collision_object
            .enable_collision(
                access,
                &CollisionSpec::default()
                    .thickness_outer(0.1)
                    .cloth_friction(3.0),
            )
            .expect("collision modifier must be enabled");
        assert_collision_round_trip(
            py,
            access,
            &collision_object,
            collision_modifier_count,
            &collision_settings,
        );

        let soft = Object::try_new_mesh_primitive_cube(
            access,
            2.0,
            uvs,
            [6.0, 0.0, 0.0],
            [0.0; 3],
            [1.0; 3],
        )
        .expect("soft-body test object must be created");
        let soft_body_modifier_count = soft
            .modifiers(py)
            .expect("soft-body modifiers must be readable")
            .len(py)
            .expect("soft-body modifier count must be readable");
        let soft_body_settings = soft
            .enable_soft_body(access, &SoftBodySpec::default().mass(1.5))
            .expect("soft-body modifier must be enabled");
        assert_soft_body_round_trip(
            py,
            access,
            &soft,
            soft_body_modifier_count,
            &soft_body_settings,
        );

        let plain = Object::try_new_mesh_primitive_cube(
            access,
            2.0,
            uvs,
            [9.0, 0.0, 0.0],
            [0.0; 3],
            [1.0; 3],
        )
        .expect("plain test object must be created");
        assert!(
            plain
                .cloth_settings(access)
                .expect("plain-object cloth settings query must succeed")
                .is_none(),
            "plain object must not have cloth settings"
        );
    });
}

#[allow(
    clippy::float_cmp,
    reason = "0.5, 3.0 and 1.5 are exact in f32, so Blender's float storage returns them unchanged"
)]
fn assert_cloth_round_trip(
    py: Python<'_>,
    access: SessionAccess<'_, '_>,
    cloth: &Object,
    initial_modifier_count: usize,
    settings: &impl ClothSettingsMethods,
) {
    assert_eq!(
        settings.mass(py).expect("cloth mass must be readable"),
        0.5,
        "cloth mass must round-trip"
    );
    assert_eq!(
        cloth
            .modifiers(py)
            .expect("cloth modifiers must be readable")
            .len(py)
            .expect("cloth modifier count must be readable"),
        initial_modifier_count + 1,
        "enabling cloth must add one modifier"
    );
    assert!(
        cloth
            .cloth_settings(access)
            .expect("cloth settings query must succeed")
            .is_some(),
        "enabling cloth must expose cloth settings"
    );
}

#[allow(
    clippy::float_cmp,
    reason = "0.5, 3.0 and 1.5 are exact in f32, so Blender's float storage returns them unchanged"
)]
fn assert_collision_round_trip(
    py: Python<'_>,
    access: SessionAccess<'_, '_>,
    object: &Object,
    initial_modifier_count: usize,
    settings: &impl CollisionSettingsMethods,
) {
    // `thickness_outer` is a single-precision (f32) RNA property, so `0.1` (not exactly
    // representable in binary) round-trips as `0.10000000149…` widened to f64 — compare with
    // an epsilon rather than for exact equality.
    assert!(
        (settings
            .thickness_outer(py)
            .expect("collision thickness must be readable")
            - 0.1)
            .abs()
            < 1e-6,
        "collision thickness must round-trip within f32 precision"
    );
    assert_eq!(
        settings
            .cloth_friction(py)
            .expect("collision cloth friction must be readable"),
        3.0,
        "collision cloth friction must round-trip"
    );
    assert_eq!(
        object
            .modifiers(py)
            .expect("collision modifiers must be readable")
            .len(py)
            .expect("collision modifier count must be readable"),
        initial_modifier_count + 1,
        "enabling collision must add one modifier"
    );
    assert!(
        object
            .collision_settings(access)
            .expect("collision settings query must succeed")
            .is_some(),
        "enabling collision must expose collision settings"
    );
}

#[allow(
    clippy::float_cmp,
    reason = "0.5, 3.0 and 1.5 are exact in f32, so Blender's float storage returns them unchanged"
)]
fn assert_soft_body_round_trip(
    py: Python<'_>,
    access: SessionAccess<'_, '_>,
    object: &Object,
    initial_modifier_count: usize,
    settings: &impl SoftBodySettingsMethods,
) {
    assert_eq!(
        settings.mass(py).expect("soft-body mass must be readable"),
        1.5,
        "soft-body mass must round-trip"
    );
    assert_eq!(
        object
            .modifiers(py)
            .expect("soft-body modifiers must be readable")
            .len(py)
            .expect("soft-body modifier count must be readable"),
        initial_modifier_count + 1,
        "enabling soft body must add one modifier"
    );
    assert!(
        object
            .soft_body_settings(access)
            .expect("soft-body settings query must succeed")
            .is_some(),
        "enabling soft body must expose soft-body settings"
    );
}

#[test]
#[ignore = "requires a Blender runtime"]
fn failed_soft_body_second_setter_cleans_native_settings() -> BlResult<()> {
    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let session = BlenderSession::from_attached(py)?;
        let access = session.access(py)?;
        let object = Object::try_new_mesh_primitive_cube(
            access,
            1.0,
            PrimitiveUvs::Generate,
            [0.0; 3],
            [0.0; 3],
            [1.0; 3],
        )?;
        let modifiers_before = object.modifiers(py)?.len(py)?;
        assert!(
            object.soft_body(py)?.is_none(),
            "soft-body settings must be absent before injection"
        );

        // Blender's RNA setter can be wrapped for this process. Delegate the real mass write,
        // then fail, matching a setter that mutates before reporting an error.
        let bpy = py.import(intern!(py, "bpy"))?;
        let settings_type = bpy
            .getattr(intern!(py, "types"))?
            .getattr(intern!(py, "SoftBodySettings"))?;
        let original_setattr = settings_type.getattr(intern!(py, "__setattr__"))?;
        let globals = PyDict::new(py);
        globals.set_item(intern!(py, "_settings_type"), &settings_type)?;
        globals.set_item(intern!(py, "_original_setattr"), &original_setattr)?;
        let install = CString::new(
            r"def _fail_after_mass_write(self, name, value):
    _original_setattr(self, name, value)
    if name == 'mass':
        raise RuntimeError('injected after mass mutation')
_settings_type.__setattr__ = _fail_after_mass_write
",
        )
        .expect("soft-body setter injection source has no interior NUL");
        py.run(install.as_c_str(), Some(&globals), None)?;

        let result = object.enable_soft_body(access, &SoftBodySpec::default());
        settings_type.setattr(intern!(py, "__setattr__"), &original_setattr)?;

        let error = result.expect_err("injected second soft-body setter must fail");
        assert!(
            matches!(
                &error,
                BlError::PartialMutation {
                    operation: "enable soft-body physics",
                    completed_steps: 2,
                    ..
                }
            ),
            "a setter error after creating the modifier and writing friction is partial: {error}"
        );
        assert!(
            error.to_string().contains("injected after mass mutation"),
            "unexpected injected setter error: {error}"
        );
        assert_eq!(
            object.modifiers(py)?.len(py)?,
            modifiers_before,
            "failed soft-body enablement must restore the modifier count"
        );
        assert!(
            object.soft_body(py)?.is_none(),
            "rollback must remove the native Object.soft_body allocation"
        );
        Ok(())
    })
}

#[test]
#[ignore = "requires a Blender runtime"]
fn invalid_sim_numbers_fail_before_modifier_or_shared_settings_mutation() {
    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let session = BlenderSession::from_attached(py)?;
        let access = session.access(py)?;
        let object = Object::try_new_mesh_primitive_cube(
            access,
            1.0,
            PrimitiveUvs::Generate,
            [0.0; 3],
            [0.0; 3],
            [1.0; 3],
        )?;
        let modifiers_before = object.modifiers(py)?.len(py)?;

        let error = object
            .enable_cloth(access, &ClothSpec::default().mass(f64::NAN))
            .expect_err("invalid cloth mass must fail during preflight");
        assert!(
            matches!(error, BlError::ValueError(_)),
            "invalid cloth mass must return a value error"
        );
        let error = object
            .enable_collision(access, &CollisionSpec::default().damping(f64::MAX))
            .expect_err("overflowing collision damping must fail during preflight");
        assert!(
            matches!(error, BlError::ValueError(_)),
            "overflowing collision damping must return a value error"
        );
        let error = object
            .enable_soft_body(access, &SoftBodySpec::default().speed(f64::NEG_INFINITY))
            .expect_err("non-finite soft-body speed must fail during preflight");
        assert!(
            matches!(error, BlError::ValueError(_)),
            "non-finite soft-body speed must return a value error"
        );

        assert_eq!(
            object.modifiers(py)?.len(py)?,
            modifiers_before,
            "invalid simulation values must not add modifiers"
        );
        assert!(
            object.field(py)?.is_none(),
            "invalid simulation values must not allocate field settings"
        );
        assert!(
            object.soft_body(py)?.is_none(),
            "invalid simulation values must not allocate soft-body settings"
        );
        Ok(())
    })
    .expect("simulation numeric preflight proof must complete");
}

#[test]
#[ignore = "requires a Blender runtime"]
fn collision_getter_hides_retained_settings_after_modifier_removal() {
    use blr::prelude::ModifierMethods;

    Python::initialize();
    Python::attach(|py| {
        let session =
            BlenderSession::from_attached(py).expect("attached Python session must initialize");
        let access = session
            .access(py)
            .expect("attached Python session must provide access");
        let object = Object::try_new_mesh_primitive_cube(
            access,
            2.0,
            PrimitiveUvs::Generate,
            [0.0; 3],
            [0.0; 3],
            [1.0; 3],
        )
        .expect("collision test object must be created");
        object
            .enable_collision(access, &CollisionSpec::default())
            .expect("collision modifier must be enabled");
        let collision_modifier = object
            .modifiers(py)
            .expect("collision modifiers must be readable")
            .iter(py)
            .expect("collision modifier list must be iterable")
            .into_iter()
            .find(|modifier| matches!(modifier.r#type(py), Ok(Modifier_type::Collision)))
            .expect("enabled collision modifier must be present");

        object
            .remove_modifier(access, &collision_modifier)
            .expect("collision modifier must be removable");

        // `Object.collision` still sees the shared `Object.pd`, but no collision role is active.
        assert!(
            object
                .collision(py)
                .expect("shared collision data query must succeed")
                .is_some(),
            "shared collision data must remain after modifier removal"
        );
        assert!(
            object
                .collision_settings(access)
                .expect("active collision settings query must succeed")
                .is_none(),
            "collision settings must be hidden when no collision modifier is active"
        );
    });
}
