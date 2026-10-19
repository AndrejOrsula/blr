//! Live cloth/collision/soft-body round-trip (`#[ignore]`: needs a bpy runtime).
use blr::prelude::*;
use pyo3::{
    Python, intern,
    types::{PyAnyMethods, PyDict, PyDictMethods},
};
use std::ffi::CString;

#[test]
#[ignore = "requires a Blender runtime"]
#[expect(
    clippy::float_cmp,
    reason = "0.5, 3.0 and 1.5 are exact in f32, so Blender's float storage returns them unchanged"
)]
fn sim_modifiers_round_trip() {
    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py).unwrap();
        let access = session.access(py).unwrap();
        let cloth =
            Object::new_mesh_primitive_cube(access, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3])
                .unwrap();
        let cloth_modifier_count = cloth.modifiers(py).unwrap().len(py).unwrap();
        assert!(cloth.cloth_settings(access).unwrap().is_none());
        let cs = cloth
            .enable_cloth(access, &ClothSpec::default().mass(0.5).quality(7))
            .unwrap();
        assert_eq!(cs.mass(py).unwrap(), 0.5);
        assert_eq!(
            cloth.modifiers(py).unwrap().len(py).unwrap(),
            cloth_modifier_count + 1
        );
        assert!(cloth.cloth_settings(access).unwrap().is_some());

        let col =
            Object::new_mesh_primitive_cube(access, 2.0, true, [3.0, 0.0, 0.0], [0.0; 3], [1.0; 3])
                .unwrap();
        let collision_modifier_count = col.modifiers(py).unwrap().len(py).unwrap();
        let cols = col
            .enable_collision(
                access,
                &CollisionSpec::default()
                    .thickness_outer(0.1)
                    .cloth_friction(3.0),
            )
            .unwrap();
        // `thickness_outer` is a single-precision (f32) RNA property, so `0.1` (not exactly
        // representable in binary) round-trips as `0.10000000149…` widened to f64 — compare with
        // an epsilon rather than for exact equality.
        assert!((cols.thickness_outer(py).unwrap() - 0.1).abs() < 1e-6);
        assert_eq!(cols.cloth_friction(py).unwrap(), 3.0);
        assert_eq!(
            col.modifiers(py).unwrap().len(py).unwrap(),
            collision_modifier_count + 1
        );
        assert!(col.collision_settings(access).unwrap().is_some());

        let soft =
            Object::new_mesh_primitive_cube(access, 2.0, true, [6.0, 0.0, 0.0], [0.0; 3], [1.0; 3])
                .unwrap();
        let soft_body_modifier_count = soft.modifiers(py).unwrap().len(py).unwrap();
        let ss = soft
            .enable_soft_body(access, &SoftBodySpec::default().mass(1.5))
            .unwrap();
        assert_eq!(ss.mass(py).unwrap(), 1.5);
        assert_eq!(
            soft.modifiers(py).unwrap().len(py).unwrap(),
            soft_body_modifier_count + 1
        );
        assert!(soft.soft_body_settings(access).unwrap().is_some());

        let plain =
            Object::new_mesh_primitive_cube(access, 2.0, true, [9.0, 0.0, 0.0], [0.0; 3], [1.0; 3])
                .unwrap();
        assert!(plain.cloth_settings(access).unwrap().is_none());
    });
}

#[test]
#[ignore = "requires a Blender runtime"]
fn failed_soft_body_second_setter_cleans_native_settings() -> BlResult<()> {
    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let session = BlenderSession::from_attached(py)?;
        let access = session.access(py)?;
        let object =
            Object::new_mesh_primitive_cube(access, 1.0, true, [0.0; 3], [0.0; 3], [1.0; 3])?;
        let modifiers_before = object.modifiers(py)?.len(py)?;
        assert!(object.soft_body(py)?.is_none());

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
        let install = CString::new(concat!(
            "def _fail_after_mass_write(self, name, value):\n",
            "    _original_setattr(self, name, value)\n",
            "    if name == 'mass':\n",
            "        raise RuntimeError('injected after mass mutation')\n",
            "_settings_type.__setattr__ = _fail_after_mass_write\n",
        ))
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
        assert_eq!(object.modifiers(py)?.len(py)?, modifiers_before);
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
        let object =
            Object::new_mesh_primitive_cube(access, 1.0, true, [0.0; 3], [0.0; 3], [1.0; 3])?;
        let modifiers_before = object.modifiers(py)?.len(py)?;

        let error = object
            .enable_cloth(access, &ClothSpec::default().mass(f64::NAN))
            .expect_err("invalid cloth mass must fail during preflight");
        assert!(matches!(error, BlError::ValueError(_)));
        let error = object
            .enable_collision(access, &CollisionSpec::default().damping(f64::MAX))
            .expect_err("overflowing collision damping must fail during preflight");
        assert!(matches!(error, BlError::ValueError(_)));
        let error = object
            .enable_soft_body(access, &SoftBodySpec::default().speed(f64::NEG_INFINITY))
            .expect_err("non-finite soft-body speed must fail during preflight");
        assert!(matches!(error, BlError::ValueError(_)));

        assert_eq!(object.modifiers(py)?.len(py)?, modifiers_before);
        assert!(object.field(py)?.is_none());
        assert!(object.soft_body(py)?.is_none());
        Ok(())
    })
    .expect("simulation numeric preflight proof must complete");
}

#[test]
#[ignore = "requires a Blender runtime"]
fn collision_getter_hides_retained_settings_after_modifier_removal() {
    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py).unwrap();
        let access = session.access(py).unwrap();
        let object =
            Object::new_mesh_primitive_cube(access, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3])
                .unwrap();
        object
            .enable_collision(access, &CollisionSpec::default())
            .unwrap();
        let collision_modifier = object
            .modifiers(py)
            .unwrap()
            .iter(py)
            .unwrap()
            .into_iter()
            .find(|modifier| matches!(modifier.r#type(py), Ok(Modifier_type::Collision)))
            .expect("collision modifier");

        object.remove_modifier(access, &collision_modifier).unwrap();

        // `Object.collision` still sees the shared `Object.pd`, but no collision role is active.
        assert!(object.collision(py).unwrap().is_some());
        assert!(object.collision_settings(access).unwrap().is_none());
    });
}
