//! Live round-trip for shape keys — run one-test-per-process in the bpy container
//! (`bpy` is thread-bound). Compile-verified locally with `--no-run`.

#[cfg(test)]
mod tests {
    use blr::prelude::{
        BlError, BlResult, BlendProject, BlenderSession, Object, ObjectExt, PrimitiveUvs,
        PyObjectBase, ShapeKeySource,
    };
    use blr::{ObjectPrimitivesExt, ShapeKeyExt};
    use pyo3::{Python, intern};

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn shape_keys_round_trip() {
        use blr::ShapeKeyMethods;

        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let cube = Object::try_new_mesh_primitive_cube(
                access,
                2.0,
                PrimitiveUvs::Generate,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )
            .expect("cube");

            // Basis (reference) then a morph target; both copy the base mesh.
            let _basis = cube
                .add_shape_key(access, "Basis", ShapeKeySource::BaseMesh)
                .expect("basis");
            let morph = cube
                .add_shape_key(access, "Morph", ShapeKeySource::BaseMesh)
                .expect("morph");
            assert_eq!(cube.shape_keys(access).expect("keys").len(), 2);

            // Author the morph: lift every vertex by 1.0 along Z.
            let base = morph.positions(access).expect("read morph positions");
            assert_eq!(base.len(), 8);
            let lifted: Vec<[f32; 3]> = base.iter().map(|p| [p[0], p[1], p[2] + 1.0]).collect();
            morph.set_positions(access, &lifted).expect("set positions");
            let read = morph.positions(access).expect("re-read positions");
            assert_eq!(read.len(), 8);
            for (got, want) in read.iter().zip(lifted.iter()) {
                for k in 0..3 {
                    assert!(
                        (got[k] - want[k]).abs() < 1e-5,
                        "coord {k}: got {got:?} want {want:?}"
                    );
                }
            }

            // Non-finite coordinates are rejected before foreach_set, preserving all positions.
            for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                let mut invalid_positions = read.clone();
                invalid_positions[0][1] = invalid;
                let rejected = morph.set_positions(access, &invalid_positions);
                assert!(
                    matches!(&rejected, Err(BlError::ValueError(message)) if message.contains("vertex 0, component 1")),
                    "non-finite shape-key coordinate must be rejected: {rejected:?}"
                );
                assert_eq!(
                    morph.positions(access).expect("positions after rejection"),
                    read,
                    "rejected coordinates must not mutate the shape key"
                );
            }

            // Blend value round-trips (generated ShapeKeyMethods).
            morph.set_value(py, 1.0).expect("set value");
            let value = morph.value(py).expect("value");
            assert!(
                (value - 1.0).abs() < 1e-6,
                "shape-key blend value round-trip: got {value}, expected 1.0"
            );

            // Lookup hit/miss.
            assert!(
                cube.shape_key(access, "Morph").expect("lookup").is_some(),
                "shape-key lookup must find the existing morph"
            );
            assert!(
                cube.shape_key(access, "Nope")
                    .expect("lookup missing")
                    .is_none(),
                "shape-key lookup must miss an unknown key"
            );

            let bad = morph.set_positions(access, &[[0.0f32; 3]; 3]);
            assert!(
                matches!(bad, Err(BlError::ValueError(_))),
                "length mismatch must return ValueError"
            );

            // Remove one, then clear all.
            cube.remove_shape_key(access, &morph).expect("remove");
            assert!(
                cube.shape_key(access, "Morph")
                    .expect("lookup after remove")
                    .is_none(),
                "shape-key lookup must miss the removed morph"
            );
            cube.add_shape_key(access, "A", ShapeKeySource::BaseMesh)
                .expect("add A");
            cube.add_shape_key(access, "B", ShapeKeySource::BaseMesh)
                .expect("add B");
            cube.clear_shape_keys(access).expect("clear");
            assert!(
                cube.shape_key(access, "A").expect("lookup A").is_none(),
                "shape-key clear must remove key A"
            );
            assert!(
                cube.shape_key(access, "B").expect("lookup B").is_none(),
                "shape-key clear must remove key B"
            );
        });
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    #[expect(
        clippy::too_many_lines,
        reason = "linear live-Blender scenario checks every rejected foreign-handle call in order"
    )]
    fn foreign_shape_key_handle_is_rejected_without_mutating_owner() {
        use pyo3::types::PyAnyMethods;

        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let owner = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )
            .expect("owner");
            let foreign_owner = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [3.0, 0.0, 0.0],
                [0.0; 3],
                [1.0; 3],
            )
            .expect("foreign owner");
            let owner_basis = owner
                .add_shape_key(access, "Basis", ShapeKeySource::BaseMesh)
                .expect("owner basis");
            let local = owner
                .add_shape_key(access, "Shared", ShapeKeySource::BaseMesh)
                .expect("local key");
            let _foreign_basis = foreign_owner
                .add_shape_key(access, "Basis", ShapeKeySource::BaseMesh)
                .expect("foreign basis");
            let foreign = foreign_owner
                .add_shape_key(access, "Shared", ShapeKeySource::BaseMesh)
                .expect("foreign key");
            assert_eq!(
                owner_basis
                    .bind(py)
                    .getattr(intern!(py, "name"))?
                    .extract::<String>()?,
                "Basis"
            );
            assert_eq!(
                local
                    .bind(py)
                    .getattr(intern!(py, "name"))?
                    .extract::<String>()?,
                foreign
                    .bind(py)
                    .getattr(intern!(py, "name"))?
                    .extract::<String>()?
            );

            let shape_key_pointers = |object: &Object| -> BlResult<Vec<usize>> {
                let shape_keys = object
                    .bind(py)
                    .getattr(intern!(py, "data"))?
                    .getattr(intern!(py, "shape_keys"))?;
                if shape_keys.is_none() {
                    return Ok(Vec::new());
                }
                shape_keys
                    .getattr(intern!(py, "key_blocks"))?
                    .try_iter()?
                    .map(|key| {
                        let key = key?;
                        Ok(key
                            .call_method0(intern!(py, "as_pointer"))?
                            .extract::<usize>()?)
                    })
                    .collect()
            };
            let local_pointer: usize = local
                .bind(py)
                .as_any()
                .call_method0(intern!(py, "as_pointer"))?
                .extract()?;
            let foreign_pointer: usize = foreign
                .bind(py)
                .as_any()
                .call_method0(intern!(py, "as_pointer"))?
                .extract()?;
            let owner_before = shape_key_pointers(&owner)?;
            let foreign_before = shape_key_pointers(&foreign_owner)?;
            assert_eq!(owner_before.len(), 2);
            assert_eq!(foreign_before.len(), 2);
            assert!(
                owner_before.contains(&local_pointer),
                "owner shape-key collection must contain its local key pointer"
            );
            assert!(
                foreign_before.contains(&foreign_pointer),
                "foreign owner shape-key collection must contain its own key pointer"
            );

            let rejected = owner.remove_shape_key(access, &foreign);
            assert!(
                matches!(rejected, Err(BlError::ValueError(ref message)) if message.contains("shape key does not belong")),
                "foreign shape key must be rejected before collection mutation: {rejected:?}"
            );
            assert_eq!(shape_key_pointers(&owner)?, owner_before);
            assert_eq!(shape_key_pointers(&foreign_owner)?, foreign_before);

            owner.remove_shape_key(access, &local)?;
            let owner_after = shape_key_pointers(&owner)?;
            assert_eq!(owner_after.len(), 1);
            assert!(
                !owner_after.contains(&local_pointer),
                "shape-key removal must remove the local key pointer"
            );
            assert_eq!(shape_key_pointers(&foreign_owner)?, foreign_before);
            Ok::<(), BlError>(())
        })
        .expect("foreign shape-key removal test");
    }
}
