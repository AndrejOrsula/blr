//! Runtime integration for the modifier/constraint subtype slice: add a modifier and a constraint
//! through the public API, downcast to the concrete subtypes, drive their generated setters, and
//! assert the wrong-downcast contract.
//!
//! Like the other runtime-proof tests these are `#[ignore]`d because they need a live embedded
//! `bpy`, which stays bound to one thread while libtest gives every `#[test]` a fresh one — so
//! run ONE test per process inside the bpy container:
//! `cargo test -p blr --features python --test modcon -- --ignored <test_name>`.

#[cfg(test)]
mod tests {
    use blr::prelude::*;
    use blr::{
        Constraint_type, Modifier_type, Object, TrackToConstraint_track_axis,
        TrackToConstraint_up_axis,
    };
    use pyo3::{intern, prelude::*};

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn modifier_and_constraint_subtypes() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let _blend = BlendProject::empty(py)?;

            let cube = Object::new_mesh_primitive_cube(
                py,
                1.0,
                true,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;
            let target = Object::new_mesh_primitive_cube(
                py,
                1.0,
                true,
                [3.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // Modifier: add -> downcast -> generated setters -> read back.
            let modifier = cube.add_modifier(py, Modifier_type::Subsurf)?;
            let subsurf = modifier.as_subsurf(py)?;
            subsurf.set_levels(py, 3)?;
            subsurf.set_render_levels(py, 4)?;
            assert_eq!(subsurf.levels(py)?, 3, "subsurf levels round-trip");

            // Wrong-downcast contract: a subsurf modifier is not an array modifier.
            assert!(
                modifier.as_array(py).is_err(),
                "downcasting a SUBSURF modifier to ArrayModifier must fail"
            );

            // Constraint: add -> downcast -> generated setters (incl. an Object pointer + enums).
            let constraint = cube.add_constraint(py, Constraint_type::TrackTo)?;
            let track_to = constraint.as_track_to(py)?;
            track_to.set_target(py, Some(target.clone_ref(py)))?;
            track_to.set_track_axis(py, &TrackToConstraint_track_axis::TrackNegativeZ)?;
            track_to.set_up_axis(py, &TrackToConstraint_up_axis::UpY)?;
            let tgt_name: String = track_to
                .bind(py)
                .getattr(intern!(py, "target"))?
                .getattr(intern!(py, "name"))?
                .extract()?;
            let expected: String = target.bind(py).getattr(intern!(py, "name"))?.extract()?;
            assert_eq!(tgt_name, expected, "track_to target round-trip");

            // Wrong-downcast contract for constraints too.
            assert!(
                constraint.as_copy_location(py).is_err(),
                "downcasting a TRACK_TO constraint to CopyLocationConstraint must fail"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn modifier_subtype_batch2() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let _blend = BlendProject::empty(py)?;

            let cube = Object::new_mesh_primitive_cube(
                py,
                1.0,
                true,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // Boolean modifier: add -> downcast (new accessor) -> generated setter -> read back.
            let boolean = cube
                .add_modifier(py, Modifier_type::Boolean)?
                .as_boolean(py)?;
            boolean.set_double_threshold(py, 0.01)?;
            assert!(
                (boolean.double_threshold(py)? - 0.01).abs() < 1e-6,
                "boolean double_threshold round-trip"
            );

            // Decimate modifier.
            let decimate = cube
                .add_modifier(py, Modifier_type::Decimate)?
                .as_decimate(py)?;
            decimate.set_ratio(py, 0.5)?;
            assert!(
                (decimate.ratio(py)? - 0.5).abs() < 1e-6,
                "decimate ratio round-trip"
            );

            // Wrong-downcast contract for a new accessor.
            let subsurf_mod = cube.add_modifier(py, Modifier_type::Subsurf)?;
            assert!(
                subsurf_mod.as_boolean(py).is_err(),
                "downcasting a SUBSURF modifier to BooleanModifier must fail"
            );

            // IK (Kinematic) constraint: add via the 'IK' type -> downcast -> generated setter.
            let ik = cube
                .add_constraint(py, Constraint_type::Ik)?
                .as_kinematic(py)?;
            ik.set_chain_count(py, 2)?;
            assert_eq!(ik.chain_count(py)?, 2, "kinematic chain_count round-trip");

            // Wrong-downcast contract for the constraint accessor.
            assert!(
                cube.add_constraint(py, Constraint_type::TrackTo)?
                    .as_kinematic(py)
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
            let _blend = BlendProject::empty(py)?;

            let obj = Object::new_mesh_primitive_cube(
                py,
                1.0,
                true,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // Floor: add -> downcast (new accessor) -> subtype setter -> read back.
            let floor = obj
                .add_constraint(py, Constraint_type::Floor)?
                .as_floor(py)?;
            floor.set_offset(py, 0.25)?;
            assert!(
                (floor.offset(py)? - 0.25).abs() < 1e-6,
                "floor offset round-trip"
            );

            // StretchTo: another subtype-specific setter.
            let stretch = obj
                .add_constraint(py, Constraint_type::StretchTo)?
                .as_stretch_to(py)?;
            stretch.set_rest_length(py, 2.0)?;
            assert!(
                (stretch.rest_length(py)? - 2.0).abs() < 1e-6,
                "stretch_to rest_length round-trip"
            );

            // DampedTrack: exercise the inherited base setter through the downcast subtype.
            let damped = obj
                .add_constraint(py, Constraint_type::DampedTrack)?
                .as_damped_track(py)?;
            damped.set_influence(py, 0.5)?;
            assert!(
                (damped.influence(py)? - 0.5).abs() < 1e-6,
                "damped_track influence round-trip"
            );

            // Wrong-downcast contract for a new accessor.
            assert!(
                obj.add_constraint(py, Constraint_type::TrackTo)?
                    .as_floor(py)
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
            let _blend = BlendProject::empty(py)?;

            let obj = Object::new_mesh_primitive_cube(
                py,
                1.0,
                true,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // CopyScale: add -> downcast (new accessor) -> subtype setter -> read back.
            let copy_scale = obj
                .add_constraint(py, Constraint_type::CopyScale)?
                .as_copy_scale(py)?;
            copy_scale.set_power(py, 0.5)?;
            assert!(
                (copy_scale.power(py)? - 0.5).abs() < 1e-6,
                "copy_scale power round-trip"
            );

            // LimitDistance: exercise the inherited base setter through the downcast subtype.
            let limit_distance = obj
                .add_constraint(py, Constraint_type::LimitDistance)?
                .as_limit_distance(py)?;
            limit_distance.set_influence(py, 0.5)?;
            assert!(
                (limit_distance.influence(py)? - 0.5).abs() < 1e-6,
                "limit_distance influence round-trip"
            );

            // Wrong-downcast contract for a new accessor.
            assert!(
                obj.add_constraint(py, Constraint_type::TrackTo)?
                    .as_copy_scale(py)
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
            let _blend = BlendProject::empty(py)?;
            let obj = Object::new_mesh_primitive_cube(
                py,
                1.0,
                true,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // Action: subtype INT setter round-trip.
            let action = obj
                .add_constraint(py, Constraint_type::Action)?
                .as_action(py)?;
            action.set_frame_start(py, 5)?;
            assert_eq!(action.frame_start(py)?, 5, "action frame_start round-trip");

            // CameraSolver: subtype bool setter round-trip (default true -> set false).
            let camera_solver = obj
                .add_constraint(py, Constraint_type::CameraSolver)?
                .as_camera_solver(py)?;
            camera_solver.set_use_active_clip(py, false)?;
            assert!(
                !camera_solver.use_active_clip(py)?,
                "camera_solver use_active_clip round-trip"
            );

            // FollowTrack: subtype bool setter round-trip (default false -> set true).
            let follow_track = obj
                .add_constraint(py, Constraint_type::FollowTrack)?
                .as_follow_track(py)?;
            follow_track.set_use_3d_position(py, true)?;
            assert!(
                follow_track.use_3d_position(py)?,
                "follow_track use_3d_position round-trip"
            );

            // ObjectSolver: subtype bool setter round-trip.
            let object_solver = obj
                .add_constraint(py, Constraint_type::ObjectSolver)?
                .as_object_solver(py)?;
            object_solver.set_use_active_clip(py, false)?;
            assert!(
                !object_solver.use_active_clip(py)?,
                "object_solver use_active_clip round-trip"
            );

            // MaintainVolume: subtype float setter round-trip.
            let maintain_volume = obj
                .add_constraint(py, Constraint_type::MaintainVolume)?
                .as_maintain_volume(py)?;
            maintain_volume.set_volume(py, 0.5)?;
            assert!(
                (maintain_volume.volume(py)? - 0.5).abs() < 1e-6,
                "maintain_volume volume round-trip"
            );

            // Transform: subtype float setter round-trip.
            let transform = obj
                .add_constraint(py, Constraint_type::Transform)?
                .as_transform(py)?;
            transform.set_from_min_x(py, -1.0)?;
            assert!(
                (transform.from_min_x(py)? + 1.0).abs() < 1e-6,
                "transform from_min_x round-trip"
            );

            // Shrinkwrap (constraint): subtype float setter round-trip.
            let shrinkwrap = obj
                .add_constraint(py, Constraint_type::Shrinkwrap)?
                .as_shrinkwrap(py)?;
            shrinkwrap.set_distance(py, 0.25)?;
            assert!(
                (shrinkwrap.distance(py)? - 0.25).abs() < 1e-6,
                "shrinkwrap distance round-trip"
            );

            // GeometryAttribute: subtype INT setter round-trip.
            let geometry_attribute = obj
                .add_constraint(py, Constraint_type::GeometryAttribute)?
                .as_geometry_attribute(py)?;
            geometry_attribute.set_sample_index(py, 3)?;
            assert_eq!(
                geometry_attribute.sample_index(py)?,
                3,
                "geometry_attribute sample_index round-trip"
            );

            // Wrong-downcast contract for a new accessor.
            assert!(
                obj.add_constraint(py, Constraint_type::MaintainVolume)?
                    .as_transform(py)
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
            let _blend = BlendProject::empty(py)?;
            let cube = Object::new_mesh_primitive_cube(
                py,
                1.0,
                true,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // Every remaining modifier subtype accessor must add its type and downcast to the
            // concrete modifier (the downcast succeeding via `?` is the assertion).
            let _ = cube.add_modifier(py, Modifier_type::Bevel)?.as_bevel(py)?;
            let _ = cube.add_modifier(py, Modifier_type::Cast)?.as_cast(py)?;
            let _ = cube
                .add_modifier(py, Modifier_type::Displace)?
                .as_displace(py)?;
            let _ = cube
                .add_modifier(py, Modifier_type::Mirror)?
                .as_mirror(py)?;
            let _ = cube
                .add_modifier(py, Modifier_type::Remesh)?
                .as_remesh(py)?;
            let _ = cube
                .add_modifier(py, Modifier_type::SimpleDeform)?
                .as_simple_deform(py)?;
            let _ = cube
                .add_modifier(py, Modifier_type::Solidify)?
                .as_solidify(py)?;
            let _ = cube.add_modifier(py, Modifier_type::Wave)?.as_wave(py)?;
            let _ = cube.add_modifier(py, Modifier_type::Weld)?.as_weld(py)?;
            let _ = cube
                .add_modifier(py, Modifier_type::Wireframe)?
                .as_wireframe(py)?;

            // Wrong-downcast contract: a bevel modifier is not a mirror modifier.
            assert!(
                cube.add_modifier(py, Modifier_type::Bevel)?
                    .as_mirror(py)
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
            let _blend = BlendProject::empty(py)?;
            let obj = Object::new_mesh_primitive_cube(
                py,
                1.0,
                true,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // Every remaining constraint subtype accessor must add its type and downcast to the
            // concrete constraint (the downcast succeeding via `?` is the assertion).
            let _ = obj
                .add_constraint(py, Constraint_type::Armature)?
                .as_armature(py)?;
            let _ = obj
                .add_constraint(py, Constraint_type::ChildOf)?
                .as_child_of(py)?;
            let _ = obj
                .add_constraint(py, Constraint_type::ClampTo)?
                .as_clamp_to(py)?;
            let _ = obj
                .add_constraint(py, Constraint_type::CopyRotation)?
                .as_copy_rotation(py)?;
            let _ = obj
                .add_constraint(py, Constraint_type::CopyTransforms)?
                .as_copy_transforms(py)?;
            let _ = obj
                .add_constraint(py, Constraint_type::FollowPath)?
                .as_follow_path(py)?;
            let _ = obj
                .add_constraint(py, Constraint_type::LimitLocation)?
                .as_limit_location(py)?;
            let _ = obj
                .add_constraint(py, Constraint_type::LimitRotation)?
                .as_limit_rotation(py)?;
            let _ = obj
                .add_constraint(py, Constraint_type::LimitScale)?
                .as_limit_scale(py)?;
            let _ = obj
                .add_constraint(py, Constraint_type::LockedTrack)?
                .as_locked_track(py)?;
            let _ = obj
                .add_constraint(py, Constraint_type::Pivot)?
                .as_pivot(py)?;
            let _ = obj
                .add_constraint(py, Constraint_type::SplineIk)?
                .as_spline_ik(py)?;
            let _ = obj
                .add_constraint(py, Constraint_type::TransformCache)?
                .as_transform_cache(py)?;

            // Wrong-downcast contract: a child-of constraint is not a pivot constraint.
            assert!(
                obj.add_constraint(py, Constraint_type::ChildOf)?
                    .as_pivot(py)
                    .is_err(),
                "downcasting a CHILD_OF constraint to PivotConstraint must fail"
            );
            Ok(())
        })
    }
}
