//! Runtime integration for the modifier/constraint subtype slice: add a modifier and a constraint
//! through the public API, downcast to the concrete subtypes, drive their generated setters, and
//! assert the wrong-downcast contract.
//!
//! Like the other runtime-proof tests this is `#[ignore]`d because it needs a live embedded `bpy`;
//! run it with `cargo test -p blr --features python -- --ignored` inside the bpy container.

#[cfg(test)]
mod tests {
    use blr::prelude::*;
    use blr::{
        Constraint_type, Modifier_type, Object, TrackToConstraint_track_axis,
        TrackToConstraint_up_axis,
    };
    use pyo3::{intern, prelude::*};

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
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
            track_to.set_target(py, &target)?;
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
}
