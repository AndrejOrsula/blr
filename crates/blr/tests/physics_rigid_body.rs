//! Live rigid-body round-trip (`#[ignore]`: needs a bpy runtime).
use blr::prelude::*;
use pyo3::Python;

#[test]
#[ignore = "requires a Blender runtime"]
fn rigid_body_round_trip() {
    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py).unwrap();
        let access = session.access(py).unwrap();
        let cube = Object::new_mesh_primitive_cube(access, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3])
            .unwrap();

        let rb = cube
            .enable_rigid_body(
                access,
                &RigidBodySpec::default()
                    .kind(RigidBodyObject_type::Passive)
                    .mass(2.0)
                    .friction(0.25),
            )
            .unwrap();
        assert!(matches!(
            rb.r#type(py).unwrap(),
            RigidBodyObject_type::Passive
        ));
        assert_eq!(rb.mass(py).unwrap(), 2.0);
        assert!(cube.rigid_body_object(access).unwrap().is_some());

        let updated = cube
            .enable_rigid_body(
                access,
                &RigidBodySpec::default()
                    .kind(RigidBodyObject_type::Active)
                    .mass(3.0),
            )
            .unwrap();
        assert!(matches!(
            updated.r#type(py).unwrap(),
            RigidBodyObject_type::Active
        ));
        assert_eq!(updated.mass(py).unwrap(), 3.0);

        let other =
            Object::new_mesh_primitive_cube(access, 2.0, true, [3.0, 0.0, 0.0], [0.0; 3], [1.0; 3])
                .unwrap();
        other
            .enable_rigid_body(access, &RigidBodySpec::default())
            .unwrap();
        let con = cube
            .enable_rigid_body_constraint(
                access,
                &RigidBodyConstraintSpec::default().kind(RigidBodyConstraint_type::Hinge),
                &cube,
                &other,
            )
            .unwrap();
        assert!(matches!(
            con.r#type(py).unwrap(),
            RigidBodyConstraint_type::Hinge
        ));
        assert!(cube.rigid_body_constraint_object(access).unwrap().is_some());

        let updated_constraint = cube
            .enable_rigid_body_constraint(
                access,
                &RigidBodyConstraintSpec::default().kind(RigidBodyConstraint_type::Fixed),
                &cube,
                &other,
            )
            .unwrap();
        assert!(matches!(
            updated_constraint.r#type(py).unwrap(),
            RigidBodyConstraint_type::Fixed
        ));

        cube.remove_rigid_body_constraint(access).unwrap();
        assert!(cube.rigid_body_constraint_object(access).unwrap().is_none());
        cube.remove_rigid_body(access).unwrap();
        assert!(cube.rigid_body_object(access).unwrap().is_none());
    });
}
