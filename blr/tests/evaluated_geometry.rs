//! Live round-trip for evaluated-geometry readback — run one-test-per-process in the bpy
//! container (`bpy` is thread-bound). Compile-verified locally with `--no-run`.

#[cfg(test)]
mod tests {
    use blr::prelude::*;
    use blr::{Mesh, Modifier_type, Object};
    use pyo3::prelude::*;

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn evaluated_geometry_round_trip() {
        Python::initialize();
        Python::attach(|py| {
            let _blend = BlendProject::empty(py).expect("factory reset");
            let cube = Object::new_mesh_primitive_cube(py, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3])
                .expect("cube");

            // Base mesh readers: cube is 8 verts, 12 triangles, 6 quad faces.
            let base = Mesh::try_from_active(py).expect("active mesh");
            assert_eq!(base.positions(py).expect("base positions").len(), 8);
            assert_eq!(base.normals(py).expect("base normals").len(), 8);
            assert_eq!(base.triangles(py).expect("base triangles").len(), 12);
            let base_faces = base.polygon_indices(py).expect("base faces");
            assert_eq!(base_faces.len(), 6);
            assert!(base_faces.iter().all(|f| f.len() == 4));

            // A Subsurf level-1 modifier subdivides on evaluation.
            let modifier = cube
                .add_modifier(py, Modifier_type::Subsurf)
                .expect("add subsurf");
            modifier
                .as_subsurf(py)
                .expect("as subsurf")
                .set_levels(py, 1)
                .expect("set levels");

            let depsgraph = blr::bpy::evaluated_depsgraph_get(py).expect("depsgraph");

            // Evaluated view: modifier applied -> more than 8 vertices.
            let evaluated = cube.evaluated_mesh(py, &depsgraph).expect("evaluated mesh");
            let eval_positions = evaluated.positions(py).expect("eval positions");
            assert!(
                eval_positions.len() > 8,
                "subsurf must add vertices (got {})",
                eval_positions.len()
            );
            assert_eq!(
                evaluated.normals(py).expect("eval normals").len(),
                eval_positions.len()
            );
            assert!(!evaluated.triangles(py).expect("eval triangles").is_empty());
            let eval_faces = evaluated.polygon_indices(py).expect("eval faces");
            assert!(!eval_faces.is_empty());
            assert!(eval_faces.iter().all(|f| f.len() >= 3));

            // Owned snapshot path: same vertex count, auto-cleared, closure Result propagates.
            let owned_count = cube
                .with_evaluated_mesh(py, &depsgraph, false, |py, mesh| {
                    Ok(mesh.positions(py)?.len())
                })
                .expect("with_evaluated_mesh");
            assert_eq!(owned_count, eval_positions.len());
        });
    }
}
