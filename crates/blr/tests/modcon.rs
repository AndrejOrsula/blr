//! Runtime integration for the modifier/constraint subtype slice: add a modifier and a constraint
//! through the public API, downcast to the concrete subtypes, drive their generated setters, and
//! assert the wrong-downcast contract.
//!
//! Like the other runtime-proof tests these are `#[ignore]`d because they need a live embedded
//! `bpy`, which stays bound to one thread while libtest gives every `#[test]` a fresh one — so
//! run ONE test per process inside the bpy container:
//! `bash scripts/run_live_tests.sh --only modcon` in the bpy container.

mod common;

#[cfg(test)]
mod tests {
    use crate::common;
    use blr::prelude::{
        BlError, BlResult, BlendProject, BlenderSession, Constraint_type, ConstraintExt,
        Modifier_type, ModifierExt, Object, Object_mode, ObjectExt, ObjectPrimitivesExt,
        OriginCenter, OriginType, PrimitiveUvs, PyObjectBase, PyTypeMarker, bpy,
    };
    use blr::raw::blr_sys::bpy::types::{
        ActionConstraintMethods, BooleanModifierMethods, CameraSolverConstraintMethods,
        ConstraintMethods, CopyScaleConstraintMethods, DecimateModifierMethods,
        FloorConstraintMethods, FollowTrackConstraintMethods, GeometryAttributeConstraintMethods,
        KinematicConstraintMethods, MaintainVolumeConstraintMethods, ModifierMethods,
        ObjectMethods, ObjectSolverConstraintMethods, ShrinkwrapConstraintMethods,
        StretchToConstraintMethods, SubsurfModifierMethods, TrackToConstraintMethods,
        TransformConstraintMethods, ViewLayerMethods,
    };
    use blr::{TrackToConstraint_track_axis, TrackToConstraint_up_axis, ViewLayer};
    use pyo3::intern;
    use pyo3::prelude::{Bound, PyAny, Python};
    use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods};
    use std::ffi::CString;
    use std::panic;
    use std::panic::AssertUnwindSafe;

    #[derive(Clone, Copy)]
    enum SelectionState {
        Select,
        Deselect,
    }

    fn select_object(
        py: Python<'_>,
        object: &Object,
        state: SelectionState,
        view_layer: &ViewLayer,
    ) -> BlResult<()> {
        let kwargs = PyDict::new(py);
        kwargs.set_item(
            intern!(py, "state"),
            matches!(state, SelectionState::Select),
        )?;
        kwargs.set_item(intern!(py, "view_layer"), view_layer.bind(py))?;
        object
            .bind(py)
            .call_method(intern!(py, "select_set"), (), Some(&kwargs))?;
        Ok(())
    }

    fn install_failing_modifier_ops(py: Python<'_>) -> BlResult<Bound<'_, PyAny>> {
        let bpy = py.import(intern!(py, "bpy"))?;
        let original_ops = bpy.getattr(intern!(py, "ops"))?;
        let globals = PyDict::new(py);
        globals.set_item(intern!(py, "bpy"), &bpy)?;
        globals.set_item(intern!(py, "_original_ops"), &original_ops)?;
        let code = CString::new(concat!(
            "class FailingObjectOps:\n",
            "    def __init__(self, original):\n",
            "        self.original = original\n",
            "    def modifier_add(self, **kwargs):\n",
            "        self.original.modifier_add(**kwargs)\n",
            "        raise RuntimeError('injected modifier_add failure')\n",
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
        .expect("failing modifier operator source has no interior NUL");
        py.run(code.as_c_str(), Some(&globals), None)?;
        Ok(original_ops)
    }

    fn install_modifier_add_mutator<'py>(
        py: Python<'py>,
        mode: &str,
    ) -> BlResult<Bound<'py, PyAny>> {
        let bpy = py.import(intern!(py, "bpy"))?;
        let original_ops = bpy.getattr(intern!(py, "ops"))?;
        let globals = PyDict::new(py);
        globals.set_item(intern!(py, "bpy"), &bpy)?;
        globals.set_item(intern!(py, "_original_ops"), &original_ops)?;
        globals.set_item(intern!(py, "_mode"), mode)?;
        let code = CString::new(concat!(
            "class MutatingObjectOps:\n",
            "    def __init__(self, original):\n",
            "        self.original = original\n",
            "    def modifier_add(self, **kwargs):\n",
            "        if _mode == 'wrong_type':\n",
            "            kwargs['type'] = 'BEVEL'\n",
            "            return self.original.modifier_add(**kwargs)\n",
            "        result = self.original.modifier_add(**kwargs)\n",
            "        obj = bpy.context.object\n",
            "        if _mode == 'mixed':\n",
            "            obj.modifiers.remove(obj.modifiers[0])\n",
            "            raise RuntimeError('injected mixed modifier_add failure')\n",
            "        if _mode == 'reorder':\n",
            "            obj.modifiers.move(len(obj.modifiers) - 1, 0)\n",
            "            raise RuntimeError('injected reordered modifier_add failure')\n",
            "        return result\n",
            "    def __getattr__(self, name):\n",
            "        return getattr(self.original, name)\n",
            "class MutatingOps:\n",
            "    def __init__(self, original):\n",
            "        self.original = original\n",
            "        self.object = MutatingObjectOps(original.object)\n",
            "    def __getattr__(self, name):\n",
            "        return getattr(self.original, name)\n",
            "bpy.ops = MutatingOps(_original_ops)\n",
        ))
        .expect("modifier mutation source has no interior NUL");
        py.run(code.as_c_str(), Some(&globals), None)?;
        Ok(original_ops)
    }

    fn install_overmutating_modifier_remove_ops(py: Python<'_>) -> BlResult<Bound<'_, PyAny>> {
        let bpy = py.import(intern!(py, "bpy"))?;
        let original_ops = bpy.getattr(intern!(py, "ops"))?;
        let globals = PyDict::new(py);
        globals.set_item(intern!(py, "bpy"), &bpy)?;
        globals.set_item(intern!(py, "_original_ops"), &original_ops)?;
        let code = CString::new(concat!(
            "class OvermutatingObjectOps:\n",
            "    def __init__(self, original):\n",
            "        self.original = original\n",
            "    def modifier_remove(self, **kwargs):\n",
            "        result = self.original.modifier_remove(**kwargs)\n",
            "        obj = bpy.context.object\n",
            "        if len(obj.modifiers):\n",
            "            obj.modifiers.remove(obj.modifiers[0])\n",
            "        return result\n",
            "    def __getattr__(self, name):\n",
            "        return getattr(self.original, name)\n",
            "class OvermutatingOps:\n",
            "    def __init__(self, original):\n",
            "        self.original = original\n",
            "        self.object = OvermutatingObjectOps(original.object)\n",
            "    def __getattr__(self, name):\n",
            "        return getattr(self.original, name)\n",
            "bpy.ops = OvermutatingOps(_original_ops)\n",
        ))
        .expect("overmutating modifier operator source has no interior NUL");
        py.run(code.as_c_str(), Some(&globals), None)?;
        Ok(original_ops)
    }

    fn install_failing_modifier_remove_ops(
        py: Python<'_>,
        fail_on: usize,
    ) -> BlResult<(Bound<'_, PyAny>, Bound<'_, PyDict>)> {
        let bpy = py.import(intern!(py, "bpy"))?;
        let original_ops = bpy.getattr(intern!(py, "ops"))?;
        let stats = PyDict::new(py);
        stats.set_item(intern!(py, "calls"), 0)?;
        let globals = PyDict::new(py);
        globals.set_item(intern!(py, "bpy"), &bpy)?;
        globals.set_item(intern!(py, "_original_ops"), &original_ops)?;
        globals.set_item(intern!(py, "_stats"), &stats)?;
        globals.set_item(intern!(py, "_fail_on"), fail_on)?;
        let code = CString::new(concat!(
            "class FailingObjectOps:\n",
            "    def __init__(self, original):\n",
            "        self.original = original\n",
            "    def modifier_remove(self, **kwargs):\n",
            "        _stats['calls'] += 1\n",
            "        if _stats['calls'] == _fail_on:\n",
            "            raise RuntimeError('injected modifier_remove failure')\n",
            "        return self.original.modifier_remove(**kwargs)\n",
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
        .expect("failing modifier-remove operator source has no interior NUL");
        py.run(code.as_c_str(), Some(&globals), None)?;
        Ok((original_ops, stats))
    }

    fn modifier_pointers(object: &Object, py: Python<'_>) -> BlResult<Vec<usize>> {
        object
            .modifiers(py)?
            .iter(py)?
            .into_iter()
            .map(|modifier| common::rna_pointer(modifier.bind(py).as_any()))
            .collect()
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn modifier_and_constraint_subtypes() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;

            let cube = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;
            let target = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [3.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // Modifier: add -> downcast -> generated setters -> read back.
            let modifier = cube.add_modifier(access, Modifier_type::Subsurf)?;
            let subsurf = modifier.as_subsurf(access)?;
            subsurf.set_levels(py, 3)?;
            subsurf.set_render_levels(py, 4)?;
            assert_eq!(subsurf.levels(py)?, 3, "subsurf levels round-trip");
            assert_eq!(
                subsurf.render_levels(py)?,
                4,
                "subsurf render levels round-trip separately from viewport levels"
            );

            // Wrong-downcast contract: a subsurf modifier is not an array modifier.
            assert!(
                modifier.as_array(access).is_err(),
                "downcasting a SUBSURF modifier to ArrayModifier must fail"
            );

            // Constraint: add -> downcast -> generated setters (incl. an Object pointer + enums).
            let constraint = cube.add_constraint(access, Constraint_type::TrackTo)?;
            let track_to = constraint.as_track_to(access)?;
            track_to.set_target(py, Some(target.clone_ref(py)))?;
            track_to.set_track_axis(py, &TrackToConstraint_track_axis::TrackNegativeZ)?;
            track_to.set_up_axis(py, &TrackToConstraint_up_axis::UpY)?;
            let target_name: String = track_to
                .bind(py)
                .getattr(intern!(py, "target"))?
                .getattr(intern!(py, "name"))?
                .extract()?;
            let expected: String = target.bind(py).getattr(intern!(py, "name"))?.extract()?;
            assert_eq!(target_name, expected, "track_to target round-trip");

            // Wrong-downcast contract for constraints too.
            assert!(
                constraint.as_copy_location(access).is_err(),
                "downcasting a TRACK_TO constraint to CopyLocationConstraint must fail"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn foreign_constraint_handle_is_rejected_without_mutating_owner() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let owner = Object::try_new_mesh(access, [0.0; 3], [0.0; 3])?;
            let foreign_owner = Object::try_new_mesh(access, [3.0, 0.0, 0.0], [0.0; 3])?;
            let local = owner.add_constraint(access, Constraint_type::TrackTo)?;
            let foreign = foreign_owner.add_constraint(access, Constraint_type::TrackTo)?;
            local.bind(py).setattr(intern!(py, "name"), "Shared")?;
            foreign.bind(py).setattr(intern!(py, "name"), "Shared")?;
            assert_eq!(local.name(py)?, foreign.name(py)?);

            let local_pointer = common::rna_pointer(local.bind(py).as_any())?;
            let foreign_pointer = common::rna_pointer(foreign.bind(py).as_any())?;
            let owner_constraints = owner.bind(py).getattr(intern!(py, "constraints"))?;
            let foreign_constraints = foreign_owner.bind(py).getattr(intern!(py, "constraints"))?;
            let owner_before: Vec<usize> = owner_constraints
                .try_iter()?
                .map(|constraint| common::rna_pointer(constraint?.as_any()))
                .collect::<BlResult<_>>()?;
            let foreign_before: Vec<usize> = foreign_constraints
                .try_iter()?
                .map(|constraint| common::rna_pointer(constraint?.as_any()))
                .collect::<BlResult<_>>()?;
            assert_eq!(owner_before, vec![local_pointer]);
            assert_eq!(foreign_before, vec![foreign_pointer]);

            let rejected = owner.remove_constraint(access, &foreign);
            assert!(
                matches!(rejected, Err(BlError::ValueError(ref message)) if message.contains("constraint does not belong")),
                "foreign constraint must be rejected before collection mutation: {rejected:?}"
            );
            let owner_after_rejection: Vec<usize> = owner
                .bind(py)
                .getattr(intern!(py, "constraints"))?
                .try_iter()?
                .map(|constraint| common::rna_pointer(constraint?.as_any()))
                .collect::<BlResult<_>>()?;
            assert_eq!(owner_after_rejection, owner_before);
            let foreign_after_rejection: Vec<usize> = foreign_owner
                .bind(py)
                .getattr(intern!(py, "constraints"))?
                .try_iter()?
                .map(|constraint| common::rna_pointer(constraint?.as_any()))
                .collect::<BlResult<_>>()?;
            assert_eq!(foreign_after_rejection, foreign_before);

            owner.remove_constraint(access, &local)?;
            assert!(
                owner
                    .bind(py)
                    .getattr(intern!(py, "constraints"))?
                    .try_iter()?
                    .next()
                    .is_none(),
                "local constraint removal leaves owner empty"
            );
            let foreign_after_local_remove: Vec<usize> = foreign_owner
                .bind(py)
                .getattr(intern!(py, "constraints"))?
                .try_iter()?
                .map(|constraint| common::rna_pointer(constraint?.as_any()))
                .collect::<BlResult<_>>()?;
            assert_eq!(foreign_after_local_remove, foreign_before);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn failed_modifier_add_cleans_only_the_exact_new_identity() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let receiver = Object::try_new_mesh(access, [0.0; 3], [0.0; 3])?;
            let foreign = Object::try_new_mesh(access, [3.0, 0.0, 0.0], [0.0; 3])?;
            let receiver_modifier = receiver.add_modifier(access, Modifier_type::Bevel)?;
            let foreign_modifier = foreign.add_modifier(access, Modifier_type::Bevel)?;
            let receiver_pointer = common::rna_pointer(receiver_modifier.bind(py).as_any())?;
            let foreign_pointer = common::rna_pointer(foreign_modifier.bind(py).as_any())?;

            let original_ops = install_failing_modifier_ops(py)?;
            let result = receiver.add_modifier(access, Modifier_type::Cast);
            common::restore_ops(py, &original_ops)?;
            let error = result.expect_err("injected modifier operator must fail");
            assert!(
                matches!(
                    &error,
                    BlError::PartialMutation { .. } | BlError::PrimaryAndCleanup { .. }
                ),
                "a post-dispatch modifier failure must be structural: {error}"
            );
            assert!(
                error.to_string().contains("injected modifier_add failure"),
                "modifier add reports injected failure"
            );

            let receiver_modifiers = receiver.modifiers(py)?.iter(py)?;
            assert_eq!(receiver_modifiers.len(), 1);
            assert_eq!(
                common::rna_pointer(receiver_modifiers[0].bind(py).as_any())?,
                receiver_pointer
            );
            let foreign_modifiers = foreign.modifiers(py)?.iter(py)?;
            assert_eq!(foreign_modifiers.len(), 1);
            assert_eq!(
                common::rna_pointer(foreign_modifiers[0].bind(py).as_any())?,
                foreign_pointer
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one process per test) inside the bpy container"]
    fn malformed_modifier_add_deltas_are_structural_and_do_not_clean_collateral() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;

            let mixed = Object::try_new_mesh(access, [0.0; 3], [0.0; 3])?;
            let mixed_before = mixed.add_modifier(access, Modifier_type::Bevel)?;
            let mixed_before_pointer = common::rna_pointer(mixed_before.bind(py).as_any())?;
            let original_ops = install_modifier_add_mutator(py, "mixed")?;
            let mixed_result = mixed.add_modifier(access, Modifier_type::Cast);
            common::restore_ops(py, &original_ops)?;
            let mixed_error = mixed_result.expect_err("mixed modifier delta must fail");
            assert!(
                matches!(mixed_error, BlError::PartialMutation { .. }),
                "mixed modifier delta must be structural: {mixed_error}"
            );
            let mixed_after = modifier_pointers(&mixed, py)?;
            assert_eq!(mixed_after.len(), 1);
            assert_ne!(
                mixed_after[0], mixed_before_pointer,
                "the exact new modifier remains when the old one was also removed"
            );

            let reordered = Object::try_new_mesh(access, [3.0, 0.0, 0.0], [0.0; 3])?;
            let reordered_before = reordered.add_modifier(access, Modifier_type::Bevel)?;
            let reordered_before_pointer = common::rna_pointer(reordered_before.bind(py).as_any())?;
            let original_ops = install_modifier_add_mutator(py, "reorder")?;
            let reordered_result = reordered.add_modifier(access, Modifier_type::Cast);
            common::restore_ops(py, &original_ops)?;
            let reordered_error = reordered_result.expect_err("reordered modifier delta must fail");
            assert!(
                matches!(reordered_error, BlError::PartialMutation { .. }),
                "reordered modifier delta must be structural: {reordered_error}"
            );
            let reordered_after = modifier_pointers(&reordered, py)?;
            assert_eq!(reordered_after.len(), 2);
            assert_eq!(reordered_after[1], reordered_before_pointer);
            assert_ne!(
                reordered_after[0], reordered_before_pointer,
                "the exact new modifier remains when the old order changed"
            );

            let wrong_type = Object::try_new_mesh(access, [6.0, 0.0, 0.0], [0.0; 3])?;
            let wrong_type_before = wrong_type.add_modifier(access, Modifier_type::Bevel)?;
            let wrong_type_before_pointer =
                common::rna_pointer(wrong_type_before.bind(py).as_any())?;
            let original_ops = install_modifier_add_mutator(py, "wrong_type")?;
            let wrong_type_result = wrong_type.add_modifier(access, Modifier_type::Cast);
            common::restore_ops(py, &original_ops)?;
            let wrong_type_error =
                wrong_type_result.expect_err("wrong modifier type readback must fail");
            assert!(
                matches!(wrong_type_error, BlError::PartialMutation { .. }),
                "wrong modifier type must be structural: {wrong_type_error}"
            );
            assert!(
                wrong_type_error.to_string().contains("unexpected RNA type"),
                "wrong type diagnostic should identify the readback mismatch: {wrong_type_error}"
            );
            assert_eq!(
                modifier_pointers(&wrong_type, py)?,
                vec![wrong_type_before_pointer]
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn overmutating_modifier_remove_is_partial_without_panic() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let object = Object::try_new_mesh(access, [0.0; 3], [0.0; 3])?;
            let first = object.add_modifier(access, Modifier_type::Bevel)?;
            let second = object.add_modifier(access, Modifier_type::Cast)?;
            let first_pointer = common::rna_pointer(first.bind(py).as_any())?;
            let second_pointer = common::rna_pointer(second.bind(py).as_any())?;

            let original_ops = install_overmutating_modifier_remove_ops(py)?;
            let result =
                panic::catch_unwind(AssertUnwindSafe(|| object.remove_modifier(access, &second)));
            common::restore_ops(py, &original_ops)?;
            let result = result.expect("overmutating modifier removal must not panic");
            let error = result.expect_err("overmutating modifier removal must fail");
            assert!(
                matches!(
                    &error,
                    BlError::PartialMutation { .. } | BlError::PrimaryAndCleanup { .. }
                ),
                "overmutating modifier removal must be structural: {error}"
            );
            assert!(
                error
                    .to_string()
                    .contains("unexpected ordered RNA identity"),
                "overmutation diagnostic should identify the unexpected stack: {error}"
            );
            assert_eq!(
                modifier_pointers(&object, py)?,
                Vec::<usize>::new(),
                "the injected operator removed both modifiers; no panic may hide the partial outcome"
            );
            assert_ne!(first_pointer, second_pointer);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn clear_modifiers_reports_progress_and_stops_after_second_removal_failure() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let object = Object::try_new_mesh(access, [0.0; 3], [0.0; 3])?;
            for _ in 0..3 {
                object.add_modifier(access, Modifier_type::Bevel)?;
            }
            let before = modifier_pointers(&object, py)?;
            assert_eq!(before.len(), 3);

            let (original_ops, stats) = install_failing_modifier_remove_ops(py, 2)?;
            let result = object.clear_modifiers(access);
            common::restore_ops(py, &original_ops)?;
            let error = result.expect_err("the injected second removal must fail");

            match &error {
                BlError::PartialMutation {
                    operation: "clear modifiers",
                    completed_steps: 1,
                    source,
                } => match source.as_ref() {
                    BlError::PartialMutation {
                        operation: "remove modifier",
                        completed_steps: 0,
                        source,
                    } => match source.as_ref() {
                        BlError::PartialMutation {
                            operation: "Blender operator",
                            completed_steps: 0,
                            source,
                        } => assert!(
                            matches!(source.as_ref(), BlError::PyError(_)),
                            "the original dispatched Python removal error must remain typed: {source:?}"
                        ),
                        source => panic!("expected nested operator partial error, got {source:?}"),
                    },
                    source => panic!("expected nested removal partial error, got {source:?}"),
                },
                error => panic!("expected clear-modifier progress error, got {error:?}"),
            }
            assert!(
                error
                    .to_string()
                    .contains("injected modifier_remove failure"),
                "modifier removal reports injected failure"
            );
            assert_eq!(
                stats
                    .get_item(intern!(py, "calls"))?
                    .expect("modifier-removal test initializes its call counter")
                    .extract::<usize>()?,
                2
            );
            assert_eq!(
                modifier_pointers(&object, py)?,
                before[1..],
                "the successful first removal should remain removed while later identities remain"
            );

            object.clear_modifiers(access)?;
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one process per test) inside the bpy container"]
    fn modifier_subtype_batch2() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;

            let cube = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // Boolean modifier: add -> downcast (new accessor) -> generated setter -> read back.
            let boolean = cube
                .add_modifier(access, Modifier_type::Boolean)?
                .as_boolean(access)?;
            boolean.set_double_threshold(py, 0.01)?;
            assert!(
                (boolean.double_threshold(py)? - 0.01).abs() < 1e-6,
                "boolean double_threshold round-trip"
            );

            // Decimate modifier.
            let decimate = cube
                .add_modifier(access, Modifier_type::Decimate)?
                .as_decimate(access)?;
            decimate.set_ratio(py, 0.5)?;
            assert!(
                (decimate.ratio(py)? - 0.5).abs() < 1e-6,
                "decimate ratio round-trip"
            );

            // Wrong-downcast contract for a new accessor.
            let subsurf_mod = cube.add_modifier(access, Modifier_type::Subsurf)?;
            assert!(
                subsurf_mod.as_boolean(access).is_err(),
                "downcasting a SUBSURF modifier to BooleanModifier must fail"
            );

            // IK (Kinematic) constraint: add via the 'IK' type -> downcast -> generated setter.
            let ik = cube
                .add_constraint(access, Constraint_type::Ik)?
                .as_kinematic(access)?;
            ik.set_chain_count(py, 2)?;
            assert_eq!(ik.chain_count(py)?, 2, "kinematic chain_count round-trip");

            // Wrong-downcast contract for the constraint accessor.
            assert!(
                cube.add_constraint(access, Constraint_type::TrackTo)?
                    .as_kinematic(access)
                    .is_err(),
                "downcasting a TRACK_TO constraint to KinematicConstraint must fail"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn constraint_subtype_batch2() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;

            let obj = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // Floor: add -> downcast (new accessor) -> subtype setter -> read back.
            let floor = obj
                .add_constraint(access, Constraint_type::Floor)?
                .as_floor(access)?;
            floor.set_offset(py, 0.25)?;
            assert!(
                (floor.offset(py)? - 0.25).abs() < 1e-6,
                "floor offset round-trip"
            );

            // StretchTo: another subtype-specific setter.
            let stretch = obj
                .add_constraint(access, Constraint_type::StretchTo)?
                .as_stretch_to(access)?;
            stretch.set_rest_length(py, 2.0)?;
            assert!(
                (stretch.rest_length(py)? - 2.0).abs() < 1e-6,
                "stretch_to rest_length round-trip"
            );

            // DampedTrack: exercise the inherited base setter through the downcast subtype.
            let damped = obj
                .add_constraint(access, Constraint_type::DampedTrack)?
                .as_damped_track(access)?;
            damped.set_influence(py, 0.5)?;
            assert!(
                (damped.influence(py)? - 0.5).abs() < 1e-6,
                "damped_track influence round-trip"
            );

            // Wrong-downcast contract for a new accessor.
            assert!(
                obj.add_constraint(access, Constraint_type::TrackTo)?
                    .as_floor(access)
                    .is_err(),
                "downcasting a TRACK_TO constraint to FloorConstraint must fail"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn constraint_copy_limit() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;

            let obj = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // CopyScale: add -> downcast (new accessor) -> subtype setter -> read back.
            let copy_scale = obj
                .add_constraint(access, Constraint_type::CopyScale)?
                .as_copy_scale(access)?;
            copy_scale.set_power(py, 0.5)?;
            assert!(
                (copy_scale.power(py)? - 0.5).abs() < 1e-6,
                "copy_scale power round-trip"
            );

            // LimitDistance: exercise the inherited base setter through the downcast subtype.
            let limit_distance = obj
                .add_constraint(access, Constraint_type::LimitDistance)?
                .as_limit_distance(access)?;
            limit_distance.set_influence(py, 0.5)?;
            assert!(
                (limit_distance.influence(py)? - 0.5).abs() < 1e-6,
                "limit_distance influence round-trip"
            );

            // Wrong-downcast contract for a new accessor.
            assert!(
                obj.add_constraint(access, Constraint_type::TrackTo)?
                    .as_copy_scale(access)
                    .is_err(),
                "downcasting a TRACK_TO constraint to CopyScaleConstraint must fail"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn constraint_niche_subtypes() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let obj = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // Action: subtype INT setter round-trip.
            let action = obj
                .add_constraint(access, Constraint_type::Action)?
                .as_action(access)?;
            action.set_frame_start(py, 5)?;
            assert_eq!(action.frame_start(py)?, 5, "action frame_start round-trip");

            // CameraSolver: subtype bool setter round-trip (default true -> set false).
            let camera_solver = obj
                .add_constraint(access, Constraint_type::CameraSolver)?
                .as_camera_solver(access)?;
            camera_solver.set_use_active_clip(py, false)?;
            assert!(
                !camera_solver.use_active_clip(py)?,
                "camera_solver use_active_clip round-trip"
            );

            // FollowTrack: subtype bool setter round-trip (default false -> set true).
            let follow_track = obj
                .add_constraint(access, Constraint_type::FollowTrack)?
                .as_follow_track(access)?;
            follow_track.set_use_3d_position(py, true)?;
            assert!(
                follow_track.use_3d_position(py)?,
                "follow_track use_3d_position round-trip"
            );

            // ObjectSolver: subtype bool setter round-trip.
            let object_solver = obj
                .add_constraint(access, Constraint_type::ObjectSolver)?
                .as_object_solver(access)?;
            object_solver.set_use_active_clip(py, false)?;
            assert!(
                !object_solver.use_active_clip(py)?,
                "object_solver use_active_clip round-trip"
            );

            // MaintainVolume: subtype float setter round-trip.
            let maintain_volume = obj
                .add_constraint(access, Constraint_type::MaintainVolume)?
                .as_maintain_volume(access)?;
            maintain_volume.set_volume(py, 0.5)?;
            assert!(
                (maintain_volume.volume(py)? - 0.5).abs() < 1e-6,
                "maintain_volume volume round-trip"
            );

            // Transform: subtype float setter round-trip.
            let transform = obj
                .add_constraint(access, Constraint_type::Transform)?
                .as_transform(access)?;
            transform.set_from_min_x(py, -1.0)?;
            assert!(
                (transform.from_min_x(py)? + 1.0).abs() < 1e-6,
                "transform from_min_x round-trip"
            );

            // Shrinkwrap (constraint): subtype float setter round-trip.
            let shrinkwrap = obj
                .add_constraint(access, Constraint_type::Shrinkwrap)?
                .as_shrinkwrap(access)?;
            shrinkwrap.set_distance(py, 0.25)?;
            assert!(
                (shrinkwrap.distance(py)? - 0.25).abs() < 1e-6,
                "shrinkwrap distance round-trip"
            );

            // GeometryAttribute: subtype INT setter round-trip.
            let geometry_attribute = obj
                .add_constraint(access, Constraint_type::GeometryAttribute)?
                .as_geometry_attribute(access)?;
            geometry_attribute.set_sample_index(py, 3)?;
            assert_eq!(
                geometry_attribute.sample_index(py)?,
                3,
                "geometry_attribute sample_index round-trip"
            );

            // Wrong-downcast contract for a new accessor.
            assert!(
                obj.add_constraint(access, Constraint_type::MaintainVolume)?
                    .as_transform(access)
                    .is_err(),
                "downcasting a MAINTAIN_VOLUME constraint to TransformConstraint must fail"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn modifier_subtype_downcasts() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let cube = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // Every remaining modifier subtype accessor must add its type and downcast to the
            // concrete modifier (the downcast succeeding via `?` is the assertion).
            let _ = cube
                .add_modifier(access, Modifier_type::Bevel)?
                .as_bevel(access)?;
            let _ = cube
                .add_modifier(access, Modifier_type::Cast)?
                .as_cast(access)?;
            let _ = cube
                .add_modifier(access, Modifier_type::Displace)?
                .as_displace(access)?;
            let _ = cube
                .add_modifier(access, Modifier_type::Mirror)?
                .as_mirror(access)?;
            let _ = cube
                .add_modifier(access, Modifier_type::Remesh)?
                .as_remesh(access)?;
            let _ = cube
                .add_modifier(access, Modifier_type::SimpleDeform)?
                .as_simple_deform(access)?;
            let _ = cube
                .add_modifier(access, Modifier_type::Solidify)?
                .as_solidify(access)?;
            let _ = cube
                .add_modifier(access, Modifier_type::Wave)?
                .as_wave(access)?;
            let _ = cube
                .add_modifier(access, Modifier_type::Weld)?
                .as_weld(access)?;
            let _ = cube
                .add_modifier(access, Modifier_type::Wireframe)?
                .as_wireframe(access)?;

            // Wrong-downcast contract: a bevel modifier is not a mirror modifier.
            assert!(
                cube.add_modifier(access, Modifier_type::Bevel)?
                    .as_mirror(access)
                    .is_err(),
                "downcasting a BEVEL modifier to MirrorModifier must fail"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn constraint_subtype_downcasts() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let obj = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // Every remaining constraint subtype accessor must add its type and downcast to the
            // concrete constraint (the downcast succeeding via `?` is the assertion).
            let _ = obj
                .add_constraint(access, Constraint_type::Armature)?
                .as_armature(access)?;
            let _ = obj
                .add_constraint(access, Constraint_type::ChildOf)?
                .as_child_of(access)?;
            let _ = obj
                .add_constraint(access, Constraint_type::ClampTo)?
                .as_clamp_to(access)?;
            let _ = obj
                .add_constraint(access, Constraint_type::CopyRotation)?
                .as_copy_rotation(access)?;
            let _ = obj
                .add_constraint(access, Constraint_type::CopyTransforms)?
                .as_copy_transforms(access)?;
            let _ = obj
                .add_constraint(access, Constraint_type::FollowPath)?
                .as_follow_path(access)?;
            let _ = obj
                .add_constraint(access, Constraint_type::LimitLocation)?
                .as_limit_location(access)?;
            let _ = obj
                .add_constraint(access, Constraint_type::LimitRotation)?
                .as_limit_rotation(access)?;
            let _ = obj
                .add_constraint(access, Constraint_type::LimitScale)?
                .as_limit_scale(access)?;
            let _ = obj
                .add_constraint(access, Constraint_type::LockedTrack)?
                .as_locked_track(access)?;
            let _ = obj
                .add_constraint(access, Constraint_type::Pivot)?
                .as_pivot(access)?;
            let _ = obj
                .add_constraint(access, Constraint_type::SplineIk)?
                .as_spline_ik(access)?;
            let _ = obj
                .add_constraint(access, Constraint_type::TransformCache)?
                .as_transform_cache(access)?;

            // Wrong-downcast contract: a child-of constraint is not a pivot constraint.
            assert!(
                obj.add_constraint(access, Constraint_type::ChildOf)?
                    .as_pivot(access)
                    .is_err(),
                "downcasting a CHILD_OF constraint to PivotConstraint must fail"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn modifier_removal_rejects_foreign_same_name_modifier() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let receiver = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )?;
            let foreign = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [3.0, 0.0, 0.0],
                [0.0; 3],
                [1.0; 3],
            )?;

            let receiver_modifier = receiver.add_modifier(access, Modifier_type::Bevel)?;
            receiver_modifier.set_name(py, "SharedModifier")?;
            let foreign_modifier = foreign.add_modifier(access, Modifier_type::Bevel)?;
            foreign_modifier.set_name(py, "SharedModifier")?;

            assert_eq!(
                receiver_modifier.name(py)?,
                foreign_modifier.name(py)?,
                "test precondition: modifiers must share a name"
            );
            assert!(
                receiver.remove_modifier(access, &foreign_modifier).is_err(),
                "a same-name modifier from another object must be rejected"
            );

            let receiver_modifiers = receiver.modifiers(py)?.iter(py)?;
            assert_eq!(receiver_modifiers.len(), 1);
            assert_eq!(
                common::rna_pointer(receiver_modifiers[0].bind(py).as_any())?,
                common::rna_pointer(receiver_modifier.bind(py).as_any())?
            );
            let foreign_modifiers = foreign.modifiers(py)?.iter(py)?;
            assert_eq!(foreign_modifiers.len(), 1);
            assert_eq!(
                common::rna_pointer(foreign_modifiers[0].bind(py).as_any())?,
                common::rna_pointer(foreign_modifier.bind(py).as_any())?
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    #[expect(
        clippy::too_many_lines,
        reason = "linear live-Blender scenario reads clearest as one sequence"
    )]
    fn receiver_scoped_object_operators_isolate_and_restore_context() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let receiver = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )?;
            let other = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [3.0, 0.0, 0.0],
                [0.0; 3],
                [1.0; 3],
            )?;
            let other_modifier = other.add_modifier(access, Modifier_type::Bevel)?;
            let view_layer = bpy::context::view_layer(py)?.ok_or_else(|| {
                BlError::ValueError("test requires an active view layer".to_owned())
            })?;

            for selected in bpy::context_manifest::selected_objects(py)? {
                select_object(py, &selected, SelectionState::Deselect, &view_layer)?;
            }
            select_object(py, &receiver, SelectionState::Select, &view_layer)?;
            select_object(py, &other, SelectionState::Select, &view_layer)?;
            view_layer
                .objects(py)?
                .bind(py)
                .setattr(intern!(py, "active"), other.bind(py))?;

            let rejected_mode = receiver.set_mode(access, Object_mode::Pose);
            assert!(rejected_mode.is_err(), "a mesh cannot enter Pose mode");
            let active_after_rejection =
                bpy::context_manifest::active_object(py)?.ok_or_else(|| {
                    BlError::ValueError(
                        "active object was lost after rejected mode operation".to_owned(),
                    )
                })?;
            assert!(
                active_after_rejection.bind(py).is(other.bind(py).as_any()),
                "rejected mode change preserves active object"
            );
            let selected_after_rejection = bpy::context_manifest::selected_objects(py)?;
            assert_eq!(selected_after_rejection.len(), 2);
            assert!(
                selected_after_rejection
                    .iter()
                    .any(|object| object.bind(py).is(receiver.bind(py).as_any())),
                "rejected mode change preserves receiver selection"
            );
            assert!(
                selected_after_rejection
                    .iter()
                    .any(|object| object.bind(py).is(other.bind(py).as_any())),
                "rejected mode change preserves other selection"
            );

            receiver.set_mode(access, Object_mode::Edit)?;
            let receiver_mode: String =
                receiver.bind(py).getattr(intern!(py, "mode"))?.extract()?;
            assert_eq!(receiver_mode, "EDIT");
            let objects_in_mode = bpy::context_manifest::objects_in_mode(py)?;
            assert_eq!(
                objects_in_mode.len(),
                1,
                "only the receiver may participate in Edit Mode"
            );
            assert_eq!(
                common::rna_pointer(objects_in_mode[0].bind(py).as_any())?,
                common::rna_pointer(receiver.bind(py).as_any())?,
                "a second selected object entered Edit Mode"
            );
            receiver.set_mode(access, Object_mode::Object)?;
            receiver.set_origin(access, OriginType::OriginGeometry, OriginCenter::Median)?;

            let receiver_modifier = receiver.add_modifier(access, Modifier_type::Bevel)?;
            receiver.clear_modifiers(access)?;
            assert!(
                receiver.modifiers(py)?.iter(py)?.is_empty(),
                "clearing receiver modifiers leaves receiver empty"
            );
            let other_modifiers = other.modifiers(py)?.iter(py)?;
            assert_eq!(other_modifiers.len(), 1);
            assert_eq!(
                common::rna_pointer(other_modifiers[0].bind(py).as_any())?,
                common::rna_pointer(other_modifier.bind(py).as_any())?
            );

            let active = bpy::context_manifest::active_object(py)?.ok_or_else(|| {
                BlError::ValueError("active object was lost after scoped operator".to_owned())
            })?;
            assert!(
                active.bind(py).is(other.bind(py).as_any()),
                "scoped operator preserves active object"
            );
            let selected = bpy::context_manifest::selected_objects(py)?;
            assert_eq!(selected.len(), 2);
            assert!(
                selected
                    .iter()
                    .any(|object| object.bind(py).is(receiver.bind(py).as_any())),
                "scoped operator preserves receiver selection"
            );
            assert!(
                selected
                    .iter()
                    .any(|object| object.bind(py).is(other.bind(py).as_any())),
                "scoped operator preserves other selection"
            );
            let _ = receiver_modifier;
            Ok(())
        })
    }
}
