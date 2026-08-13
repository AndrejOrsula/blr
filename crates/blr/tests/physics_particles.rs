//! Live particle-system round-trip (`#[ignore]`: needs a bpy runtime).
use blr::prelude::*;
use pyo3::{types::PyAnyMethods, Python};

#[test]
#[ignore = "requires a Blender runtime"]
fn particles_round_trip() {
    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py).unwrap();
        let access = session.access(py).unwrap();
        let cube = Object::new_mesh_primitive_cube(access, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3])
            .unwrap();
        let system_count = cube.particle_systems(py).unwrap().iter(py).unwrap().len();
        let system = cube
            .add_particle_system(
                access,
                "Sparks",
                &ParticleSpec::default().count(100).lifetime(60.0),
            )
            .unwrap();
        assert_eq!(
            cube.particle_systems(py).unwrap().iter(py).unwrap().len(),
            system_count + 1
        );
        assert_eq!(system.name(py).unwrap(), "Sparks");
        assert_eq!(system.settings(py).unwrap().count(py).unwrap(), 100);

        assert!(cube.particle_system(access, "Sparks").unwrap().is_some());
        assert!(cube.particle_system(access, "Nope").unwrap().is_none());

        let system = cube.particle_system(access, "Sparks").unwrap().unwrap();
        cube.remove_particle_system(access, &system).unwrap();
        assert_eq!(
            cube.particle_systems(py).unwrap().iter(py).unwrap().len(),
            system_count
        );
        assert!(cube.particle_system(access, "Sparks").unwrap().is_none());
    });
}

#[test]
#[ignore = "requires a Blender runtime"]
fn particle_removal_rejects_foreign_same_name_system() {
    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py).unwrap();
        let access = session.access(py).unwrap();
        let _blend = BlendProject::empty(&session).unwrap();
        let receiver =
            Object::new_mesh_primitive_cube(access, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3])
                .unwrap();
        let foreign =
            Object::new_mesh_primitive_cube(access, 2.0, true, [3.0, 0.0, 0.0], [0.0; 3], [1.0; 3])
                .unwrap();
        let local_system = receiver
            .add_particle_system(access, "SharedParticles", &ParticleSpec::default())
            .unwrap();
        let foreign_system = foreign
            .add_particle_system(access, "SharedParticles", &ParticleSpec::default())
            .unwrap();

        assert_eq!(
            local_system.name(py).unwrap(),
            foreign_system.name(py).unwrap(),
            "test precondition: particle systems must share a name"
        );
        assert!(
            receiver
                .remove_particle_system(access, &foreign_system)
                .is_err(),
            "a same-name particle system from another object must be rejected"
        );

        let receiver_systems = receiver.particle_systems(py).unwrap().iter(py).unwrap();
        assert_eq!(receiver_systems.len(), 1);
        let receiver_pointer: usize = receiver_systems[0]
            .bind(py)
            .call_method0("as_pointer")
            .unwrap()
            .extract()
            .unwrap();
        let local_pointer: usize = local_system
            .bind(py)
            .call_method0("as_pointer")
            .unwrap()
            .extract()
            .unwrap();
        assert_eq!(receiver_pointer, local_pointer);
        let foreign_systems = foreign.particle_systems(py).unwrap().iter(py).unwrap();
        assert_eq!(foreign_systems.len(), 1);
        let foreign_collection_pointer: usize = foreign_systems[0]
            .bind(py)
            .call_method0("as_pointer")
            .unwrap()
            .extract()
            .unwrap();
        let foreign_pointer: usize = foreign_system
            .bind(py)
            .call_method0("as_pointer")
            .unwrap()
            .extract()
            .unwrap();
        assert_eq!(foreign_collection_pointer, foreign_pointer);
    });
}
