//! Live fluid round-trip (`#[ignore]`: needs a bpy runtime).
use blr::prelude::*;
use pyo3::Python;

#[test]
#[ignore = "requires a Blender runtime"]
fn fluid_round_trip() {
    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py).unwrap();
        let access = session.access(py).unwrap();
        let domain =
            Object::new_mesh_primitive_cube(access, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3])
                .unwrap();
        assert!(domain.fluid_domain_settings(access).unwrap().is_none());
        let ds = domain
            .enable_fluid_domain(
                access,
                &FluidDomainSpec::default()
                    .resolution_max(48)
                    .use_noise(true),
            )
            .unwrap();
        assert_eq!(ds.resolution_max(py).unwrap(), 48);
        assert!(domain.fluid_domain_settings(access).unwrap().is_some());

        let flow =
            Object::new_mesh_primitive_cube(access, 2.0, true, [3.0, 0.0, 0.0], [0.0; 3], [1.0; 3])
                .unwrap();
        let fs = flow
            .enable_fluid_flow(
                access,
                &FluidFlowSpec::default().flow_type(FluidFlowSettings_flow_type::Smoke),
            )
            .unwrap();
        assert!(matches!(
            fs.flow_type(py).unwrap(),
            FluidFlowSettings_flow_type::Smoke
        ));
        assert!(flow.fluid_flow_settings(access).unwrap().is_some());

        let effector =
            Object::new_mesh_primitive_cube(access, 2.0, true, [6.0, 0.0, 0.0], [0.0; 3], [1.0; 3])
                .unwrap();
        assert!(effector.fluid_effector_settings(access).unwrap().is_none());
        let es = effector
            .enable_fluid_effector(
                access,
                &FluidEffectorSpec::default()
                    .effector_type(FluidEffectorSettings_effector_type::Collision),
            )
            .unwrap();
        assert!(matches!(
            es.effector_type(py).unwrap(),
            FluidEffectorSettings_effector_type::Collision
        ));
        assert!(effector.fluid_effector_settings(access).unwrap().is_some());
    });
}
