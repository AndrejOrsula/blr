//! Live tests for the mesh-primitive ergonomics: every `ObjectPrimitivesExt` constructor yields a
//! mesh object with geometry, and every `MeshPrimitivesExt` adder grows an existing mesh.
//!
//! `#[ignore]`d because they need a live embedded `bpy`; run with
//! `bash scripts/run_live_tests.sh --only primitives` in the bpy container.

#[cfg(test)]
mod tests {
    use blr::BlResult;
    use blr::prelude::*;
    use blr::types::{Mesh, Object};
    use pyo3::prelude::*;
    use std::collections::BTreeSet;
    use std::ffi::CString;

    #[derive(Debug, Eq, PartialEq)]
    struct ContextOracle {
        selected: BTreeSet<i64>,
        active: Option<i64>,
    }

    fn object_session_uid(py: Python<'_>, object: &Object) -> BlResult<i64> {
        Ok(object
            .bind(py)
            .getattr(pyo3::intern!(py, "session_uid"))?
            .extract()?)
    }

    fn context_oracle(py: Python<'_>) -> BlResult<ContextOracle> {
        let selected = bpy::context_manifest::selected_objects(py)?
            .iter()
            .map(|object| object_session_uid(py, object))
            .collect::<BlResult<BTreeSet<_>>>()?;
        let active = bpy::context_manifest::active_object(py)?
            .as_ref()
            .map(|object| object_session_uid(py, object))
            .transpose()?;
        Ok(ContextOracle { selected, active })
    }

    fn select_object(py: Python<'_>, object: &Object, selected: bool) -> BlResult<()> {
        object
            .bind(py)
            .call_method1(pyo3::intern!(py, "select_set"), (selected,))?;
        Ok(())
    }

    fn object_vertex_count(py: Python, object: &Object) -> BlResult<usize> {
        Ok(object
            .bind(py)
            .getattr("data")?
            .getattr("vertices")?
            .len()?)
    }

    fn mesh_vertex_count(py: Python, mesh: &Mesh) -> BlResult<usize> {
        Ok(mesh.bind(py).getattr("vertices")?.len()?)
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn object_primitive_constructors_yield_geometry() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let z = [0.0, 0.0, 0.0];
            let one = [1.0, 1.0, 1.0];
            let data = py.import("bpy")?.getattr("data")?;
            let objects = data.getattr("objects")?;
            let meshes = data.getattr("meshes")?;
            let object_count = objects.len()?;
            let mesh_count = meshes.len()?;

            // Every constructor must produce a mesh object with vertices.
            let circle =
                Object::new_mesh_primitive_circle(access, 16, 1.0, "NGON", true, z, z, one)?;
            assert!(object_vertex_count(py, &circle)? > 0, "circle has vertices");

            let cone = Object::new_mesh_primitive_cone(
                access, 16, 1.0, 0.0, 2.0, "NGON", true, z, z, one,
            )?;
            assert!(object_vertex_count(py, &cone)? > 0, "cone has vertices");

            let cylinder =
                Object::new_mesh_primitive_cylinder(access, 16, 1.0, 2.0, "NGON", true, z, z, one)?;
            assert!(
                object_vertex_count(py, &cylinder)? > 0,
                "cylinder has vertices"
            );

            let grid = Object::new_mesh_primitive_grid(access, 4, 4, 2.0, true, z, z, one)?;
            assert!(object_vertex_count(py, &grid)? > 0, "grid has vertices");

            let ico = Object::new_mesh_primitive_ico_sphere(access, 2, 1.0, true, z, z, one)?;
            assert!(
                object_vertex_count(py, &ico)? > 0,
                "ico_sphere has vertices"
            );

            let monkey = Object::new_mesh_primitive_monkey(access, 2.0, true, z, z, one)?;
            assert!(object_vertex_count(py, &monkey)? > 0, "monkey has vertices");

            let plane = Object::new_mesh_primitive_plane(access, 2.0, true, z, z, one)?;
            assert!(object_vertex_count(py, &plane)? > 0, "plane has vertices");

            let torus = Object::new_mesh_primitive_torus(
                access,
                z,
                z,
                12,
                6,
                "MAJOR_MINOR",
                1.0,
                0.25,
                1.25,
                0.75,
                true,
            )?;
            assert!(object_vertex_count(py, &torus)? > 0, "torus has vertices");

            let uv = Object::new_mesh_primitive_uv_sphere(access, 16, 8, 1.0, true, z, z, one)?;
            assert!(object_vertex_count(py, &uv)? > 0, "uv_sphere has vertices");
            assert_eq!(objects.len()?, object_count + 9);
            assert_eq!(meshes.len()?, mesh_count + 9);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn mesh_primitive_adders_grow_geometry() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let z = [0.0, 0.0, 0.0];
            let one = [1.0, 1.0, 1.0];

            // Start from a cube object and append primitives to ITS mesh; each adder must strictly
            // grow the vertex count (the new geometry is committed on the edit-mode exit).
            let cube = Object::new_mesh_primitive_cube(access, 2.0, true, z, z, one)?;
            let mesh = Mesh::from_active(access)?;
            let anchor = Object::new_empty(access, [3.0, 0.0, 0.0], z)?;
            select_object(py, &cube, true)?;
            select_object(py, &anchor, true)?;
            anchor.set_active(access)?;
            let context_before = context_oracle(py)?;
            let mut count = mesh_vertex_count(py, &mesh)?;

            mesh.add_primitive_circle(access, 16, 1.0, "NOTHING", true, z, z, one)?;
            assert_eq!(
                context_oracle(py)?,
                context_before,
                "circle context restoration"
            );
            let next = mesh_vertex_count(py, &mesh)?;
            assert!(next > count, "circle grows geometry");
            count = next;

            mesh.add_primitive_cone(access, 16, 1.0, 0.0, 2.0, "NGON", true, z, z, one)?;
            assert_eq!(
                context_oracle(py)?,
                context_before,
                "cone context restoration"
            );
            let next = mesh_vertex_count(py, &mesh)?;
            assert!(next > count, "cone grows geometry");
            count = next;

            mesh.add_primitive_cylinder(access, 16, 1.0, 2.0, "NGON", true, z, z, one)?;
            assert_eq!(
                context_oracle(py)?,
                context_before,
                "cylinder context restoration"
            );
            let next = mesh_vertex_count(py, &mesh)?;
            assert!(next > count, "cylinder grows geometry");
            count = next;

            mesh.add_primitive_grid(access, 4, 4, 2.0, true, z, z, one)?;
            assert_eq!(
                context_oracle(py)?,
                context_before,
                "grid context restoration"
            );
            let next = mesh_vertex_count(py, &mesh)?;
            assert!(next > count, "grid grows geometry");
            count = next;

            mesh.add_primitive_ico_sphere(access, 2, 1.0, true, z, z, one)?;
            assert_eq!(
                context_oracle(py)?,
                context_before,
                "icosphere context restoration"
            );
            let next = mesh_vertex_count(py, &mesh)?;
            assert!(next > count, "ico_sphere grows geometry");
            count = next;

            mesh.add_primitive_monkey(access, 1.0, true, z, z, one)?;
            assert_eq!(
                context_oracle(py)?,
                context_before,
                "monkey context restoration"
            );
            let next = mesh_vertex_count(py, &mesh)?;
            assert!(next > count, "monkey grows geometry");
            count = next;

            mesh.add_primitive_plane(access, 2.0, true, z, z, one)?;
            assert_eq!(
                context_oracle(py)?,
                context_before,
                "plane context restoration"
            );
            let next = mesh_vertex_count(py, &mesh)?;
            assert!(next > count, "plane grows geometry");
            count = next;

            mesh.add_primitive_uv_sphere(access, 16, 8, 1.0, true, z, z, one)?;
            assert_eq!(
                context_oracle(py)?,
                context_before,
                "uv sphere context restoration"
            );
            let next = mesh_vertex_count(py, &mesh)?;
            assert!(next > count, "uv_sphere grows geometry");
            count = next;

            mesh.add_primitive_torus(
                access,
                z,
                z,
                12,
                6,
                "MAJOR_MINOR",
                1.0,
                0.25,
                1.25,
                0.75,
                true,
            )?;
            assert_eq!(
                context_oracle(py)?,
                context_before,
                "torus context restoration"
            );
            let next = mesh_vertex_count(py, &mesh)?;
            assert!(next > count, "torus grows geometry");
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn invalid_edit_primitive_inputs_do_not_mutate_mode_or_geometry() {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let object = Object::new_mesh(access, [0.0; 3], [0.0; 3]).expect("empty mesh object");
            let mesh: Mesh = object
                .bind(py)
                .getattr(pyo3::intern!(py, "data"))
                .expect("object data")
                .extract::<Mesh>()
                .expect("mesh data");

            let assert_unchanged = |label: &str| {
                let mode: String = object
                    .bind(py)
                    .getattr(pyo3::intern!(py, "mode"))
                    .expect("object mode")
                    .extract::<String>()
                    .expect("mode string");
                assert_eq!(mode, "OBJECT", "{label} must not enter Edit mode");
                assert_eq!(
                    mesh_vertex_count(py, &mesh).expect("mesh vertices"),
                    0,
                    "{label}"
                );
            };

            let error = mesh
                .add_primitive_circle(
                    access, 2, 1.0, "NOTHING", false, [0.0; 3], [0.0; 3], [1.0; 3],
                )
                .expect_err("fewer than three circle vertices must be rejected");
            assert!(matches!(error, blr::BlError::ValueError(_)));
            assert_unchanged("invalid circle vertex count");

            let error = mesh
                .add_primitive_cone(
                    access,
                    8,
                    1.0,
                    0.0,
                    2.0,
                    "INVALID_FILL",
                    false,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3],
                )
                .expect_err("an unknown cone fill enum must be rejected");
            assert!(matches!(error, blr::BlError::ValueError(_)));
            assert_unchanged("invalid cone fill enum");

            let error = mesh
                .add_primitive_cube(access, f64::NAN, false, [0.0; 3], [0.0; 3], [1.0; 3])
                .expect_err("non-finite cube size must be rejected");
            assert!(matches!(error, blr::BlError::ValueError(_)));
            assert_unchanged("non-finite cube size");

            let error = mesh
                .add_primitive_cylinder(
                    access, 2, 1.0, 2.0, "NGON", false, [0.0; 3], [0.0; 3], [1.0; 3],
                )
                .expect_err("fewer than three cylinder vertices must be rejected");
            assert!(matches!(error, blr::BlError::ValueError(_)));
            assert_unchanged("invalid cylinder vertex count");

            let error = mesh
                .add_primitive_grid(access, 0, 4, 2.0, false, [0.0; 3], [0.0; 3], [1.0; 3])
                .expect_err("zero grid subdivisions must be rejected");
            assert!(matches!(error, blr::BlError::ValueError(_)));
            assert_unchanged("invalid grid subdivision count");

            let error = mesh
                .add_primitive_ico_sphere(access, 11, 1.0, false, [0.0; 3], [0.0; 3], [1.0; 3])
                .expect_err("icosphere subdivisions above Blender's bound must be rejected");
            assert!(matches!(error, blr::BlError::ValueError(_)));
            assert_unchanged("invalid icosphere subdivision count");

            let error = mesh
                .add_primitive_monkey(access, -1.0, false, [0.0; 3], [0.0; 3], [1.0; 3])
                .expect_err("negative monkey size must be rejected");
            assert!(matches!(error, blr::BlError::ValueError(_)));
            assert_unchanged("negative monkey size");

            let error = mesh
                .add_primitive_plane(
                    access,
                    1.0,
                    false,
                    [f64::INFINITY, 0.0, 0.0],
                    [0.0; 3],
                    [1.0; 3],
                )
                .expect_err("non-finite plane location must be rejected");
            assert!(matches!(error, blr::BlError::ValueError(_)));
            assert_unchanged("non-finite plane location");

            let error = mesh
                .add_primitive_torus(
                    access,
                    [0.0; 3],
                    [0.0; 3],
                    8,
                    6,
                    "INVALID_MODE",
                    1.0,
                    0.25,
                    1.25,
                    0.75,
                    false,
                )
                .expect_err("an unknown torus mode must be rejected");
            assert!(matches!(error, blr::BlError::ValueError(_)));
            assert_unchanged("invalid torus mode");

            let error = mesh
                .add_primitive_uv_sphere(access, 2, 8, 1.0, false, [0.0; 3], [0.0; 3], [1.0; 3])
                .expect_err("fewer than three UV-sphere segments must be rejected");
            assert!(matches!(error, blr::BlError::ValueError(_)));
            assert_unchanged("invalid UV-sphere segment count");

            let data = py
                .import("bpy")
                .expect("bpy module")
                .getattr("data")
                .expect("bpy data");
            let object_count = data
                .getattr("objects")
                .expect("objects")
                .len()
                .expect("object count");
            let mesh_count = data
                .getattr("meshes")
                .expect("meshes")
                .len()
                .expect("mesh count");

            // Constructors historically forced the active object to Object mode before Blender
            // validated their arguments. Keep the receiver in Edit mode while rejecting invalid
            // constructors so this test proves validation precedes that context mutation too.
            mesh.set_edit_mode(access).expect("enter Edit mode");

            let error = Object::new_mesh_primitive_circle(
                access, 2, 1.0, "NOTHING", false, [0.0; 3], [0.0; 3], [1.0; 3],
            )
            .expect_err("constructor must reject invalid circle vertices");
            assert!(matches!(error, blr::BlError::ValueError(_)));
            assert_eq!(
                data.getattr("objects")
                    .expect("objects")
                    .len()
                    .expect("object count"),
                object_count
            );
            assert_eq!(
                data.getattr("meshes")
                    .expect("meshes")
                    .len()
                    .expect("mesh count"),
                mesh_count
            );

            let error = Object::new_mesh_primitive_torus(
                access,
                [0.0; 3],
                [0.0; 3],
                8,
                6,
                "INVALID_MODE",
                1.0,
                0.25,
                1.25,
                0.75,
                false,
            )
            .expect_err("constructor must reject invalid torus mode");
            assert!(matches!(error, blr::BlError::ValueError(_)));
            assert_eq!(
                data.getattr("objects")
                    .expect("objects")
                    .len()
                    .expect("object count"),
                object_count
            );
            assert_eq!(
                data.getattr("meshes")
                    .expect("meshes")
                    .len()
                    .expect("mesh count"),
                mesh_count
            );

            macro_rules! reject_constructor {
                ($label:literal, $call:expr_2021) => {{
                    let error = $call.expect_err(concat!($label, " constructor must reject"));
                    assert!(matches!(error, blr::BlError::ValueError(_)), $label);
                    assert_eq!(
                        data.getattr("objects")
                            .expect("objects")
                            .len()
                            .expect("object count"),
                        object_count,
                        $label
                    );
                    assert_eq!(
                        data.getattr("meshes")
                            .expect("meshes")
                            .len()
                            .expect("mesh count"),
                        mesh_count,
                        $label
                    );
                }};
            }
            reject_constructor!(
                "cone",
                Object::new_mesh_primitive_cone(
                    access,
                    8,
                    -f64::EPSILON,
                    0.5,
                    2.0,
                    "NGON",
                    false,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3]
                )
            );
            reject_constructor!(
                "cube",
                Object::new_mesh_primitive_cube(
                    access,
                    f64::NAN,
                    false,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3]
                )
            );
            reject_constructor!(
                "cylinder",
                Object::new_mesh_primitive_cylinder(
                    access,
                    8,
                    1.0,
                    f64::INFINITY,
                    "NGON",
                    false,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3]
                )
            );
            reject_constructor!(
                "grid",
                Object::new_mesh_primitive_grid(
                    access, 0, 4, 2.0, false, [0.0; 3], [0.0; 3], [1.0; 3]
                )
            );
            reject_constructor!(
                "icosphere",
                Object::new_mesh_primitive_ico_sphere(
                    access, 0, 1.0, false, [0.0; 3], [0.0; 3], [1.0; 3]
                )
            );
            reject_constructor!(
                "monkey",
                Object::new_mesh_primitive_monkey(
                    access,
                    -f64::EPSILON,
                    false,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3]
                )
            );
            reject_constructor!(
                "plane",
                Object::new_mesh_primitive_plane(
                    access,
                    1.0,
                    false,
                    [f64::INFINITY, 0.0, 0.0],
                    [0.0; 3],
                    [1.0; 3]
                )
            );
            reject_constructor!(
                "uv sphere",
                Object::new_mesh_primitive_uv_sphere(
                    access, 2, 8, 1.0, false, [0.0; 3], [0.0; 3], [1.0; 3]
                )
            );
            let mode: String = object
                .bind(py)
                .getattr(pyo3::intern!(py, "mode"))
                .expect("object mode")
                .extract::<String>()
                .expect("mode string");
            assert_eq!(
                mode, "EDIT",
                "invalid constructors must not force Object mode"
            );
            assert_eq!(mesh_vertex_count(py, &mesh).expect("mesh vertices"), 0);
            object
                .set_mode(access, Object_mode::Object)
                .expect("return to Object mode");
        });
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn uncertain_edit_operator_failures_are_partial_after_geometry_mutation() {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let object = Object::new_mesh(access, [0.0; 3], [0.0; 3]).expect("empty mesh object");
            let anchor =
                Object::new_empty(access, [3.0, 0.0, 0.0], [0.0; 3]).expect("anchor object");
            select_object(py, &object, true).expect("select receiver");
            select_object(py, &anchor, true).expect("select anchor");
            anchor.set_active(access).expect("activate anchor");
            let context_before = context_oracle(py).expect("context before injected failures");
            let mesh: Mesh = object
                .bind(py)
                .getattr(pyo3::intern!(py, "data"))
                .expect("object data")
                .extract::<Mesh>()
                .expect("mesh data");

            let bpy = py.import("bpy").expect("bpy module");
            let original_ops = bpy.getattr(pyo3::intern!(py, "ops")).expect("bpy.ops");
            let globals = pyo3::types::PyDict::new(py);
            globals.set_item("bpy", &bpy).expect("bpy global");
            globals
                .set_item("_original_ops", &original_ops)
                .expect("original ops global");
            let code = CString::new(concat!(
                "class FailingMeshOps:\n",
                "    def __init__(self, original):\n",
                "        self.original = original\n",
                "    def primitive_circle_add(self, **kwargs):\n",
                "        self.original.primitive_circle_add(**kwargs)\n",
                "        raise RuntimeError('synthetic post-mutation failure')\n",
                "    def primitive_torus_add(self, **kwargs):\n",
                "        self.original.primitive_torus_add(**kwargs)\n",
                "        raise RuntimeError('synthetic post-mutation torus failure')\n",
                "    def __getattr__(self, name):\n",
                "        return getattr(self.original, name)\n",
                "class FailingOps:\n",
                "    def __init__(self, original):\n",
                "        self.object = original.object\n",
                "        self.mesh = FailingMeshOps(original.mesh)\n",
                "bpy.ops = FailingOps(_original_ops)\n",
            ))
            .expect("failing operator source has no interior NUL");
            py.run(code.as_c_str(), Some(&globals), None)
                .expect("install failing operator proxy");

            let circle_error = mesh
                .add_primitive_circle(
                    access, 8, 1.0, "NOTHING", false, [0.0; 3], [0.0; 3], [1.0; 3],
                )
                .expect_err("post-mutation operator failure must fail");

            assert!(matches!(
                circle_error,
                blr::BlError::PartialMutation {
                    operation: "add mesh primitive in Edit mode",
                    completed_steps: 1,
                    ..
                }
            ));
            let mode: String = object
                .bind(py)
                .getattr(pyo3::intern!(py, "mode"))
                .expect("object mode")
                .extract::<String>()
                .expect("mode string");
            assert_eq!(mode, "OBJECT", "failed primitive must exit Edit mode");
            assert_eq!(mesh_vertex_count(py, &mesh).expect("mesh vertices"), 8);
            assert_eq!(
                context_oracle(py).expect("context after circle failure"),
                context_before,
                "circle failure must restore the exact selected set and active object"
            );

            let torus_error = mesh
                .add_primitive_torus(
                    access,
                    [0.0; 3],
                    [0.0; 3],
                    8,
                    6,
                    "MAJOR_MINOR",
                    1.0,
                    0.25,
                    1.25,
                    0.75,
                    false,
                )
                .expect_err("post-mutation torus operator failure must fail");
            bpy.setattr(pyo3::intern!(py, "ops"), &original_ops)
                .expect("restore bpy.ops");

            assert!(matches!(
                torus_error,
                blr::BlError::PartialMutation {
                    operation: "add mesh primitive in Edit mode",
                    completed_steps: 1,
                    ..
                }
            ));
            let mode: String = object
                .bind(py)
                .getattr(pyo3::intern!(py, "mode"))
                .expect("object mode after torus failure")
                .extract::<String>()
                .expect("mode string after torus failure");
            assert_eq!(mode, "OBJECT", "failed torus must exit Edit mode");
            assert_eq!(
                mesh_vertex_count(py, &mesh).expect("mesh vertices after torus failure"),
                56
            );
            assert_eq!(
                context_oracle(py).expect("context after torus failure"),
                context_before,
                "torus failure must restore the exact selected set and active object"
            );
        });
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn edit_mode_entry_failure_restores_context_and_consumes_snapshot() {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let object = Object::new_mesh(access, [0.0; 3], [0.0; 3]).expect("empty mesh object");
            let anchor =
                Object::new_empty(access, [3.0, 0.0, 0.0], [0.0; 3]).expect("anchor object");
            select_object(py, &object, true).expect("select receiver");
            select_object(py, &anchor, true).expect("select anchor");
            anchor.set_active(access).expect("activate anchor");
            let context_before = context_oracle(py).expect("context before injected failure");
            let mesh: Mesh = object
                .bind(py)
                .getattr(pyo3::intern!(py, "data"))
                .expect("object data")
                .extract::<Mesh>()
                .expect("mesh data");

            let bpy = py.import("bpy").expect("bpy module");
            let original_ops = bpy.getattr(pyo3::intern!(py, "ops")).expect("bpy.ops");
            let globals = pyo3::types::PyDict::new(py);
            globals.set_item("bpy", &bpy).expect("bpy global");
            globals
                .set_item("_original_ops", &original_ops)
                .expect("original ops global");
            let code = CString::new(concat!(
                "class FailingObjectOps:\n",
                "    def __init__(self, original):\n",
                "        self.original = original\n",
                "    def mode_set(self, **kwargs):\n",
                "        if kwargs.get('mode') == 'EDIT':\n",
                "            self.original.mode_set(**kwargs)\n",
                "            raise RuntimeError('synthetic edit-entry failure')\n",
                "        return self.original.mode_set(**kwargs)\n",
                "    def __getattr__(self, name):\n",
                "        return getattr(self.original, name)\n",
                "class FailingOps:\n",
                "    def __init__(self, original):\n",
                "        self.original = original\n",
                "        self.object = FailingObjectOps(original.object)\n",
                "        self.mesh = original.mesh\n",
                "    def __getattr__(self, name):\n",
                "        return getattr(self.original, name)\n",
                "bpy.ops = FailingOps(_original_ops)\n",
            ))
            .expect("failing entry source has no interior NUL");
            py.run(code.as_c_str(), Some(&globals), None)
                .expect("install failing mode-entry proxy");

            let error = mesh
                .add_primitive_circle(
                    access, 8, 1.0, "NOTHING", false, [0.0; 3], [0.0; 3], [1.0; 3],
                )
                .expect_err("Edit-mode entry failure must fail");
            bpy.setattr(pyo3::intern!(py, "ops"), &original_ops)
                .expect("restore bpy.ops");

            assert!(matches!(
                error,
                blr::BlError::PartialMutation {
                    operation: "add mesh primitive in Edit mode",
                    completed_steps: 0,
                    ..
                }
            ));
            let mode: String = object
                .bind(py)
                .getattr(pyo3::intern!(py, "mode"))
                .expect("object mode")
                .extract()
                .expect("mode string");
            assert_eq!(mode, "OBJECT", "failed Edit-mode entry must be cleaned up");
            assert_eq!(
                mesh_vertex_count(py, &mesh).expect("mesh vertices"),
                0,
                "entry failure must not run the primitive operator"
            );
            assert_eq!(
                context_oracle(py).expect("context after entry failure"),
                context_before,
                "entry failure must restore exact selection and active object"
            );

            // A second mode cycle with a distinct context proves that the first failure consumed
            // its deferred snapshot instead of leaving it to overwrite a later restoration.
            select_object(py, &anchor, false).expect("deselect anchor");
            object.set_active(access).expect("activate receiver");
            let distinct_context = context_oracle(py).expect("distinct context");
            object
                .set_mode(access, blr::types::Object_mode::Edit)
                .expect("enter Edit mode after failed entry");
            object
                .set_mode(access, blr::types::Object_mode::Object)
                .expect("exit Edit mode after failed entry");
            assert_eq!(
                context_oracle(py).expect("context after second mode cycle"),
                distinct_context,
                "failed entry must not leave a stale deferred snapshot"
            );
        });
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn successful_edit_operator_with_mode_exit_failure_is_partial() {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let object = Object::new_mesh(access, [0.0; 3], [0.0; 3]).expect("empty mesh object");
            let anchor =
                Object::new_empty(access, [3.0, 0.0, 0.0], [0.0; 3]).expect("anchor object");
            select_object(py, &object, true).expect("select receiver");
            select_object(py, &anchor, true).expect("select anchor");
            anchor.set_active(access).expect("activate anchor");
            let context_before = context_oracle(py).expect("context before injected failure");
            let mesh: Mesh = object
                .bind(py)
                .getattr(pyo3::intern!(py, "data"))
                .expect("object data")
                .extract::<Mesh>()
                .expect("mesh data");

            let bpy = py.import("bpy").expect("bpy module");
            let original_ops = bpy.getattr(pyo3::intern!(py, "ops")).expect("bpy.ops");
            let globals = pyo3::types::PyDict::new(py);
            globals.set_item("bpy", &bpy).expect("bpy global");
            globals
                .set_item("_original_ops", &original_ops)
                .expect("original ops global");
            let code = CString::new(concat!(
                "class FailingObjectOps:\n",
                "    def __init__(self, original):\n",
                "        self.original = original\n",
                "    def mode_set(self, **kwargs):\n",
                "        if kwargs.get('mode') == 'OBJECT':\n",
                "            raise RuntimeError('synthetic mode-exit failure')\n",
                "        return self.original.mode_set(**kwargs)\n",
                "    def __getattr__(self, name):\n",
                "        return getattr(self.original, name)\n",
                "class FailingOps:\n",
                "    def __init__(self, original):\n",
                "        self.original = original\n",
                "        self.object = FailingObjectOps(original.object)\n",
                "        self.mesh = original.mesh\n",
                "    def __getattr__(self, name):\n",
                "        return getattr(self.original, name)\n",
                "bpy.ops = FailingOps(_original_ops)\n",
            ))
            .expect("failing mode-exit source has no interior NUL");
            py.run(code.as_c_str(), Some(&globals), None)
                .expect("install failing mode-exit proxy");

            let error = mesh
                .add_primitive_circle(
                    access, 8, 1.0, "NOTHING", false, [0.0; 3], [0.0; 3], [1.0; 3],
                )
                .expect_err("mode-exit failure after a successful operator must fail");
            bpy.setattr(pyo3::intern!(py, "ops"), &original_ops)
                .expect("restore bpy.ops");

            assert!(matches!(
                error,
                blr::BlError::PartialMutation {
                    operation: "add mesh primitive in Edit mode",
                    completed_steps: 1,
                    ..
                }
            ));

            // The injected exit failure leaves the receiver in Edit mode; with the proxy removed,
            // the normal mode setter must still complete cleanup and restore the caller context.
            object
                .set_mode(access, blr::types::Object_mode::Object)
                .expect("retry mode exit after restoring bpy.ops");
            let mode: String = object
                .bind(py)
                .getattr(pyo3::intern!(py, "mode"))
                .expect("object mode")
                .extract::<String>()
                .expect("mode string");
            assert_eq!(mode, "OBJECT");
            assert_eq!(mesh_vertex_count(py, &mesh).expect("mesh vertices"), 8);
            assert_eq!(
                context_oracle(py).expect("context after mode-exit cleanup"),
                context_before,
                "mode-exit failure must preserve the exact selected set and active object"
            );
        });
    }
}
