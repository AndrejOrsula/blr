//! Live particle-system round-trip (`#[ignore]`: needs a bpy runtime).
use blr::prelude::*;
use pyo3::Python;

#[test]
#[ignore = "requires a Blender runtime"]
fn particles_round_trip() {
    Python::initialize();
    Python::attach(|py| {
        let cube =
            Object::new_mesh_primitive_cube(py, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3]).unwrap();
        let system = cube
            .add_particle_system(
                py,
                "Sparks",
                &ParticleSpec::default().count(100).lifetime(60.0),
            )
            .unwrap();
        assert_eq!(system.name(py).unwrap(), "Sparks");
        assert_eq!(system.settings(py).unwrap().count(py).unwrap(), 100);

        assert!(cube.particle_system(py, "Sparks").unwrap().is_some());
        assert!(cube.particle_system(py, "Nope").unwrap().is_none());

        let system = cube.particle_system(py, "Sparks").unwrap().unwrap();
        cube.remove_particle_system(py, &system).unwrap();
        assert!(cube.particle_system(py, "Sparks").unwrap().is_none());
    });
}
