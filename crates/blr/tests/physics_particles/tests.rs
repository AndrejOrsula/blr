use super::common;

use blr::prelude::{
    BlError, BlResult, BlendProject, BlenderSession, Object, ObjectExt, ObjectMethods,
    ObjectPhysicsExt, ObjectPrimitivesExt, ParticleSpec, ParticleSystemMethods, PrimitiveUvs,
    PyObjectBase,
};
use pyo3::intern;
use pyo3::prelude::{Bound, PyAny, Python};
use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods};
use std::ffi::CString;

#[derive(Clone, Copy)]
enum ParticleFailureMode {
    AddMutatesThenFails,
    RemoveFailsWithoutMutation,
}

fn install_failing_particle_ops(
    py: Python<'_>,
    mode: ParticleFailureMode,
) -> BlResult<Bound<'_, PyAny>> {
    let (mutate_add, fail_remove) = match mode {
        ParticleFailureMode::AddMutatesThenFails => (true, false),
        ParticleFailureMode::RemoveFailsWithoutMutation => (false, true),
    };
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

#[test]
#[ignore = "requires a Blender runtime"]
fn particles_round_trip() {
    use blr::ParticleSettingsMethods;

    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py)
            .expect("Blender session should initialize from attached Python");
        let access = session
            .access(py)
            .expect("Blender session access should be available");
        let cube = Object::try_new_mesh_primitive_cube(
            access,
            2.0,
            PrimitiveUvs::Generate,
            [0.0; 3],
            [0.0; 3],
            [1.0; 3],
        )
        .expect("cube primitive should be created");
        let system_count = cube
            .particle_systems(py)
            .expect("particle systems should be accessible before adding")
            .iter(py)
            .expect("particle systems should be iterable before adding")
            .len();
        let system = cube
            .add_particle_system(
                access,
                "Sparks",
                &ParticleSpec::default().count(100).lifetime(60.0),
            )
            .expect("particle system should be added");
        assert_eq!(
            cube.particle_systems(py)
                .expect("particle systems should be accessible after adding")
                .iter(py)
                .expect("particle systems should be iterable after adding")
                .len(),
            system_count + 1
        );
        assert_eq!(
            system
                .name(py)
                .expect("new particle system should have a readable name"),
            "Sparks"
        );
        assert_eq!(
            system
                .settings(py)
                .expect("particle settings should be accessible")
                .count(py)
                .expect("particle count should be readable"),
            100
        );

        assert!(
            cube.particle_system(access, "Sparks")
                .expect("Sparks particle system should be found")
                .is_some(),
            "added particle system should be discoverable by name"
        );
        assert!(
            cube.particle_system(access, "Nope")
                .expect("missing particle system lookup should succeed")
                .is_none(),
            "unknown particle system lookup should return none"
        );

        let system = cube
            .particle_system(access, "Sparks")
            .expect("Sparks particle system should be found for removal")
            .expect("Sparks lookup should return a particle system");
        cube.remove_particle_system(access, &system)
            .expect("particle system should be removed");
        assert_eq!(
            cube.particle_systems(py)
                .expect("particle systems should be accessible after removal")
                .iter(py)
                .expect("particle systems should be iterable after removal")
                .len(),
            system_count
        );
        assert!(
            cube.particle_system(access, "Sparks")
                .expect("Sparks lookup should succeed after removal")
                .is_none(),
            "removed particle system should no longer be discoverable"
        );
    });
}

#[test]
#[ignore = "requires a Blender runtime"]
fn invalid_particle_numbers_fail_before_particle_creation() {
    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let session = BlenderSession::from_attached(py)?;
        let access = session.access(py)?;
        let object = Object::try_new_empty(access, [0.0; 3], [0.0; 3])?;

        let error = object
            .add_particle_system(
                access,
                "InvalidParticles",
                &ParticleSpec::default().count(i64::MAX),
            )
            .expect_err("invalid particle count must be rejected before Blender is called");
        assert!(
            matches!(error, BlError::ValueError(_)),
            "invalid particle count should return a value error"
        );
        assert!(
            object.particle_systems(py)?.iter(py)?.is_empty(),
            "invalid particle count should not create a particle system"
        );
        Ok(())
    })
    .expect("particle numeric validation checks must complete");
}

#[test]
#[ignore = "requires a Blender runtime"]
fn particle_removal_rejects_foreign_same_name_system() {
    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py)
            .expect("Blender session should initialize from attached Python");
        let access = session
            .access(py)
            .expect("Blender session access should be available");
        let _blend = BlendProject::empty(&session).expect("empty blend project should be created");
        let receiver = Object::try_new_mesh_primitive_cube(
            access,
            2.0,
            PrimitiveUvs::Generate,
            [0.0; 3],
            [0.0; 3],
            [1.0; 3],
        )
        .expect("receiver cube should be created");
        let foreign = Object::try_new_mesh_primitive_cube(
            access,
            2.0,
            PrimitiveUvs::Generate,
            [3.0, 0.0, 0.0],
            [0.0; 3],
            [1.0; 3],
        )
        .expect("foreign cube should be created");
        let local_system = receiver
            .add_particle_system(access, "SharedParticles", &ParticleSpec::default())
            .expect("receiver particle system should be added");
        let foreign_system = foreign
            .add_particle_system(access, "SharedParticles", &ParticleSpec::default())
            .expect("foreign particle system should be added");

        assert_eq!(
            local_system
                .name(py)
                .expect("receiver particle system name should be readable"),
            foreign_system
                .name(py)
                .expect("foreign particle system name should be readable"),
            "test precondition: particle systems must share a name"
        );
        assert!(
            receiver
                .remove_particle_system(access, &foreign_system)
                .is_err(),
            "a same-name particle system from another object must be rejected"
        );

        let receiver_systems = receiver
            .particle_systems(py)
            .expect("receiver particle systems should be accessible")
            .iter(py)
            .expect("receiver particle systems should be iterable");
        assert_eq!(receiver_systems.len(), 1);
        let receiver_pointer: usize = receiver_systems[0]
            .bind(py)
            .call_method0("as_pointer")
            .expect("receiver system pointer method should succeed")
            .extract()
            .expect("receiver system pointer should be readable");
        let local_pointer: usize = local_system
            .bind(py)
            .call_method0("as_pointer")
            .expect("local system pointer method should succeed")
            .extract()
            .expect("local system pointer should be readable");
        assert_eq!(receiver_pointer, local_pointer);
        let foreign_systems = foreign
            .particle_systems(py)
            .expect("foreign particle systems should be accessible")
            .iter(py)
            .expect("foreign particle systems should be iterable");
        assert_eq!(foreign_systems.len(), 1);
        let foreign_collection_pointer: usize = foreign_systems[0]
            .bind(py)
            .call_method0("as_pointer")
            .expect("foreign collection pointer method should succeed")
            .extract()
            .expect("foreign collection pointer should be readable");
        let foreign_pointer: usize = foreign_system
            .bind(py)
            .call_method0("as_pointer")
            .expect("foreign system pointer method should succeed")
            .extract()
            .expect("foreign system pointer should be readable");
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
        let receiver = Object::try_new_mesh_primitive_cube(
            access,
            2.0,
            PrimitiveUvs::Generate,
            [0.0; 3],
            [0.0; 3],
            [1.0; 3],
        )?;
        let foreign = Object::try_new_mesh_primitive_cube(
            access,
            2.0,
            PrimitiveUvs::Generate,
            [3.0, 0.0, 0.0],
            [0.0; 3],
            [1.0; 3],
        )?;
        let receiver_system =
            receiver.add_particle_system(access, "Receiver", &ParticleSpec::default().count(10))?;
        let foreign_system =
            foreign.add_particle_system(access, "Foreign", &ParticleSpec::default().count(10))?;
        let receiver_pointer = common::rna_pointer(receiver_system.bind(py).as_any())?;
        let foreign_pointer = common::rna_pointer(foreign_system.bind(py).as_any())?;

        let original_ops =
            install_failing_particle_ops(py, ParticleFailureMode::AddMutatesThenFails)?;
        let result =
            receiver.add_particle_system(access, "ShouldNotRemain", &ParticleSpec::default());
        common::restore_ops(py, &original_ops)?;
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
                .contains("injected particle_system_add failure"),
            "particle add failure should retain the injected operator error"
        );

        let receiver_systems = receiver.particle_systems(py)?.iter(py)?;
        assert_eq!(receiver_systems.len(), 1);
        assert_eq!(
            common::rna_pointer(receiver_systems[0].bind(py).as_any())?,
            receiver_pointer
        );
        let foreign_systems = foreign.particle_systems(py)?.iter(py)?;
        assert_eq!(foreign_systems.len(), 1);
        assert_eq!(
            common::rna_pointer(foreign_systems[0].bind(py).as_any())?,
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
        let object = Object::try_new_mesh_primitive_cube(
            access,
            2.0,
            PrimitiveUvs::Generate,
            [0.0; 3],
            [0.0; 3],
            [1.0; 3],
        )?;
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

        let original_ops =
            install_failing_particle_ops(py, ParticleFailureMode::RemoveFailsWithoutMutation)?;
        let result = object.remove_particle_system(access, &first);
        common::restore_ops(py, &original_ops)?;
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
                .contains("injected particle_system_remove failure"),
            "particle removal failure should retain the injected operator error"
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
        let object = Object::try_new_mesh(access, [0.0; 3], [0.0; 3])?;
        let first = object.add_particle_system(access, "First", &ParticleSpec::default())?;
        let second = object.add_particle_system(access, "Second", &ParticleSpec::default())?;
        let second_pointer = common::rna_pointer(second.bind(py).as_any())?;
        object
            .particle_systems(py)?
            .bind(py)
            .setattr(intern!(py, "active_index"), 1_i64)?;

        object.remove_particle_system(access, &first)?;

        let systems = object.particle_systems(py)?;
        assert_eq!(systems.iter(py)?.len(), 1);
        assert_eq!(
            common::rna_pointer(systems.iter(py)?[0].bind(py).as_any())?,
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
