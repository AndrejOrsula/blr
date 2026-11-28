//! Live round-trip for evaluated-geometry readback — run one-test-per-process in the bpy
//! container (`bpy` is thread-bound). Compile-verified locally with `--no-run`.

mod common;

#[cfg(test)]
mod tests {
    use crate::common;
    use blr::blr_sys::bpy::types::{
        NodeSocketColor, NodeSocketFloat, NodeSocketFloatFactor, ShaderNodeBackground,
        ShaderNodeBsdfPrincipled,
    };
    use blr::prelude::{
        Attribute_domain, BMesh, BlError, BlResult, BlendProject, BlenderSession, DataLayers,
        Modifier_type, Object, PrimitiveFill, PrimitiveUvs, PyObjectBase, SessionAccess,
        TorusRadii, bpy,
    };
    use blr::raw::blr_sys::bpy::types::NodeSocketColorMethods;
    use blr::{
        EvaluatedMesh, Material, Mesh, MeshAttributeExt, MeshExt, MeshGeometryExt,
        MeshPrimitivesExt, NodeExt, NodeTreeExt, ObjectExt, ObjectPrimitivesExt, SceneExt,
    };
    use pyo3::intern;
    use pyo3::prelude::{Bound, PyResult, Python};
    use pyo3::types::PyAnyMethods;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::marker::PhantomData;
    use std::panic::AssertUnwindSafe;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::{panic, thread};

    fn new_fixture_cube(access: SessionAccess<'_, '_>) -> BlResult<Object> {
        Object::try_new_mesh_primitive_cube(
            access,
            2.0,
            PrimitiveUvs::Generate,
            [0.0; 3],
            [0.0; 3],
            [1.0; 3],
        )
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn document_transition_abandons_old_mesh_without_clearing_fresh_mesh() {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _first = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let cube = new_fixture_cube(access)?;
            let graph = bpy::evaluated_depsgraph_get(py)?;
            let mut old = cube.evaluated_mesh(access, &graph)?;
            assert_eq!(old.positions(access)?.len(), 8);

            let _second = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let cube = new_fixture_cube(access)?;
            let graph = bpy::evaluated_depsgraph_get(py)?;
            let mut fresh = cube.evaluated_mesh(access, &graph)?;
            assert!(
                matches!(old.positions(access), Err(BlError::StaleDocument { .. })),
                "old mesh positions must reject a stale document"
            );
            assert!(
                matches!(old.close(access), Err(BlError::StaleDocument { .. })),
                "old mesh cleanup must reject a stale document"
            );
            drop(old);
            assert_eq!(fresh.positions(access)?.len(), 8);
            fresh.close(access)?;
            let mut next = cube.evaluated_mesh(access, &graph)?;
            assert_eq!(next.positions(access)?.len(), 8);
            next.close(access)
        })
        .expect("document-transition mesh lifecycle");
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn raw_depsgraph_evaluation_invalidates_held_evaluated_mesh() {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            // Evaluating the graph can free evaluated data and run depsgraph handlers, so a
            // temporary held across `blr::bpy::evaluated_depsgraph_get` must be refused.
            let (graph, invalidated) =
                held_mesh_invalidated_by(py, access, 0.0, || bpy::evaluated_depsgraph_get(py));
            let graph = graph?;
            assert!(
                invalidated,
                "a held evaluated mesh must be invalidated by raw depsgraph evaluation"
            );
            let cube = Object::try_new_mesh_primitive_cube(
                access,
                2.0,
                PrimitiveUvs::Generate,
                [3.0, 0.0, 0.0],
                [0.0; 3],
                [1.0; 3],
            )?;
            let mut fresh = cube.evaluated_mesh(access, &graph)?;
            assert_eq!(fresh.positions(access)?.len(), 8);
            fresh.close(access)
        })
        .expect("raw depsgraph evaluation invalidates held evaluated meshes");
    }

    /// Holds an evaluated temporary for a fresh cube at `x`, runs `mutate`, and reports whether
    /// both readback and cleanup of the held temporary refuse the invalidated slot afterwards.
    fn held_mesh_invalidated_by<T>(
        py: Python<'_>,
        access: SessionAccess<'_, '_>,
        x: f64,
        mutate: impl FnOnce() -> BlResult<T>,
    ) -> (BlResult<T>, bool) {
        let cube = Object::try_new_mesh_primitive_cube(
            access,
            2.0,
            PrimitiveUvs::Generate,
            [x, 0.0, 0.0],
            [0.0; 3],
            [1.0; 3],
        )
        .expect("probe cube");
        let depsgraph = bpy::evaluated_depsgraph_get(py).expect("depsgraph");
        let mut held = cube
            .evaluated_mesh(access, &depsgraph)
            .expect("held evaluated mesh");
        let result = mutate();
        let read_invalidated = matches!(
            held.positions(access),
            Err(BlError::ValueError(message)) if message.contains("invalidated")
        );
        let close_invalidated = matches!(
            held.close(access),
            Err(BlError::ValueError(message)) if message.contains("cleanup is unavailable")
        );
        (result, read_invalidated && close_invalidated)
    }

    fn assert_evaluated_positions_match_world_transform(
        py: Python<'_>,
        cube: &Object,
        positions: &[[f32; 3]],
    ) {
        assert!(
            positions
                .iter()
                .flatten()
                .all(|coordinate| coordinate.abs() < 1.0),
            "evaluated positions stay in mesh-local space despite the object's nonidentity transform"
        );
        let matrix_world = cube.bind(py).getattr("matrix_world").expect("world matrix");
        let mathutils = py.import(intern!(py, "mathutils")).expect("mathutils");
        let local = mathutils
            .getattr("Vector")
            .expect("Vector")
            .call1((positions[0],))
            .expect("local vector");
        let world: [f32; 3] = matrix_world
            .call_method1("__matmul__", (local,))
            .expect("transform local position")
            .extract()
            .expect("world position");
        assert!(
            (world[0] - positions[0][0] * 2.0 - 10.0).abs() < 1e-5,
            "world X coordinate: observed {}, expected {}",
            world[0],
            positions[0][0] * 2.0 + 10.0
        );
        assert!(
            (world[1] - positions[0][1] * 3.0 + 3.0).abs() < 1e-5,
            "world Y coordinate: observed {}, expected {}",
            world[1],
            positions[0][1] * 3.0 - 3.0
        );
        assert!(
            (world[2] - positions[0][2] * 4.0 - 5.0).abs() < 1e-5,
            "world Z coordinate: observed {}, expected {}",
            world[2],
            positions[0][2] * 4.0 + 5.0
        );
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn evaluated_geometry_round_trip() {
        use blr::ModifierExt;
        use blr::raw::blr_sys::bpy::types::SubsurfModifierMethods;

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

            // Base mesh readers: cube is 8 verts, 12 triangles, 6 quad faces.
            let base = Mesh::from_active(access).expect("active mesh");
            assert_eq!(base.positions(access).expect("base positions").len(), 8);
            assert_eq!(base.normals(access).expect("base normals").len(), 8);
            assert_eq!(base.triangles(access).expect("base triangles").len(), 12);
            let base_faces = base.polygon_indices(access).expect("base faces");
            assert_eq!(base_faces.len(), 6);
            assert!(
                base_faces.iter().all(|f| f.len() == 4),
                "base cube faces must be quads"
            );

            // A Subsurf level-1 modifier subdivides on evaluation.
            let modifier = cube
                .add_modifier(access, Modifier_type::Subsurf)
                .expect("add subsurf");
            modifier
                .as_subsurf(access)
                .expect("as subsurf")
                .set_levels(py, 1)
                .expect("set levels");
            cube.bind(py)
                .setattr("location", [10.0_f32, -3.0, 5.0])
                .expect("translate object");
            cube.bind(py)
                .setattr("scale", [2.0_f32, 3.0, 4.0])
                .expect("scale object");

            let depsgraph = bpy::evaluated_depsgraph_get(py).expect("depsgraph");

            // Evaluated view: modifier applied -> more than 8 vertices.
            let mut evaluated = cube
                .evaluated_mesh(access, &depsgraph)
                .expect("evaluated mesh");
            let eval_positions = evaluated.positions(access).expect("eval positions");
            assert!(
                eval_positions.len() > 8,
                "subsurf must add vertices (got {})",
                eval_positions.len()
            );
            assert_evaluated_positions_match_world_transform(py, &cube, &eval_positions);
            assert_eq!(
                evaluated.normals(access).expect("eval normals").len(),
                eval_positions.len()
            );
            let eval_triangles = evaluated.triangles(access).expect("eval triangles");
            assert_ne!(eval_triangles.len(), 0);
            let eval_faces = evaluated.polygon_indices(access).expect("eval faces");
            assert_ne!(eval_faces.len(), 0);
            assert!(
                eval_faces.iter().all(|f| f.len() >= 3),
                "evaluated faces need at least three vertices"
            );
            evaluated.close(access).expect("close evaluated mesh");
            assert!(evaluated.close(access).is_ok(), "close must be idempotent");
            assert!(
                matches!(
                    evaluated.positions(access),
                    Err(BlError::ResourceClosed {
                        resource: "EvaluatedMesh"
                    })
                ),
                "closed evaluated mesh positions must be unavailable"
            );

            // Owned snapshot path: same vertex count, auto-cleared, closure Result propagates.
            let owned_count = cube
                .with_evaluated_mesh(access, &depsgraph, DataLayers::Minimal, |access, mesh| {
                    Ok(mesh.positions(access)?.len())
                })
                .expect("with_evaluated_mesh");
            assert_eq!(owned_count, eval_positions.len());
        });
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn evaluated_empty_geometry_and_edge_face_attribute_domains() {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let empty =
                Object::try_new_mesh(access, [0.0; 3], [0.0; 3]).expect("empty mesh object");
            let depsgraph = bpy::evaluated_depsgraph_get(py).expect("depsgraph");
            let mut evaluated = empty
                .evaluated_mesh(access, &depsgraph)
                .expect("evaluated empty mesh");
            assert_eq!(
                evaluated.positions(access).expect("empty positions").len(),
                0
            );
            assert_eq!(evaluated.normals(access).expect("empty normals").len(), 0);
            assert_eq!(
                evaluated.triangles(access).expect("empty triangles").len(),
                0
            );
            assert_eq!(
                evaluated
                    .polygon_indices(access)
                    .expect("empty polygons")
                    .len(),
                0
            );
            evaluated.close(access).expect("close empty evaluated mesh");

            let cube = new_fixture_cube(access).expect("cube");
            let mesh = Mesh::from_active(access).expect("cube mesh");
            let attributes = mesh.bind(py).getattr("attributes").expect("attributes");
            let edge_count: usize = attributes
                .call_method1("domain_size", ("EDGE",))
                .expect("edge domain size")
                .extract::<usize>()
                .expect("edge count");
            let face_count: usize = attributes
                .call_method1("domain_size", ("FACE",))
                .expect("face domain size")
                .extract::<usize>()
                .expect("face count");
            assert_eq!(edge_count, 12);
            assert_eq!(face_count, 6);

            let edge_values: Vec<i32> = (0..edge_count)
                .map(|index| i32::try_from(index).expect("edge index fits i32") * 3 - 7)
                .collect();
            let edge_attribute = mesh
                .set_int_attribute(access, "edge_id", Attribute_domain::Edge, &edge_values)
                .expect("edge attribute");
            for (index, expected) in edge_values.iter().enumerate() {
                let actual: i32 = edge_attribute
                    .bind(py)
                    .getattr("data")
                    .expect("edge data")
                    .get_item(index)
                    .expect("edge value")
                    .getattr("value")
                    .expect("edge integer")
                    .extract()
                    .expect("edge value extraction");
                assert_eq!(actual, *expected, "edge attribute index {index}");
            }

            let face_values: Vec<i32> = (0..face_count)
                .map(|index| i32::try_from(index).expect("face index fits i32") * 5 + 2)
                .collect();
            let face_attribute = mesh
                .set_int_attribute(access, "face_id", Attribute_domain::Face, &face_values)
                .expect("face attribute");
            for (index, expected) in face_values.iter().enumerate() {
                let actual: i32 = face_attribute
                    .bind(py)
                    .getattr("data")
                    .expect("face data")
                    .get_item(index)
                    .expect("face value")
                    .getattr("value")
                    .expect("face integer")
                    .extract()
                    .expect("face value extraction");
                assert_eq!(actual, *expected, "face attribute index {index}");
            }

            // Attribute writes are structural mesh mutations and must invalidate a held temporary.
            let mut held = cube
                .evaluated_mesh(access, &depsgraph)
                .expect("evaluated cube");
            mesh.set_int_attribute(access, "face_id", Attribute_domain::Face, &face_values)
                .expect("rewrite face attribute");
            assert!(
                matches!(
                    held.positions(access),
                    Err(BlError::ValueError(message)) if message.contains("invalidated")
                ),
                "held mesh positions must reject invalidated geometry"
            );
            assert!(
                held.close(access).is_err(),
                "invalidated held mesh cleanup must fail"
            );
        });
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run with `--ignored` inside the bpy container"]
    fn evaluated_mesh_unsupported_object_failure_recovers() {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let empty = Object::try_new_empty(access, [0.0; 3], [0.0; 3]).expect("empty");
            let depsgraph = bpy::evaluated_depsgraph_get(py).expect("depsgraph");

            // Empty objects do not provide mesh geometry. `to_mesh` may fail before returning a
            // mesh (or return a non-mesh value depending on Blender's Python wrapper); either
            // outcome must release the one cleanup owner and return an error.
            assert!(
                empty.evaluated_mesh(access, &depsgraph).is_err(),
                "unsupported-object to_mesh must fail"
            );

            // A failed unsupported acquisition must not poison unrelated valid mesh evaluation.
            let cube = Object::try_new_mesh_primitive_cube(
                access,
                2.0,
                PrimitiveUvs::Generate,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )
            .expect("cube");
            let mut evaluated = cube
                .evaluated_mesh(access, &depsgraph)
                .expect("mesh evaluation after unsupported failure");
            assert_eq!(evaluated.positions(access).expect("positions").len(), 8);
            evaluated.close(access).expect("close recovered mesh");
        });
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run with `--ignored` inside the bpy container"]
    fn with_evaluated_mesh_closes_after_callback_panic() {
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
            let depsgraph = bpy::evaluated_depsgraph_get(py).expect("depsgraph");

            let panic_result = panic::catch_unwind(AssertUnwindSafe(|| {
                cube.with_evaluated_mesh(
                    access,
                    &depsgraph,
                    DataLayers::Minimal,
                    |_access, _mesh| -> BlResult<()> { panic!("callback panic") },
                )
                .expect("callback should panic");
            }));
            assert!(panic_result.is_err(), "callback panic must be resumed");

            let count = cube
                .with_evaluated_mesh(access, &depsgraph, DataLayers::Minimal, |access, mesh| {
                    Ok(mesh.positions(access)?.len())
                })
                .expect("a second owned evaluation should work after panic cleanup");
            assert_eq!(count, 8);
        });
    }

    /// Regression test for the mesh-parent identity bug: before the fix, `find_parent_object`
    /// matched by name substring so an object named "Cube" would be returned for a mesh that
    /// belongs to "Cube.001". The fix uses stable RNA pointers, which remain comparable when
    /// Blender returns fresh Python wrappers for the same object or mesh.
    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn find_parent_object_uses_identity_not_substring() {
        use blr::raw::blr_sys::bpy::types::IDMethods;

        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");

            // Create two cubes; Blender auto-names them "Cube" and "Cube.001" — the second name
            // starts with the first, which was the trigger for the old name-substring bug.
            let cube1 = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )
            .expect("cube1");
            let cube2 = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [3.0, 0.0, 0.0],
                [0.0; 3],
                [1.0; 3],
            )
            .expect("cube2");

            let name1 = cube1.name(py).expect("cube1 name");
            let name2 = cube2.name(py).expect("cube2 name");
            // Guard: name2 must start with name1 (classic bug trigger: "Cube.001" starts with "Cube").
            assert!(
                name2.starts_with(&name1),
                "test precondition: '{name2}' must start with '{name1}'"
            );

            // Retrieve each object's mesh data-block.
            let mesh1: Mesh = cube1
                .bind(py)
                .getattr("data")
                .expect("cube1 data")
                .extract::<Mesh>()
                .expect("mesh1");
            let mesh2: Mesh = cube2
                .bind(py)
                .getattr("data")
                .expect("cube2 data")
                .extract::<Mesh>()
                .expect("mesh2");

            // find_parent_object on mesh2 must return cube2, NOT cube1 (which is what the old
            // substring match would have returned, since "Cube" is a prefix of "Cube.001").
            let parent2 = mesh2
                .find_parent_object(access)
                .expect("find_parent_object mesh2")
                .expect("mesh2 must have a parent object");
            let cube2_pointer =
                common::rna_pointer(cube2.bind(py).as_any()).expect("cube2 pointer");
            assert!(
                common::rna_pointer(parent2.bind(py).as_any()).expect("parent2 pointer")
                    == cube2_pointer,
                "find_parent_object must use stable RNA identity: expected '{name2}', \
                 but a substring match would return '{name1}'"
            );
            let mesh2_parents = mesh2.parent_objects(access).expect("parent_objects mesh2");
            assert_eq!(mesh2_parents.len(), 1, "mesh2 must have exactly one parent");
            assert_eq!(
                common::rna_pointer(mesh2_parents[0].bind(py).as_any())
                    .expect("parent list pointer"),
                cube2_pointer,
                "parent_objects must use stable RNA identity"
            );

            // And mesh1's parent must be cube1.
            let parent1 = mesh1
                .find_parent_object(access)
                .expect("find_parent_object mesh1")
                .expect("mesh1 must have a parent object");
            let cube1_pointer =
                common::rna_pointer(cube1.bind(py).as_any()).expect("cube1 pointer");
            assert!(
                common::rna_pointer(parent1.bind(py).as_any()).expect("parent1 pointer")
                    == cube1_pointer,
                "find_parent_object for mesh1 must return cube1"
            );
        });
    }

    /// Regression test for bug #7: `add_primitive_*` methods entered edit mode but never exited,
    /// so (a) the new geometry was not committed back to the mesh data-block and (b) the object
    /// was left stranded in edit mode. After the fix the geometry must be immediately readable and
    /// the object's mode must be `"OBJECT"`.
    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn add_primitive_exits_edit_mode_and_commits_geometry() {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");

            // Create an empty mesh object (no geometry yet — 0 vertices).
            let obj =
                Object::try_new_mesh(access, [0.0; 3], [0.0; 3]).expect("new empty mesh object");
            let mesh: Mesh = obj
                .bind(py)
                .getattr(pyo3::intern!(py, "data"))
                .expect("obj.data")
                .extract::<Mesh>()
                .expect("Mesh");

            // Before: no vertices.
            let verts_before = mesh
                .bind(py)
                .getattr(pyo3::intern!(py, "vertices"))
                .expect("vertices")
                .len()
                .expect("len");
            assert_eq!(verts_before, 0, "fresh mesh must start with 0 vertices");

            // Act: add a 32-vertex circle into the mesh.
            mesh.add_primitive_circle(
                access,
                32,
                1.0,
                PrimitiveFill::Nothing,
                PrimitiveUvs::Skip,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )
            .expect("add_primitive_circle");

            // Assert (a): geometry was committed — vertices are now readable immediately.
            let verts_after = mesh
                .bind(py)
                .getattr(pyo3::intern!(py, "vertices"))
                .expect("vertices after")
                .len()
                .expect("len after");
            assert_eq!(
                verts_after, 32,
                "circle primitive must commit 32 vertices; got {verts_after}"
            );

            // Assert (b): object mode was restored to OBJECT (no mode leak).
            let mode: String = obj
                .bind(py)
                .getattr(pyo3::intern!(py, "mode"))
                .expect("mode attr")
                .extract::<String>()
                .expect("mode string");
            assert_eq!(
                mode, "OBJECT",
                "add_primitive_circle must leave object in OBJECT mode"
            );
        });
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn edit_mode_torus_adder_is_visible_in_evaluated_mesh() {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let object =
                Object::try_new_mesh(access, [0.0; 3], [0.0; 3]).expect("empty mesh object");
            let mesh: Mesh = object
                .bind(py)
                .getattr("data")
                .expect("object data")
                .extract()
                .expect("mesh data");

            mesh.add_primitive_torus(
                access,
                [0.0; 3],
                [0.0; 3],
                8,
                6,
                TorusRadii::MajorMinor {
                    major_radius: 1.0,
                    minor_radius: 0.25,
                },
                PrimitiveUvs::Skip,
            )
            .expect("add torus in Edit mode");

            let depsgraph = bpy::evaluated_depsgraph_get(py).expect("depsgraph");
            let mut evaluated = object
                .evaluated_mesh(access, &depsgraph)
                .expect("evaluated torus mesh");
            let positions = evaluated.positions(access).expect("torus positions");
            assert_eq!(
                positions.len(),
                8 * 6,
                "torus adder must write every vertex"
            );
            let triangles = evaluated.triangles(access).expect("torus triangles");
            assert_eq!(triangles.len(), 2 * 8 * 6, "torus quads must triangulate");
            let faces = evaluated
                .polygon_indices(access)
                .expect("torus polygon indices");
            assert_eq!(faces.len(), 8 * 6);
            assert!(
                faces.iter().all(|face| face.len() == 4),
                "evaluated torus faces must be quads"
            );
            evaluated.close(access).expect("close evaluated torus mesh");
        });
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn evaluated_mesh_rejects_nested_acquisition_without_replacing_slot() {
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
            let depsgraph = bpy::evaluated_depsgraph_get(py).expect("depsgraph");

            let mut outer = cube.evaluated_mesh(access, &depsgraph).expect("outer mesh");
            let nested = cube.evaluated_mesh(access, &depsgraph);
            assert!(
                matches!(
                    nested,
                    Err(BlError::ValueError(message))
                        if message.contains("already has an outstanding")
                ),
                "nested evaluated mesh reservation must be rejected"
            );
            assert_eq!(outer.positions(access).expect("outer positions").len(), 8);
            outer.close(access).expect("close outer mesh");

            let mut after_close = cube
                .evaluated_mesh(access, &depsgraph)
                .expect("slot released after close");
            assert_eq!(
                after_close
                    .positions(access)
                    .expect("after-close positions")
                    .len(),
                8
            );
            after_close.close(access).expect("close after-close mesh");
        });
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    #[expect(
        clippy::too_many_lines,
        reason = "linear live-Blender scenario reads clearest as one sequence"
    )]
    fn held_evaluated_mesh_is_invalidated_by_non_node_mutations() {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let bmesh_cube = Object::try_new_mesh_primitive_cube(
                access,
                2.0,
                PrimitiveUvs::Generate,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )
            .expect("BMesh route cube");
            let bmesh_mesh: Mesh = bmesh_cube
                .bind(py)
                .getattr("data")
                .expect("cube data")
                .extract()
                .expect("mesh data");
            let frame_cube = Object::try_new_mesh_primitive_cube(
                access,
                2.0,
                PrimitiveUvs::Generate,
                [3.0, 0.0, 0.0],
                [0.0; 3],
                [1.0; 3],
            )
            .expect("frame route cube");
            let attribute_cube = Object::try_new_mesh_primitive_cube(
                access,
                2.0,
                PrimitiveUvs::Generate,
                [6.0, 0.0, 0.0],
                [0.0; 3],
                [1.0; 3],
            )
            .expect("attribute route cube");
            let attribute_mesh: Mesh = attribute_cube
                .bind(py)
                .getattr("data")
                .expect("attribute cube data")
                .extract()
                .expect("attribute mesh data");
            let transform_cube = Object::try_new_mesh_primitive_cube(
                access,
                2.0,
                PrimitiveUvs::Generate,
                [9.0, 0.0, 0.0],
                [0.0; 3],
                [1.0; 3],
            )
            .expect("transform route cube");
            let depsgraph = bpy::evaluated_depsgraph_get(py).expect("depsgraph");
            let scene = bpy::context::scene(py)
                .expect("context scene query")
                .expect("active scene");

            let mut bmesh_held = bmesh_cube
                .evaluated_mesh(access, &depsgraph)
                .expect("BMesh route evaluated mesh");
            let mut bmesh = BMesh::from_mesh(access, &bmesh_mesh).expect("BMesh from mesh");
            bmesh.to_mesh(access, &bmesh_mesh).expect("BMesh to mesh");
            bmesh.close(access).expect("close BMesh");
            assert!(
                matches!(
                    bmesh_held.positions(access),
                    Err(BlError::ValueError(message)) if message.contains("invalidated")
                ),
                "held mesh positions must reject BMesh invalidation"
            );
            assert!(
                bmesh_held.close(access).is_err(),
                "BMesh-invalidated mesh cleanup must fail"
            );

            let mut frame_held = frame_cube
                .evaluated_mesh(access, &depsgraph)
                .expect("frame route evaluated mesh");
            scene.set_frame(access, 2).expect("set frame");
            assert!(
                matches!(
                    frame_held.positions(access),
                    Err(BlError::ValueError(message)) if message.contains("invalidated")
                ),
                "held mesh positions must reject frame invalidation"
            );
            assert!(
                frame_held.close(access).is_err(),
                "frame-invalidated mesh cleanup must fail"
            );

            let mut attribute_held = attribute_cube
                .evaluated_mesh(access, &depsgraph)
                .expect("attribute route evaluated mesh");
            attribute_mesh
                .set_float_attribute(
                    access,
                    "evaluated_invalidation_probe",
                    Attribute_domain::Point,
                    &[0.25; 8],
                )
                .expect("set attribute");
            assert!(
                matches!(
                    attribute_held.positions(access),
                    Err(BlError::ValueError(message)) if message.contains("invalidated")
                ),
                "held mesh positions must reject attribute invalidation"
            );
            assert!(
                attribute_held.close(access).is_err(),
                "attribute-invalidated mesh cleanup must fail"
            );

            let mut transform_held = transform_cube
                .evaluated_mesh(access, &depsgraph)
                .expect("transform route evaluated mesh");
            transform_cube
                .translate(access, [0.25, 0.0, 0.0])
                .expect("translate");
            assert!(
                matches!(
                    transform_held.positions(access),
                    Err(BlError::ValueError(message)) if message.contains("invalidated")
                ),
                "held mesh positions must reject transform invalidation"
            );
            assert!(
                transform_held.close(access).is_err(),
                "transform-invalidated mesh cleanup must fail"
            );
        });
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    #[allow(
        clippy::float_cmp,
        reason = "rollback must restore the exact previously stored socket floats"
    )]
    fn held_evaluated_mesh_is_invalidated_by_material_pbr_writes() {
        use blr::MaterialExt;
        use blr::raw::blr_sys::bpy::types::NodeSocketFloatFactorMethods;

        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let material =
                Material::try_new(access, "PBR Reservation Invalidation").expect("material");
            let bsdf = material
                .shader_node_tree(access)
                .expect("material tree")
                .find_node_of::<ShaderNodeBsdfPrincipled>(access)
                .expect("Principled BSDF");
            let base_color = bsdf
                .input_as::<NodeSocketColor>(access, "Base Color")
                .expect("Base Color socket");
            let metallic = bsdf
                .input_as::<NodeSocketFloatFactor>(access, "Metallic")
                .expect("Metallic socket");
            let roughness = bsdf
                .input_as::<NodeSocketFloatFactor>(access, "Roughness")
                .expect("Roughness socket");
            let pbr_values = || {
                (
                    base_color.default_value(py).expect("Base Color value"),
                    metallic.default_value(py).expect("Metallic value"),
                    roughness.default_value(py).expect("Roughness value"),
                )
            };

            let (success, success_invalidated) = held_mesh_invalidated_by(py, access, 0.0, || {
                material.set_pbr(access, [0.2, 0.4, 0.6, 1.0], 0.25, 0.75)
            });
            success.expect("in-range set_pbr");
            let committed = pbr_values();
            assert_eq!(committed.1, 0.25, "Metallic round-trip");
            assert_eq!(committed.2, 0.75, "Roughness round-trip");

            // The first write fails its readback (Blender clamps the negative channel), so only
            // the Base Color write and its restoration were dispatched.
            let (first, first_invalidated) = held_mesh_invalidated_by(py, access, 3.0, || {
                material.set_pbr(access, [-0.5, 0.2, 0.3, 1.0], 0.5, 0.5)
            });
            let first = first.expect_err("Blender clamps a negative Base Color channel");
            assert!(
                matches!(
                    first,
                    BlError::PartialMutation {
                        operation: "set material PBR",
                        completed_steps: 0,
                        ..
                    }
                ),
                "a clamped first write must be a partial mutation: {first:?}"
            );
            assert_eq!(pbr_values(), committed, "first-write rollback is exact");

            // A later write fails after Base Color was committed: Blender stores the finite
            // out-of-f32-range Metallic request as f32::MAX, so readback rejects it and both
            // sockets are restored.
            let (later, later_invalidated) = held_mesh_invalidated_by(py, access, 6.0, || {
                material.set_pbr(access, [0.9, 0.8, 0.7, 1.0], 1e39, 0.5)
            });
            let later = later.expect_err("Blender clamps Metallic to the f32 range");
            assert!(
                matches!(
                    later,
                    BlError::PartialMutation {
                        operation: "set material PBR",
                        completed_steps: 1,
                        ..
                    }
                ),
                "a clamped Metallic write must be a partial mutation: {later:?}"
            );
            assert_eq!(pbr_values(), committed, "later-write rollback is exact");

            assert_eq!(
                (success_invalidated, first_invalidated, later_invalidated),
                (true, true, true),
                "successful set_pbr, a failed first write with its restoration and a failed later \
                 write with its restorations must each invalidate a held reservation"
            );
        });
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    #[allow(
        clippy::float_cmp,
        reason = "rollback must restore the exact previously stored socket floats"
    )]
    fn held_evaluated_mesh_is_invalidated_by_world_background_writes() {
        use blr::WorldExt;
        use blr::raw::blr_sys::bpy::types::NodeSocketFloatMethods;

        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let world = bpy::context::scene(py)
                .expect("context scene query")
                .expect("active scene")
                .ensure_world(access)
                .expect("scene world");
            let background = world
                .shader_node_tree(access)
                .expect("world tree")
                .find_node_of::<ShaderNodeBackground>(access)
                .expect("Background node");
            let color = background
                .input_as::<NodeSocketColor>(access, "Color")
                .expect("Color socket");
            let strength = background
                .input_as::<NodeSocketFloat>(access, "Strength")
                .expect("Strength socket");
            let background_values = || {
                (
                    color.default_value(py).expect("Color value"),
                    strength.default_value(py).expect("Strength value"),
                )
            };

            let (success, success_invalidated) = held_mesh_invalidated_by(py, access, 0.0, || {
                world.set_background(access, [0.05, 0.05, 0.08, 1.0], 1.5)
            });
            success.expect("in-range set_background");
            let committed = background_values();
            assert_eq!(committed.1, 1.5, "Strength round-trip");

            let (failure, failure_invalidated) = held_mesh_invalidated_by(py, access, 3.0, || {
                world.set_background(access, [-0.5, 0.2, 0.3, 1.0], 1.0)
            });
            let failure = failure.expect_err("Blender clamps a negative Color channel");
            assert!(
                matches!(
                    failure,
                    BlError::PartialMutation {
                        operation: "set world background",
                        completed_steps: 0,
                        ..
                    }
                ),
                "a clamped Color write must be a partial mutation: {failure:?}"
            );
            assert_eq!(background_values(), committed, "Color rollback is exact");

            assert_eq!(
                (success_invalidated, failure_invalidated),
                (true, true),
                "successful set_background and a failed write with its restoration must each \
                 invalidate a held reservation"
            );
        });
    }

    #[derive(Clone)]
    struct FrameChangeCallbackState {
        session: Rc<BlenderSession>,
        held: Rc<RefCell<EvaluatedMesh>>,
        observed: Rc<RefCell<Vec<String>>>,
        list: &'static str,
    }

    static NEXT_FRAME_CHANGE_TOKEN: AtomicUsize = AtomicUsize::new(1);

    std::thread_local! {
        static FRAME_CHANGE_CALLBACKS: RefCell<HashMap<usize, FrameChangeCallbackState>> =
            RefCell::new(HashMap::new());
    }

    /// Keeps non-`Send` callback state on its registering thread. Python closures retain only
    /// the integer key, so invocation on another thread safely finds no state.
    #[must_use = "dropping the token unregisters the callback state"]
    struct FrameChangeToken {
        key: usize,
        _owner_thread: PhantomData<Rc<()>>,
    }

    impl FrameChangeToken {
        fn register(state: FrameChangeCallbackState) -> Self {
            let mut key = NEXT_FRAME_CHANGE_TOKEN.load(Ordering::Relaxed);
            loop {
                let next = key
                    .checked_add(1)
                    .expect("frame-change callback token overflow");
                match NEXT_FRAME_CHANGE_TOKEN.compare_exchange_weak(
                    key,
                    next,
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => break,
                    Err(current) => key = current,
                }
            }
            FRAME_CHANGE_CALLBACKS.with(|callbacks| {
                let previous = callbacks.borrow_mut().insert(key, state);
                assert!(previous.is_none(), "frame-change callback token reused");
            });
            Self {
                key,
                _owner_thread: PhantomData,
            }
        }
    }

    impl Drop for FrameChangeToken {
        fn drop(&mut self) {
            // Drop the payload after releasing the TLS borrow: resource destructors may re-enter
            // Python.
            let removed =
                FRAME_CHANGE_CALLBACKS.with(|callbacks| callbacks.borrow_mut().remove(&self.key));
            drop(removed);
        }
    }

    fn frame_change_callback_state(key: usize) -> Option<FrameChangeCallbackState> {
        FRAME_CHANGE_CALLBACKS.with(|callbacks| callbacks.borrow().get(&key).cloned())
    }

    /// `set_frame` must invalidate a held evaluated mesh before `frame_set` runs Python
    /// frame-change handlers, not only after it returns.
    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    #[expect(
        clippy::too_many_lines,
        reason = "Keep callback safety and frame invalidation oracles in one live fixture"
    )]
    fn frame_change_handlers_cannot_read_held_evaluated_mesh() {
        use pyo3::exceptions::PyRuntimeError;
        use pyo3::types::{PyCFunction, PyDict, PyTuple};

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = Rc::new(BlenderSession::from_attached(py)?);
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let cube = Object::try_new_mesh_primitive_cube(
                access,
                2.0,
                PrimitiveUvs::Generate,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )?;
            let graph = bpy::evaluated_depsgraph_get(py)?;
            let held = Rc::new(RefCell::new(cube.evaluated_mesh(access, &graph)?));
            assert_eq!(held.borrow().positions(access)?.len(), 8);
            let observed: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));

            let handlers = py.import("bpy")?.getattr("app")?.getattr("handlers")?;
            let mut registered = Vec::new();
            for list in ["frame_change_pre", "frame_change_post"] {
                let state = FrameChangeToken::register(FrameChangeCallbackState {
                    session: Rc::clone(&session),
                    held: Rc::clone(&held),
                    observed: Rc::clone(&observed),
                    list,
                });
                let key = state.key;
                let handler = PyCFunction::new_closure(
                    py,
                    None,
                    None,
                    move |args: &Bound<'_, PyTuple>,
                          _kwargs: Option<&Bound<'_, PyDict>>|
                          -> PyResult<()> {
                        let Some(state) = frame_change_callback_state(key) else {
                            return Err(PyRuntimeError::new_err(
                                "frame-change handler invoked outside its owner-thread scope",
                            ));
                        };
                        let outcome = match state.session.access(args.py()) {
                            Ok(access) => match state.held.borrow().positions(access) {
                                Ok(positions) => {
                                    format!("{}: read {}", state.list, positions.len())
                                }
                                Err(BlError::ValueError(message))
                                    if message.contains("invalidated") =>
                                {
                                    format!("{}: invalidated", state.list)
                                }
                                Err(error) => format!("{}: {error:?}", state.list),
                            },
                            Err(error) => format!("{}: access {error:?}", state.list),
                        };
                        state.observed.borrow_mut().push(outcome);
                        Ok(())
                    },
                )?;
                handlers
                    .getattr(list)?
                    .call_method1("append", (&handler,))?;
                registered.push((list, handler, state));
            }

            let off_thread_handler = registered[0].1.clone().unbind();
            let off_thread_rejected = py.detach(move || {
                thread::spawn(move || {
                    Python::attach(|py| {
                        let rejected = matches!(
                            off_thread_handler.bind(py).call0(),
                            Err(error) if error.is_instance_of::<PyRuntimeError>(py)
                        );
                        drop(off_thread_handler);
                        rejected
                    })
                })
                .join()
                .expect("off-thread callback probe")
            });
            assert!(
                off_thread_rejected,
                "off-thread callback must return PyRuntimeError before accessing owner-thread state"
            );
            assert!(
                observed.borrow().is_empty(),
                "off-thread callback must not add an observation"
            );

            let scene = bpy::context::scene(py)?.expect("active scene");
            let frame = scene.set_frame(access, 2);
            for (list, handler, _state) in &registered {
                handlers
                    .getattr(*list)?
                    .call_method1("remove", (handler,))?;
            }
            frame?;

            assert_eq!(
                *observed.borrow(),
                [
                    "frame_change_pre: invalidated",
                    "frame_change_post: invalidated"
                ],
                "frame-change handlers must not read a reservation that frame_set is about to \
                 stale"
            );
            assert!(
                matches!(
                    held.borrow().positions(access),
                    Err(BlError::ValueError(message)) if message.contains("invalidated")
                ),
                "frame-change handlers must observe held mesh invalidation"
            );
            assert!(
                held.borrow_mut().close(access).is_err(),
                "frame-invalidated mesh cleanup must fail"
            );

            let observations_after_frame = observed.borrow().clone();
            let stale_handler = registered[0].1.clone().unbind();
            drop(registered);
            let stale_callback_rejected = matches!(
                stale_handler.bind(py).call0(),
                Err(error) if error.is_instance_of::<PyRuntimeError>(py)
            );
            assert!(
                stale_callback_rejected,
                "stale callback must return PyRuntimeError after its token is dropped"
            );
            assert_eq!(
                *observed.borrow(),
                observations_after_frame,
                "stale callback must not add an observation"
            );
            Ok(())
        })
        .expect("frame-change handler probe");
    }
}
