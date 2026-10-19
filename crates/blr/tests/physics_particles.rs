//! Live particle-system round-trip (`#[ignore]`: needs a bpy runtime).
use blr::prelude::*;
use pyo3::{intern, prelude::*, types::PyDict};
use std::ffi::CString;

fn rna_pointer(value: &Bound<'_, PyAny>) -> BlResult<usize> {
    Ok(value
        .call_method0(intern!(value.py(), "as_pointer"))?
        .extract()?)
}

fn install_failing_particle_ops(
    py: Python<'_>,
    mutate_add: bool,
    fail_remove: bool,
) -> BlResult<Bound<'_, PyAny>> {
    let bpy = py.import(intern!(py, "bpy"))?;
    let original_ops = bpy.getattr(intern!(py, "ops"))?;
    let globals = PyDict::new(py);
    globals.set_item(intern!(py, "bpy"), &bpy)?;
    globals.set_item(intern!(py, "_original_ops"), &original_ops)?;
    globals.set_item(intern!(py, "_mutate_add"), mutate_add)?;
    globals.set_item(intern!(py, "_fail_remove"), fail_remove)?;
    let code = CString::new(concat!(
        "class FailingObjectOps:\n",
        "    def __init__(self, original):\n",
        "        self.original = original\n",
        "    def particle_system_add(self, **kwargs):\n",
        "        if _mutate_add:\n",
        "            self.original.particle_system_add(**kwargs)\n",
        "        raise RuntimeError('injected particle_system_add failure')\n",
        "    def particle_system_remove(self, **kwargs):\n",
        "        if _fail_remove:\n",
        "            raise RuntimeError('injected particle_system_remove failure')\n",
        "        return self.original.particle_system_remove(**kwargs)\n",
        "    def __getattr__(self, name):\n",
        "        return getattr(self.original, name)\n",
        "class FailingOps:\n",
        "    def __init__(self, original):\n",
        "        self.original = original\n",
        "        self.object = FailingObjectOps(original.object)\n",
        "    def __getattr__(self, name):\n",
        "        return getattr(self.original, name)\n",
        "bpy.ops = FailingOps(_original_ops)\n",
    ))
    .expect("failing particle operator source has no interior NUL");
    py.run(code.as_c_str(), Some(&globals), None)?;
    Ok(original_ops)
}

fn restore_ops(py: Python<'_>, original_ops: &Bound<'_, PyAny>) -> BlResult<()> {
    py.import(intern!(py, "bpy"))?
        .setattr(intern!(py, "ops"), original_ops)?;
    Ok(())
}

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
fn invalid_particle_numbers_fail_before_particle_creation() {
    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let session = BlenderSession::from_attached(py)?;
        let access = session.access(py)?;
        let object = Object::new_empty(access, [0.0; 3], [0.0; 3])?;

        let error = object
            .add_particle_system(
                access,
                "InvalidParticles",
                &ParticleSpec::default().count(i64::MAX),
            )
            .expect_err("invalid particle count must fail during preflight");
        assert!(matches!(error, BlError::ValueError(_)));
        assert!(object.particle_systems(py)?.iter(py)?.is_empty());
        Ok(())
    })
    .expect("particle numeric preflight proof must complete");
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

#[test]
#[ignore = "requires a live bpy runtime"]
fn failed_particle_add_cleans_only_the_exact_new_identity() -> BlResult<()> {
    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let session = BlenderSession::from_attached(py)?;
        let _blend = BlendProject::empty(&session)?;
        let access = session.access(py)?;
        let receiver =
            Object::new_mesh_primitive_cube(access, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3])?;
        let foreign = Object::new_mesh_primitive_cube(
            access,
            2.0,
            true,
            [3.0, 0.0, 0.0],
            [0.0; 3],
            [1.0; 3],
        )?;
        let receiver_system =
            receiver.add_particle_system(access, "Receiver", &ParticleSpec::default().count(10))?;
        let foreign_system =
            foreign.add_particle_system(access, "Foreign", &ParticleSpec::default().count(10))?;
        let receiver_pointer = rna_pointer(receiver_system.bind(py).as_any())?;
        let foreign_pointer = rna_pointer(foreign_system.bind(py).as_any())?;

        let original_ops = install_failing_particle_ops(py, true, false)?;
        let result =
            receiver.add_particle_system(access, "ShouldNotRemain", &ParticleSpec::default());
        restore_ops(py, &original_ops)?;
        let error = result.expect_err("injected particle add must fail");
        assert!(
            matches!(
                &error,
                BlError::PartialMutation { .. } | BlError::PrimaryAndCleanup { .. }
            ),
            "a post-dispatch particle failure must be structural: {error}"
        );
        assert!(
            error
                .to_string()
                .contains("injected particle_system_add failure")
        );

        let receiver_systems = receiver.particle_systems(py)?.iter(py)?;
        assert_eq!(receiver_systems.len(), 1);
        assert_eq!(
            rna_pointer(receiver_systems[0].bind(py).as_any())?,
            receiver_pointer
        );
        let foreign_systems = foreign.particle_systems(py)?.iter(py)?;
        assert_eq!(foreign_systems.len(), 1);
        assert_eq!(
            rna_pointer(foreign_systems[0].bind(py).as_any())?,
            foreign_pointer
        );
        Ok(())
    })
}

#[test]
#[ignore = "requires a live bpy runtime"]
fn failed_particle_remove_restores_active_index() -> BlResult<()> {
    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let session = BlenderSession::from_attached(py)?;
        let _blend = BlendProject::empty(&session)?;
        let access = session.access(py)?;
        let object =
            Object::new_mesh_primitive_cube(access, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3])?;
        let first = object.add_particle_system(access, "First", &ParticleSpec::default())?;
        let _second = object.add_particle_system(access, "Second", &ParticleSpec::default())?;
        let systems = object.particle_systems(py)?;
        systems
            .bind(py)
            .setattr(intern!(py, "active_index"), 1_i64)?;
        let before_index: i64 = systems
            .bind(py)
            .getattr(intern!(py, "active_index"))?
            .extract()?;

        let original_ops = install_failing_particle_ops(py, false, true)?;
        let result = object.remove_particle_system(access, &first);
        restore_ops(py, &original_ops)?;
        let error = result.expect_err("injected particle remove must fail");
        assert!(
            matches!(
                &error,
                BlError::PartialMutation { .. } | BlError::PrimaryAndCleanup { .. }
            ),
            "a post-dispatch particle removal failure must be structural: {error}"
        );
        assert!(
            error
                .to_string()
                .contains("injected particle_system_remove failure")
        );
        let after_index: i64 = systems
            .bind(py)
            .getattr(intern!(py, "active_index"))?
            .extract()?;
        assert_eq!(after_index, before_index);
        assert_eq!(object.particle_systems(py)?.iter(py)?.len(), 2);
        Ok(())
    })
}

#[test]
#[ignore = "requires a live bpy runtime"]
fn particle_removal_success_preserves_exact_post_state() -> BlResult<()> {
    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let session = BlenderSession::from_attached(py)?;
        let _blend = BlendProject::empty(&session)?;
        let access = session.access(py)?;
        let object = Object::new_mesh(access, [0.0; 3], [0.0; 3])?;
        let first = object.add_particle_system(access, "First", &ParticleSpec::default())?;
        let second = object.add_particle_system(access, "Second", &ParticleSpec::default())?;
        let second_pointer = rna_pointer(second.bind(py).as_any())?;
        object
            .particle_systems(py)?
            .bind(py)
            .setattr(intern!(py, "active_index"), 1_i64)?;

        object.remove_particle_system(access, &first)?;

        let systems = object.particle_systems(py)?;
        assert_eq!(systems.iter(py)?.len(), 1);
        assert_eq!(
            rna_pointer(systems.iter(py)?[0].bind(py).as_any())?,
            second_pointer
        );
        let active_index: i64 = systems
            .bind(py)
            .getattr(intern!(py, "active_index"))?
            .extract()?;
        assert_eq!(active_index, 0, "Blender 5.2 selects the remaining system");
        Ok(())
    })
}
