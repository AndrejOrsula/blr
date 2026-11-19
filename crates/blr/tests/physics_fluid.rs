//! Live fluid round-trip (`#[ignore]`: needs a bpy runtime).
use blr::prelude::{
    BlenderSession, FluidDomainSettingsMethods, FluidDomainSpec,
    FluidEffectorSettings_effector_type, FluidEffectorSettingsMethods, FluidEffectorSpec,
    FluidFlowSettings_flow_type, FluidFlowSettingsMethods, FluidFlowSpec, Object, ObjectPhysicsExt,
    ObjectPrimitivesExt, PrimitiveUvs,
};
use pyo3::Python;

#[test]
#[ignore = "requires a Blender runtime"]
fn fluid_round_trip() {
    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py).expect("attached Blender session");
        let access = session
            .access(py)
            .expect("session owns attached Python thread");
        let uvs = PrimitiveUvs::Generate;
        let domain =
            Object::new_mesh_primitive_cube(access, 2.0, uvs, [0.0; 3], [0.0; 3], [1.0; 3])
                .expect("create fluid domain mesh");
        assert!(
            domain
                .fluid_domain_settings(access)
                .expect("read initial fluid domain settings")
                .is_none(),
            "new domain mesh starts without fluid domain settings"
        );
        let domain_settings = domain
            .enable_fluid_domain(
                access,
                &FluidDomainSpec::default()
                    .resolution_max(48)
                    .use_noise(true),
            )
            .expect("enable fluid domain");
        assert_eq!(
            domain_settings
                .resolution_max(py)
                .expect("read fluid domain resolution"),
            48,
            "fluid domain keeps its requested resolution"
        );
        assert!(
            domain
                .fluid_domain_settings(access)
                .expect("read enabled fluid domain settings")
                .is_some(),
            "enabling a fluid domain attaches its settings"
        );

        let flow =
            Object::new_mesh_primitive_cube(access, 2.0, uvs, [3.0, 0.0, 0.0], [0.0; 3], [1.0; 3])
                .expect("create fluid flow mesh");
        let flow_settings = flow
            .enable_fluid_flow(
                access,
                &FluidFlowSpec::default().flow_type(FluidFlowSettings_flow_type::Smoke),
            )
            .expect("enable smoke fluid flow");
        assert!(
            matches!(
                flow_settings.flow_type(py).expect("read fluid flow type"),
                FluidFlowSettings_flow_type::Smoke
            ),
            "fluid flow keeps its requested Smoke type"
        );
        assert!(
            flow.fluid_flow_settings(access)
                .expect("read enabled fluid flow settings")
                .is_some(),
            "enabling a fluid flow attaches its settings"
        );

        let effector =
            Object::new_mesh_primitive_cube(access, 2.0, uvs, [6.0, 0.0, 0.0], [0.0; 3], [1.0; 3])
                .expect("create fluid effector mesh");
        assert!(
            effector
                .fluid_effector_settings(access)
                .expect("read initial fluid effector settings")
                .is_none(),
            "new effector mesh starts without fluid effector settings"
        );
        let effector_settings = effector
            .enable_fluid_effector(
                access,
                &FluidEffectorSpec::default()
                    .effector_type(FluidEffectorSettings_effector_type::Collision),
            )
            .expect("enable collision fluid effector");
        assert!(
            matches!(
                effector_settings
                    .effector_type(py)
                    .expect("read fluid effector type"),
                FluidEffectorSettings_effector_type::Collision
            ),
            "fluid effector keeps its requested Collision type"
        );
        assert!(
            effector
                .fluid_effector_settings(access)
                .expect("read enabled fluid effector settings")
                .is_some(),
            "enabling a fluid effector attaches its settings"
        );
    });
}
