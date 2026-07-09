//! Live round-trip for shape keys — run one-test-per-process in the bpy container
//! (`bpy` is thread-bound). Compile-verified locally with `--no-run`.

#[cfg(test)]
mod tests {
    use blr::prelude::*;
    use blr::{BlError, Object};
    use pyo3::prelude::*;

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn shape_keys_round_trip() {
        Python::initialize();
        Python::attach(|py| {
            let _blend = BlendProject::empty(py).expect("factory reset");
            let cube = Object::new_mesh_primitive_cube(py, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3])
                .expect("cube");

            // Basis (reference) then a morph target; both copy the base mesh.
            let _basis = cube.add_shape_key(py, "Basis", false).expect("basis");
            let morph = cube.add_shape_key(py, "Morph", false).expect("morph");
            assert_eq!(cube.shape_keys(py).expect("keys").len(), 2);

            // Author the morph: lift every vertex by 1.0 along Z.
            let base = morph.positions(py).expect("read morph positions");
            assert_eq!(base.len(), 8);
            let lifted: Vec<[f32; 3]> = base.iter().map(|p| [p[0], p[1], p[2] + 1.0]).collect();
            morph.set_positions(py, &lifted).expect("set positions");
            let read = morph.positions(py).expect("re-read positions");
            assert_eq!(read.len(), 8);
            for (got, want) in read.iter().zip(lifted.iter()) {
                for k in 0..3 {
                    assert!(
                        (got[k] - want[k]).abs() < 1e-5,
                        "coord {k}: got {got:?} want {want:?}"
                    );
                }
            }

            // Blend value round-trips (generated ShapeKeyMethods).
            morph.set_value(py, 1.0).expect("set value");
            assert!((morph.value(py).expect("value") - 1.0).abs() < 1e-6);

            // Lookup hit/miss.
            assert!(cube.shape_key(py, "Morph").expect("lookup").is_some());
            assert!(cube
                .shape_key(py, "Nope")
                .expect("lookup missing")
                .is_none());

            // Length mismatch -> ValueError.
            let bad = morph.set_positions(py, &[[0.0f32; 3]; 3]);
            assert!(matches!(bad, Err(BlError::ValueError(_))));

            // Remove one, then clear all.
            cube.remove_shape_key(py, &morph).expect("remove");
            assert!(cube
                .shape_key(py, "Morph")
                .expect("lookup after remove")
                .is_none());
            cube.add_shape_key(py, "A", false).expect("add A");
            cube.add_shape_key(py, "B", false).expect("add B");
            cube.clear_shape_keys(py).expect("clear");
            assert!(cube.shape_key(py, "A").expect("lookup A").is_none());
            assert!(cube.shape_key(py, "B").expect("lookup B").is_none());
        });
    }
}
