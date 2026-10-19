//! Live rigid-body round-trip (`#[ignore]`: needs a bpy runtime).
use blr::prelude::*;
use pyo3::{intern, prelude::*, types::PyDict};
use std::collections::HashSet;
use std::ffi::CString;

#[derive(Debug, Eq, PartialEq)]
struct ContextSnapshot {
    selected: HashSet<usize>,
    active: Option<usize>,
}

fn rna_pointer(value: &Bound<'_, PyAny>) -> BlResult<usize> {
    Ok(value
        .call_method0(intern!(value.py(), "as_pointer"))?
        .extract()?)
}

fn context_snapshot(py: Python<'_>) -> BlResult<ContextSnapshot> {
    let selected = bpy::context_manifest::selected_objects(py)?
        .iter()
        .map(|object| rna_pointer(object.bind(py).as_any()))
        .collect::<BlResult<HashSet<_>>>()?;
    let active = bpy::context_manifest::active_object(py)?
        .as_ref()
        .map(|object| rna_pointer(object.bind(py).as_any()))
        .transpose()?;
    Ok(ContextSnapshot { selected, active })
}

fn select_object(py: Python<'_>, object: &Object, state: bool) -> BlResult<()> {
    object
        .bind(py)
        .call_method1(intern!(py, "select_set"), (state,))?;
    Ok(())
}

fn install_failing_rigidbody_ops(py: Python<'_>) -> BlResult<Bound<'_, PyAny>> {
    let bpy = py.import(intern!(py, "bpy"))?;
    let original_ops = bpy.getattr(intern!(py, "ops"))?;
    let globals = PyDict::new(py);
    globals.set_item(intern!(py, "bpy"), &bpy)?;
    globals.set_item(intern!(py, "_original_ops"), &original_ops)?;
    let code = CString::new(concat!(
        "class FailingRigidBodyOps:\n",
        "    def __init__(self, original):\n",
        "        self.original = original\n",
        "    def object_add(self, **kwargs):\n",
        "        self.original.object_add(**kwargs)\n",
        "        raise RuntimeError('injected rigid-body object_add failure')\n",
        "    def constraint_add(self, **kwargs):\n",
        "        self.original.constraint_add(**kwargs)\n",
        "        raise RuntimeError('injected rigid-body constraint_add failure')\n",
        "    def __getattr__(self, name):\n",
        "        return getattr(self.original, name)\n",
        "class FailingOps:\n",
        "    def __init__(self, original):\n",
        "        self.original = original\n",
        "        self.rigidbody = FailingRigidBodyOps(original.rigidbody)\n",
        "    def __getattr__(self, name):\n",
        "        return getattr(self.original, name)\n",
        "bpy.ops = FailingOps(_original_ops)\n",
    ))
    .expect("failing rigid-body operator source has no interior NUL");
    py.run(code.as_c_str(), Some(&globals), None)?;
    Ok(original_ops)
}

fn install_failing_rigidbody_world_add_ops(py: Python<'_>) -> BlResult<Bound<'_, PyAny>> {
    let bpy = py.import(intern!(py, "bpy"))?;
    let original_ops = bpy.getattr(intern!(py, "ops"))?;
    let globals = PyDict::new(py);
    globals.set_item(intern!(py, "bpy"), &bpy)?;
    globals.set_item(intern!(py, "_original_ops"), &original_ops)?;
    let code = CString::new(concat!(
        "class FailingRigidBodyOps:\n",
        "    def __init__(self, original):\n",
        "        self.original = original\n",
        "    def world_add(self, **kwargs):\n",
        "        self.original.world_add(**kwargs)\n",
        "        raise RuntimeError('injected rigid-body world_add failure')\n",
        "    def __getattr__(self, name):\n",
        "        return getattr(self.original, name)\n",
        "class FailingOps:\n",
        "    def __init__(self, original):\n",
        "        self.original = original\n",
        "        self.rigidbody = FailingRigidBodyOps(original.rigidbody)\n",
        "    def __getattr__(self, name):\n",
        "        return getattr(self.original, name)\n",
        "bpy.ops = FailingOps(_original_ops)\n",
    ))
    .expect("failing rigid-body world operator source has no interior NUL");
    py.run(code.as_c_str(), Some(&globals), None)?;
    Ok(original_ops)
}

fn install_failing_rigidbody_remove_ops(py: Python<'_>) -> BlResult<Bound<'_, PyAny>> {
    let bpy = py.import(intern!(py, "bpy"))?;
    let original_ops = bpy.getattr(intern!(py, "ops"))?;
    let globals = PyDict::new(py);
    globals.set_item(intern!(py, "bpy"), &bpy)?;
    globals.set_item(intern!(py, "_original_ops"), &original_ops)?;
    let code = CString::new(concat!(
        "class FailingRigidBodyOps:\n",
        "    def __init__(self, original):\n",
        "        self.original = original\n",
        "    def object_remove(self, **kwargs):\n",
        "        self.original.object_remove(**kwargs)\n",
        "        raise RuntimeError('injected rigid-body object_remove failure')\n",
        "    def constraint_remove(self, **kwargs):\n",
        "        self.original.constraint_remove(**kwargs)\n",
        "        raise RuntimeError('injected rigid-body constraint_remove failure')\n",
        "    def __getattr__(self, name):\n",
        "        return getattr(self.original, name)\n",
        "class FailingOps:\n",
        "    def __init__(self, original):\n",
        "        self.original = original\n",
        "        self.rigidbody = FailingRigidBodyOps(original.rigidbody)\n",
        "    def __getattr__(self, name):\n",
        "        return getattr(self.original, name)\n",
        "bpy.ops = FailingOps(_original_ops)\n",
    ))
    .expect("failing rigid-body remove source has no interior NUL");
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
#[expect(
    clippy::float_cmp,
    reason = "binary-exact mass, margin and threshold values round-trip unchanged through Blender"
)]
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
                    .friction(0.25)
                    .collision_margin(0.125)
                    .use_margin(false),
            )
            .unwrap();
        assert!(matches!(
            rb.r#type(py).unwrap(),
            RigidBodyObject_type::Passive
        ));
        assert_eq!(rb.mass(py).unwrap(), 2.0);
        assert!(!rb.use_margin(py).unwrap());
        assert_eq!(rb.collision_margin(py).unwrap(), 0.125);
        assert!(cube.rigid_body_object(access).unwrap().is_some());

        let updated = cube
            .enable_rigid_body(
                access,
                &RigidBodySpec::default()
                    .kind(RigidBodyObject_type::Active)
                    .mass(3.0)
                    .use_margin(false)
                    .collision_margin(0.25)
                    .use_margin(false)
                    .use_margin(true),
            )
            .unwrap();
        assert!(matches!(
            updated.r#type(py).unwrap(),
            RigidBodyObject_type::Active
        ));
        assert_eq!(updated.mass(py).unwrap(), 3.0);
        assert!(updated.use_margin(py).unwrap());
        assert_eq!(updated.collision_margin(py).unwrap(), 0.25);

        let other =
            Object::new_mesh_primitive_cube(access, 2.0, true, [3.0, 0.0, 0.0], [0.0; 3], [1.0; 3])
                .unwrap();
        other
            .enable_rigid_body(access, &RigidBodySpec::default())
            .unwrap();
        let con = cube
            .enable_rigid_body_constraint(
                access,
                &RigidBodyConstraintSpec::default()
                    .kind(RigidBodyConstraint_type::Hinge)
                    .breaking_threshold(12.0)
                    .use_breaking(false),
                &cube,
                &other,
            )
            .unwrap();
        assert!(matches!(
            con.r#type(py).unwrap(),
            RigidBodyConstraint_type::Hinge
        ));
        assert!(!con.use_breaking(py).unwrap());
        assert_eq!(con.breaking_threshold(py).unwrap(), 12.0);
        assert!(cube.rigid_body_constraint_object(access).unwrap().is_some());

        let updated_constraint = cube
            .enable_rigid_body_constraint(
                access,
                &RigidBodyConstraintSpec::default()
                    .kind(RigidBodyConstraint_type::Fixed)
                    .use_breaking(false)
                    .breaking_threshold(18.0)
                    .use_breaking(false)
                    .use_breaking(true),
                &cube,
                &other,
            )
            .unwrap();
        assert!(matches!(
            updated_constraint.r#type(py).unwrap(),
            RigidBodyConstraint_type::Fixed
        ));
        assert!(updated_constraint.use_breaking(py).unwrap());
        assert_eq!(updated_constraint.breaking_threshold(py).unwrap(), 18.0);

        cube.remove_rigid_body_constraint(access).unwrap();
        assert!(cube.rigid_body_constraint_object(access).unwrap().is_none());
        cube.remove_rigid_body(access).unwrap();
        assert!(cube.rigid_body_object(access).unwrap().is_none());
    });
}

#[test]
#[ignore = "requires a Blender runtime"]
fn invalid_rigid_body_numbers_fail_before_role_or_world_creation() {
    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let session = BlenderSession::from_attached(py)?;
        let access = session.access(py)?;
        let object = Object::new_empty(access, [0.0; 3], [0.0; 3])?;
        let scene = bpy::context::scene(py)?.expect("live test requires a scene");
        let world_before = scene.bind(py).getattr(intern!(py, "rigidbody_world"))?;

        let error = object
            .enable_rigid_body(access, &RigidBodySpec::default().mass(f64::INFINITY))
            .expect_err("invalid rigid-body mass must fail during preflight");
        assert!(matches!(error, BlError::ValueError(_)));
        assert!(object.rigid_body_object(access)?.is_none());

        let other = Object::new_empty(access, [1.0, 0.0, 0.0], [0.0; 3])?;
        let error = object
            .enable_rigid_body_constraint(
                access,
                &RigidBodyConstraintSpec::default().breaking_threshold(f64::MAX),
                &object,
                &other,
            )
            .expect_err("invalid constraint threshold must fail during preflight");
        assert!(matches!(error, BlError::ValueError(_)));
        assert!(object.rigid_body_constraint_object(access)?.is_none());
        let world_after = scene.bind(py).getattr(intern!(py, "rigidbody_world"))?;
        assert_eq!(world_before.is_none(), world_after.is_none());
        Ok(())
    })
    .expect("rigid-body numeric preflight proof must complete");
}

#[test]
#[ignore = "requires a Blender runtime"]
fn rigid_body_operators_preserve_selection_and_active_on_success_and_failure() {
    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let session = BlenderSession::from_attached(py)?;
        let _project = BlendProject::empty(&session)?;
        let access = session.access(py)?;
        let first =
            Object::new_mesh_primitive_cube(access, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3])?;
        let second = Object::new_mesh_primitive_cube(
            access,
            2.0,
            true,
            [3.0, 0.0, 0.0],
            [0.0; 3],
            [1.0; 3],
        )?;

        for selected in bpy::context_manifest::selected_objects(py)? {
            select_object(py, &selected, false)?;
        }
        select_object(py, &first, true)?;
        select_object(py, &second, true)?;
        let view_layer = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "context"))?
            .getattr(intern!(py, "view_layer"))?;
        view_layer
            .getattr(intern!(py, "objects"))?
            .setattr(intern!(py, "active"), second.bind(py))?;
        let before = context_snapshot(py)?;

        let spec = RigidBodySpec::default();
        first.enable_rigid_body(access, &spec)?;
        assert_eq!(context_snapshot(py)?, before);
        first.remove_rigid_body(access)?;
        assert_eq!(context_snapshot(py)?, before);

        first.enable_rigid_body(access, &spec)?;
        assert_eq!(context_snapshot(py)?, before);
        second.enable_rigid_body(access, &spec)?;
        assert_eq!(context_snapshot(py)?, before);
        first.enable_rigid_body_constraint(
            access,
            &RigidBodyConstraintSpec::default(),
            &first,
            &second,
        )?;
        assert_eq!(context_snapshot(py)?, before);
        first.remove_rigid_body_constraint(access)?;
        assert_eq!(context_snapshot(py)?, before);

        let missing_constraint = first.remove_rigid_body_constraint(access);
        assert!(missing_constraint.is_err(), "missing constraint must fail");
        assert_eq!(context_snapshot(py)?, before);
        first.remove_rigid_body(access)?;
        assert_eq!(context_snapshot(py)?, before);
        let missing_body = first.remove_rigid_body(access);
        assert!(missing_body.is_err(), "missing rigid body must fail");
        assert_eq!(context_snapshot(py)?, before);
        second.remove_rigid_body(access)?;
        assert_eq!(context_snapshot(py)?, before);
        Ok(())
    })
    .expect("rigid-body context regression must complete");
}

#[test]
#[ignore = "requires a Blender runtime"]
#[expect(
    clippy::too_many_lines,
    reason = "linear live-Blender scenario injects each rigid-body operator failure in turn"
)]
fn injected_rigid_body_operator_failures_preserve_selection_and_active() {
    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let session = BlenderSession::from_attached(py)?;
        let _project = BlendProject::empty(&session)?;
        let access = session.access(py)?;
        let first =
            Object::new_mesh_primitive_cube(access, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3])?;
        let second = Object::new_mesh_primitive_cube(
            access,
            2.0,
            true,
            [3.0, 0.0, 0.0],
            [0.0; 3],
            [1.0; 3],
        )?;
        let third = Object::new_mesh(access, [6.0, 0.0, 0.0], [0.0; 3])?;
        for selected in bpy::context_manifest::selected_objects(py)? {
            select_object(py, &selected, false)?;
        }
        select_object(py, &first, true)?;
        select_object(py, &second, true)?;
        let view_layer = bpy::context::view_layer(py)?
            .ok_or_else(|| BlError::ValueError("test requires an active view layer".to_owned()))?;
        view_layer
            .objects(py)?
            .bind(py)
            .setattr(intern!(py, "active"), second.bind(py))?;
        let before = context_snapshot(py)?;

        first.enable_rigid_body(access, &RigidBodySpec::default())?;
        second.enable_rigid_body(access, &RigidBodySpec::default())?;
        assert_eq!(context_snapshot(py)?, before);

        let original_ops = install_failing_rigidbody_ops(py)?;
        let body_error = third.enable_rigid_body(access, &RigidBodySpec::default());
        restore_ops(py, &original_ops)?;
        let body_error = body_error.expect_err("injected body operator must fail");
        assert!(
            matches!(
                &body_error,
                BlError::PartialMutation { .. } | BlError::PrimaryAndCleanup { .. }
            ),
            "a post-dispatch rigid-body failure must be structural: {body_error}"
        );
        assert!(
            body_error
                .to_string()
                .contains("injected rigid-body object_add failure"),
            "unexpected body error: {body_error}"
        );
        assert!(
            third.rigid_body_object(access)?.is_none(),
            "a failed add that allocated must remove only its exact new body"
        );
        assert_eq!(context_snapshot(py)?, before);

        let original_ops = install_failing_rigidbody_ops(py)?;
        let constraint_error = first.enable_rigid_body_constraint(
            access,
            &RigidBodyConstraintSpec::default(),
            &first,
            &second,
        );
        restore_ops(py, &original_ops)?;
        let constraint_error =
            constraint_error.expect_err("injected constraint operator must fail");
        assert!(
            matches!(
                &constraint_error,
                BlError::PartialMutation { .. } | BlError::PrimaryAndCleanup { .. }
            ),
            "a post-dispatch rigid-body constraint failure must be structural: {constraint_error}"
        );
        assert!(
            constraint_error
                .to_string()
                .contains("injected rigid-body constraint_add failure"),
            "unexpected constraint error: {constraint_error}"
        );
        assert!(
            first.rigid_body_constraint_object(access)?.is_none(),
            "a failed add that allocated must remove only its exact new constraint"
        );
        assert_eq!(context_snapshot(py)?, before);

        first.enable_rigid_body_constraint(
            access,
            &RigidBodyConstraintSpec::default(),
            &first,
            &second,
        )?;
        let original_ops = install_failing_rigidbody_remove_ops(py)?;
        let remove_constraint_error = first.remove_rigid_body_constraint(access);
        restore_ops(py, &original_ops)?;
        let remove_constraint_error = remove_constraint_error
            .expect_err("injected constraint_remove operator must fail");
        assert!(
            matches!(
                &remove_constraint_error,
                BlError::PartialMutation { .. } | BlError::PrimaryAndCleanup { .. }
            ),
            "a post-dispatch constraint removal failure must be structural: {remove_constraint_error}"
        );
        assert!(
            remove_constraint_error
                .to_string()
                .contains("injected rigid-body constraint_remove failure"),
            "unexpected constraint removal error: {remove_constraint_error}"
        );
        assert!(
            first.rigid_body_constraint_object(access)?.is_none(),
            "a dispatched failed removal that completed must leave the role removed"
        );
        assert_eq!(context_snapshot(py)?, before);

        let original_ops = install_failing_rigidbody_remove_ops(py)?;
        let remove_body_error = first.remove_rigid_body(access);
        restore_ops(py, &original_ops)?;
        let remove_body_error = remove_body_error
            .expect_err("injected object_remove operator must fail");
        assert!(
            matches!(
                &remove_body_error,
                BlError::PartialMutation { .. } | BlError::PrimaryAndCleanup { .. }
            ),
            "a post-dispatch rigid-body removal failure must be structural: {remove_body_error}"
        );
        assert!(
            remove_body_error
                .to_string()
                .contains("injected rigid-body object_remove failure"),
            "unexpected body removal error: {remove_body_error}"
        );
        assert!(
            first.rigid_body_object(access)?.is_none(),
            "a dispatched failed removal that completed must leave the role removed"
        );
        assert_eq!(context_snapshot(py)?, before);

        second.remove_rigid_body(access)?;
        assert_eq!(context_snapshot(py)?, before);
        Ok(())
    })
    .expect("injected rigid-body context regression must complete");
}

#[test]
#[ignore = "requires a Blender runtime"]
fn failed_rigid_body_world_add_cleans_exact_new_identity() -> BlResult<()> {
    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let session = BlenderSession::from_attached(py)?;
        let _project = BlendProject::empty(&session)?;
        let access = session.access(py)?;
        let scene = bpy::context::scene(py)?
            .ok_or_else(|| BlError::ValueError("test requires an active scene".to_owned()))?;
        assert!(
            scene
                .bind(py)
                .getattr(intern!(py, "rigidbody_world"))?
                .is_none(),
            "test requires a scene without a rigid-body world"
        );

        let original_ops = install_failing_rigidbody_world_add_ops(py)?;
        let result = scene.ensure_rigidbody_world(access);
        restore_ops(py, &original_ops)?;
        let error = result.expect_err("injected rigid-body world_add must fail");
        assert!(
            matches!(
                &error,
                BlError::PartialMutation { .. } | BlError::PrimaryAndCleanup { .. }
            ),
            "a post-dispatch rigid-body world failure must be structural: {error}"
        );
        assert!(
            error
                .to_string()
                .contains("injected rigid-body world_add failure"),
            "unexpected world error: {error}"
        );
        assert!(
            scene
                .bind(py)
                .getattr(intern!(py, "rigidbody_world"))?
                .is_none(),
            "a failed world_add must clean its exact new world"
        );
        Ok(())
    })
}

#[test]
#[ignore = "requires a Blender runtime"]
fn failed_rigid_body_composition_retains_new_world_after_body_rollback() -> BlResult<()> {
    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let session = BlenderSession::from_attached(py)?;
        let _project = BlendProject::empty(&session)?;
        let access = session.access(py)?;
        let scene = bpy::context::scene(py)?
            .ok_or_else(|| BlError::ValueError("test requires an active scene".to_owned()))?;
        assert!(
            scene
                .bind(py)
                .getattr(intern!(py, "rigidbody_world"))?
                .is_none(),
            "test requires a scene without a rigid-body world"
        );
        let cube = Object::new_mesh(access, [0.0; 3], [0.0; 3])?;

        // The wrapped operator commits the body, then raises. The body rollback is therefore
        // observable while the newly created shared world remains a deliberate partial side effect.
        let original_ops = install_failing_rigidbody_ops(py)?;
        let result = cube.enable_rigid_body(access, &RigidBodySpec::default());
        restore_ops(py, &original_ops)?;
        let error = result.expect_err("injected body failure must fail composition");
        assert!(
            matches!(
                &error,
                BlError::PartialMutation { .. } | BlError::PrimaryAndCleanup { .. }
            ),
            "a failed composition after world creation must be structural: {error}"
        );
        assert!(
            error
                .to_string()
                .contains("injected rigid-body object_add failure"),
            "unexpected composition error: {error}"
        );
        assert!(
            cube.rigid_body_object(access)?.is_none(),
            "the exact body created before the injected failure must be rolled back"
        );
        assert!(
            !scene
                .bind(py)
                .getattr(intern!(py, "rigidbody_world"))?
                .is_none(),
            "the newly created shared world must remain after body rollback"
        );
        Ok(())
    })
}

#[test]
#[ignore = "requires a Blender runtime"]
fn failed_rigid_body_constraint_composition_retains_new_world_after_constraint_rollback()
-> BlResult<()> {
    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let session = BlenderSession::from_attached(py)?;
        let _project = BlendProject::empty(&session)?;
        let access = session.access(py)?;
        let scene = bpy::context::scene(py)?
            .ok_or_else(|| BlError::ValueError("test requires an active scene".to_owned()))?;
        assert!(
            scene
                .bind(py)
                .getattr(intern!(py, "rigidbody_world"))?
                .is_none(),
            "test requires a scene without a rigid-body world"
        );
        let first = Object::new_mesh(access, [0.0; 3], [0.0; 3])?;
        let second = Object::new_mesh(access, [2.0, 0.0, 0.0], [0.0; 3])?;

        // Constraint creation commits the role, then raises. Its exact role rollback must leave
        // the newly created shared world as the deliberate partial side effect.
        let original_ops = install_failing_rigidbody_ops(py)?;
        let result = first.enable_rigid_body_constraint(
            access,
            &RigidBodyConstraintSpec::default(),
            &first,
            &second,
        );
        restore_ops(py, &original_ops)?;
        let error = result.expect_err("injected constraint failure must fail composition");
        assert!(
            matches!(
                &error,
                BlError::PartialMutation { .. } | BlError::PrimaryAndCleanup { .. }
            ),
            "a failed constraint composition after world creation must be structural: {error}"
        );
        assert!(
            error
                .to_string()
                .contains("injected rigid-body constraint_add failure"),
            "unexpected constraint composition error: {error}"
        );
        assert!(
            first.rigid_body_constraint_object(access)?.is_none(),
            "the exact constraint created before the injected failure must be rolled back"
        );
        assert!(
            !scene
                .bind(py)
                .getattr(intern!(py, "rigidbody_world"))?
                .is_none(),
            "the newly created shared world must remain after constraint rollback"
        );
        Ok(())
    })
}
