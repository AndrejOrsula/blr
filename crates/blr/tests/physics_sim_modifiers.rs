//! Live cloth/collision/soft-body round-trip (`#[ignore]`: needs a bpy runtime).
use blr::prelude::*;
use pyo3::Python;

#[test]
#[ignore = "requires a Blender runtime"]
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
