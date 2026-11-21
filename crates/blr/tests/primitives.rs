//! Live tests for the mesh-primitive ergonomics: every `ObjectPrimitivesExt` constructor yields a
//! mesh object with geometry, and every `MeshPrimitivesExt` adder grows an existing mesh.
//!
//! `#[ignore]`d because they need a live embedded `bpy`; run with
//! `bash scripts/run_live_tests.sh --only primitives` in the bpy container.

#[cfg(test)]
mod tests {
    use blr::MeshExt;
    use blr::prelude::{
        BlError, BlResult, BlendProject, BlenderSession, MeshPrimitive, MeshPrimitivesExt, Object,
        Object_mode, ObjectExt, ObjectPrimitivesExt, PrimitiveFill, PrimitivePlacement,
        PrimitiveUvs, PyObjectBase, TorusRadii, bpy,
    };
    use blr::types::Mesh;
    use pyo3::prelude::{Bound, Python};
    use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods, PyList, PyListMethods};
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

    fn object_vertex_count(py: Python<'_>, object: &Object) -> BlResult<usize> {
        Ok(object
            .bind(py)
            .getattr("data")?
            .getattr("vertices")?
            .len()?)
    }

    fn mesh_vertex_count(py: Python<'_>, mesh: &Mesh) -> BlResult<usize> {
        Ok(mesh.bind(py).getattr("vertices")?.len()?)
    }

    #[derive(Clone, Copy)]
    enum ExpectedValue {
        Bool(bool),
        Float(f64),
        Integer(u32),
        Text(&'static str),
        Vector([f64; 3]),
    }

    struct NamedPrimitiveCase {
        primitive: MeshPrimitive,
        placement: PrimitivePlacement,
        operator: &'static str,
        fields: Vec<(&'static str, ExpectedValue)>,
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one declarative table lists every named primitive case"
    )]
    fn named_primitive_cases() -> Vec<NamedPrimitiveCase> {
        let location = [3.25, -2.5, 7.0];
        let rotation = [0.2, -0.4, 0.6];
        let placement = PrimitivePlacement {
            location,
            rotation,
            scale: [2.0, 0.5, 1.5],
        };
        let mut cases = Vec::new();
        let mut add = |primitive, operator, specific: Vec<(&'static str, ExpectedValue)>, torus| {
            let placement = if torus {
                PrimitivePlacement {
                    location,
                    rotation,
                    ..PrimitivePlacement::default()
                }
            } else if matches!(primitive, MeshPrimitive::Cube { .. }) {
                PrimitivePlacement::default()
            } else {
                placement
            };
            let mut fields = vec![
                ("align", ExpectedValue::Text("WORLD")),
                ("location", ExpectedValue::Vector(placement.location)),
                ("rotation", ExpectedValue::Vector(placement.rotation)),
            ];
            if !torus {
                fields.push(("scale", ExpectedValue::Vector(placement.scale)));
            }
            fields.extend(specific);
            cases.push(NamedPrimitiveCase {
                primitive,
                placement,
                operator,
                fields,
            });
        };

        add(
            MeshPrimitive::Circle {
                vertices: 13,
                radius: 2.3,
                fill_type: PrimitiveFill::TriFan,
                calc_uvs: false,
            },
            "primitive_circle_add",
            vec![
                ("vertices", ExpectedValue::Integer(13)),
                ("radius", ExpectedValue::Float(2.3)),
                ("fill_type", ExpectedValue::Text("TRIFAN")),
                ("calc_uvs", ExpectedValue::Bool(false)),
                ("enter_editmode", ExpectedValue::Bool(false)),
            ],
            false,
        );
        add(
            MeshPrimitive::Cone {
                vertices: 11,
                radius1: 0.4,
                radius2: 1.7,
                depth: 3.2,
                end_fill_type: PrimitiveFill::Ngon,
                calc_uvs: false,
            },
            "primitive_cone_add",
            vec![
                ("vertices", ExpectedValue::Integer(11)),
                ("radius1", ExpectedValue::Float(0.4)),
                ("radius2", ExpectedValue::Float(1.7)),
                ("depth", ExpectedValue::Float(3.2)),
                ("end_fill_type", ExpectedValue::Text("NGON")),
                ("calc_uvs", ExpectedValue::Bool(false)),
                ("enter_editmode", ExpectedValue::Bool(false)),
            ],
            false,
        );
        add(
            MeshPrimitive::Cube {
                size: 1.8,
                calc_uvs: false,
            },
            "primitive_cube_add",
            vec![
                ("size", ExpectedValue::Float(1.8)),
                ("calc_uvs", ExpectedValue::Bool(false)),
                ("enter_editmode", ExpectedValue::Bool(false)),
            ],
            false,
        );
        add(
            MeshPrimitive::Cylinder {
                vertices: 15,
                radius: 0.6,
                depth: 4.1,
                end_fill_type: PrimitiveFill::Nothing,
                calc_uvs: true,
            },
            "primitive_cylinder_add",
            vec![
                ("vertices", ExpectedValue::Integer(15)),
                ("radius", ExpectedValue::Float(0.6)),
                ("depth", ExpectedValue::Float(4.1)),
                ("end_fill_type", ExpectedValue::Text("NOTHING")),
                ("calc_uvs", ExpectedValue::Bool(true)),
                ("enter_editmode", ExpectedValue::Bool(false)),
            ],
            false,
        );
        add(
            MeshPrimitive::Grid {
                x_subdivisions: 3,
                y_subdivisions: 5,
                size: 7.2,
                calc_uvs: false,
            },
            "primitive_grid_add",
            vec![
                ("x_subdivisions", ExpectedValue::Integer(3)),
                ("y_subdivisions", ExpectedValue::Integer(5)),
                ("size", ExpectedValue::Float(7.2)),
                ("calc_uvs", ExpectedValue::Bool(false)),
                ("enter_editmode", ExpectedValue::Bool(false)),
            ],
            false,
        );
        add(
            MeshPrimitive::IcoSphere {
                subdivisions: 3,
                radius: 1.4,
                calc_uvs: true,
            },
            "primitive_ico_sphere_add",
            vec![
                ("subdivisions", ExpectedValue::Integer(3)),
                ("radius", ExpectedValue::Float(1.4)),
                ("calc_uvs", ExpectedValue::Bool(true)),
                ("enter_editmode", ExpectedValue::Bool(false)),
            ],
            false,
        );
        add(
            MeshPrimitive::Monkey {
                size: 1.3,
                calc_uvs: false,
            },
            "primitive_monkey_add",
            vec![
                ("size", ExpectedValue::Float(1.3)),
                ("calc_uvs", ExpectedValue::Bool(false)),
                ("enter_editmode", ExpectedValue::Bool(false)),
            ],
            false,
        );
        add(
            MeshPrimitive::Plane {
                size: 2.4,
                calc_uvs: true,
            },
            "primitive_plane_add",
            vec![
                ("size", ExpectedValue::Float(2.4)),
                ("calc_uvs", ExpectedValue::Bool(true)),
                ("enter_editmode", ExpectedValue::Bool(false)),
            ],
            false,
        );
        add(
            MeshPrimitive::Torus {
                major_segments: 17,
                minor_segments: 7,
                radii: TorusRadii::MajorMinor {
                    major_radius: 2.7,
                    minor_radius: 0.33,
                },
                generate_uvs: false,
            },
            "primitive_torus_add",
            vec![
                ("major_segments", ExpectedValue::Integer(17)),
                ("minor_segments", ExpectedValue::Integer(7)),
                ("mode", ExpectedValue::Text("MAJOR_MINOR")),
                ("major_radius", ExpectedValue::Float(2.7)),
                ("minor_radius", ExpectedValue::Float(0.33)),
                ("abso_major_rad", ExpectedValue::Float(1.25)),
                ("abso_minor_rad", ExpectedValue::Float(0.75)),
                ("generate_uvs", ExpectedValue::Bool(false)),
            ],
            true,
        );
        add(
            MeshPrimitive::Torus {
                major_segments: 19,
                minor_segments: 8,
                radii: TorusRadii::ExteriorInterior {
                    exterior_radius: 3.5,
                    interior_radius: 1.2,
                },
                generate_uvs: true,
            },
            "primitive_torus_add",
            vec![
                ("major_segments", ExpectedValue::Integer(19)),
                ("minor_segments", ExpectedValue::Integer(8)),
                ("mode", ExpectedValue::Text("EXT_INT")),
                ("major_radius", ExpectedValue::Float(1.0)),
                ("minor_radius", ExpectedValue::Float(0.25)),
                ("abso_major_rad", ExpectedValue::Float(3.5)),
                ("abso_minor_rad", ExpectedValue::Float(1.2)),
                ("generate_uvs", ExpectedValue::Bool(true)),
            ],
            true,
        );
        add(
            MeshPrimitive::UvSphere {
                segments: 18,
                ring_count: 9,
                radius: 0.9,
                calc_uvs: true,
            },
            "primitive_uv_sphere_add",
            vec![
                ("segments", ExpectedValue::Integer(18)),
                ("ring_count", ExpectedValue::Integer(9)),
                ("radius", ExpectedValue::Float(0.9)),
                ("calc_uvs", ExpectedValue::Bool(true)),
                ("enter_editmode", ExpectedValue::Bool(false)),
            ],
            false,
        );
        cases
    }

    #[allow(
        clippy::float_cmp,
        reason = "the fake operator records the exact f64 kwargs it was passed"
    )]
    fn assert_operator_call(
        calls: &Bound<'_, PyList>,
        index: usize,
        expected_operator: &str,
        expected_fields: &[(&str, ExpectedValue)],
    ) -> BlResult<()> {
        let call = calls.get_item(index)?;
        let operator = call.get_item(0)?.extract::<String>()?;
        assert_eq!(operator, expected_operator, "operator for call {index}");
        let kwargs = call.get_item(1)?;
        let actual_count = kwargs.len()?;
        assert_eq!(
            actual_count,
            expected_fields.len(),
            "{expected_operator} argument count"
        );
        for (name, expected) in expected_fields {
            let value = kwargs.get_item(*name)?;
            match expected {
                ExpectedValue::Bool(expected) => assert_eq!(
                    value.extract::<bool>()?,
                    *expected,
                    "{expected_operator}.{name} argument"
                ),
                ExpectedValue::Float(expected) => assert_eq!(
                    value.extract::<f64>()?,
                    *expected,
                    "{expected_operator}.{name} argument"
                ),
                ExpectedValue::Integer(expected) => {
                    assert_eq!(
                        value.extract::<u32>()?,
                        *expected,
                        "{expected_operator}.{name} argument"
                    );
                }
                ExpectedValue::Text(expected) => {
                    assert_eq!(
                        value.extract::<String>()?,
                        *expected,
                        "{expected_operator}.{name} argument"
                    );
                }
                ExpectedValue::Vector(expected) => {
                    assert_eq!(
                        value.extract::<[f64; 3]>()?,
                        *expected,
                        "{expected_operator}.{name} argument"
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn named_primitive_api_creates_and_appends_all_mesh_kinds() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let data = py.import("bpy")?.getattr("data")?;
            let objects = data.getattr("objects")?;
            let meshes = data.getattr("meshes")?;
            let object_count = objects.len()?;
            let mesh_count = meshes.len()?;

            let bpy = py.import("bpy")?;
            let original_ops = bpy.getattr(pyo3::intern!(py, "ops"))?;
            let calls = PyList::empty(py);
            let globals = PyDict::new(py);
            globals.set_item("bpy", &bpy)?;
            globals.set_item("original_ops", &original_ops)?;
            globals.set_item("calls", &calls)?;
            let code = CString::new(concat!(
                "class RecordingMeshOps:\n",
                "    def __init__(self, original, calls):\n",
                "        self.original = original\n",
                "        self.calls = calls\n",
                "    def _run(self, name, **kwargs):\n",
                "        self.calls.append((name, dict(kwargs)))\n",
                "        return getattr(self.original, name)(**kwargs)\n",
                "    def primitive_circle_add(self, **kwargs): return self._run('primitive_circle_add', **kwargs)\n",
                "    def primitive_cone_add(self, **kwargs): return self._run('primitive_cone_add', **kwargs)\n",
                "    def primitive_cube_add(self, **kwargs): return self._run('primitive_cube_add', **kwargs)\n",
                "    def primitive_cylinder_add(self, **kwargs): return self._run('primitive_cylinder_add', **kwargs)\n",
                "    def primitive_grid_add(self, **kwargs): return self._run('primitive_grid_add', **kwargs)\n",
                "    def primitive_ico_sphere_add(self, **kwargs): return self._run('primitive_ico_sphere_add', **kwargs)\n",
                "    def primitive_monkey_add(self, **kwargs): return self._run('primitive_monkey_add', **kwargs)\n",
                "    def primitive_plane_add(self, **kwargs): return self._run('primitive_plane_add', **kwargs)\n",
                "    def primitive_torus_add(self, **kwargs): return self._run('primitive_torus_add', **kwargs)\n",
                "    def primitive_uv_sphere_add(self, **kwargs): return self._run('primitive_uv_sphere_add', **kwargs)\n",
                "    def __getattr__(self, name): return getattr(self.original, name)\n",
                "class RecordingOps:\n",
                "    def __init__(self, original, calls):\n",
                "        self.object = original.object\n",
                "        self.mesh = RecordingMeshOps(original.mesh, calls)\n",
                "bpy.ops = RecordingOps(original_ops, calls)\n",
            ))
            .expect("recording operator source has no interior NUL");
            py.run(code.as_c_str(), Some(&globals), None)?;

            for (index, case) in named_primitive_cases().into_iter().enumerate() {
                let object =
                    Object::try_new_mesh_primitive(access, case.primitive, case.placement)?;
                assert!(
                    object_vertex_count(py, &object)? > 0,
                    "each named primitive creates geometry"
                );
                assert_operator_call(&calls, index, case.operator, &case.fields)?;
            }
            let case_count = calls.len();
            assert_eq!(case_count, 11);
            assert_eq!(objects.len()?, object_count + 11);
            assert_eq!(meshes.len()?, mesh_count + 11);

            let base = Object::try_new_mesh_primitive_cube(
                access,
                2.0,
                PrimitiveUvs::Generate,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )?;
            let append_start = calls.len();
            let mesh = Mesh::from_active(access)?;
            let mut vertices = mesh_vertex_count(py, &mesh)?;
            for (index, case) in named_primitive_cases().into_iter().enumerate() {
                mesh.add_primitive(access, case.primitive, case.placement)?;
                let next = mesh_vertex_count(py, &mesh)?;
                assert!(next > vertices, "{:?} grows geometry", case.primitive);
                vertices = next;
                assert_operator_call(&calls, append_start + index, case.operator, &case.fields)?;
            }
            assert_eq!(calls.len(), append_start + case_count);
            bpy.setattr(pyo3::intern!(py, "ops"), &original_ops)?;
            assert!(
                object_vertex_count(py, &base)? > 0,
                "the base cube creates geometry"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn named_primitive_invalid_inputs_do_not_mutate_blender_state() -> BlResult<()> {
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
            let mesh = Mesh::from_active(access)?;
            let data = py.import("bpy")?.getattr("data")?;
            let objects = data.getattr("objects")?;
            let meshes = data.getattr("meshes")?;
            let object_count = objects.len()?;
            let mesh_count = meshes.len()?;

            let torus = MeshPrimitive::Torus {
                major_segments: 12,
                minor_segments: 6,
                radii: TorusRadii::MajorMinor {
                    major_radius: 1.0,
                    minor_radius: 0.25,
                },
                generate_uvs: true,
            };
            let error = Object::try_new_mesh_primitive(
                access,
                torus,
                PrimitivePlacement {
                    scale: [2.0, 1.0, 1.0],
                    ..PrimitivePlacement::default()
                },
            )
            .expect_err("torus scale must be rejected before object creation");
            assert!(
                matches!(error, BlError::ValueError(_)),
                "torus constructor rejects non-default scale"
            );
            assert_eq!(objects.len()?, object_count);
            assert_eq!(meshes.len()?, mesh_count);

            let vertices = mesh_vertex_count(py, &mesh)?;
            let context_before = context_oracle(py)?;
            let mode_before: String = object
                .bind(py)
                .getattr(pyo3::intern!(py, "mode"))?
                .extract()?;
            let error = mesh
                .add_primitive(
                    access,
                    torus,
                    PrimitivePlacement {
                        scale: [1.0, 0.0, 1.0],
                        ..PrimitivePlacement::default()
                    },
                )
                .expect_err("torus scale must be rejected before entering Edit mode");
            assert!(
                matches!(error, BlError::ValueError(_)),
                "torus append rejects invalid scale"
            );
            assert_eq!(mesh_vertex_count(py, &mesh)?, vertices);
            assert_eq!(context_oracle(py)?, context_before);
            let mode_after: String = object
                .bind(py)
                .getattr(pyo3::intern!(py, "mode"))?
                .extract()?;
            assert_eq!(mode_after, mode_before);

            let error = mesh
                .add_primitive(
                    access,
                    MeshPrimitive::Cube {
                        size: f64::NAN,
                        calc_uvs: true,
                    },
                    PrimitivePlacement::default(),
                )
                .expect_err("invalid primitive values must be rejected before mode changes");
            assert!(
                matches!(error, BlError::ValueError(_)),
                "cube append rejects non-finite size"
            );
            assert_eq!(mesh_vertex_count(py, &mesh)?, vertices);
            assert_eq!(context_oracle(py)?, context_before);
            let mode_after: String = object
                .bind(py)
                .getattr(pyo3::intern!(py, "mode"))?
                .extract()?;
            assert_eq!(mode_after, mode_before);
            Ok(())
        })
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

            let uvs = PrimitiveUvs::Generate;
            // Every constructor must produce a mesh object with vertices.
            let circle = Object::try_new_mesh_primitive_circle(
                access,
                16,
                1.0,
                PrimitiveFill::Ngon,
                uvs,
                z,
                z,
                one,
            )?;
            assert!(object_vertex_count(py, &circle)? > 0, "circle has vertices");

            let cone = Object::try_new_mesh_primitive_cone(
                access,
                16,
                1.0,
                0.0,
                2.0,
                PrimitiveFill::Ngon,
                uvs,
                z,
                z,
                one,
            )?;
            assert!(object_vertex_count(py, &cone)? > 0, "cone has vertices");

            let cylinder = Object::try_new_mesh_primitive_cylinder(
                access,
                16,
                1.0,
                2.0,
                PrimitiveFill::Ngon,
                uvs,
                z,
                z,
                one,
            )?;
            assert!(
                object_vertex_count(py, &cylinder)? > 0,
                "cylinder has vertices"
            );

            let grid = Object::try_new_mesh_primitive_grid(access, 4, 4, 2.0, uvs, z, z, one)?;
            assert!(object_vertex_count(py, &grid)? > 0, "grid has vertices");

            let ico = Object::try_new_mesh_primitive_ico_sphere(access, 2, 1.0, uvs, z, z, one)?;
            assert!(
                object_vertex_count(py, &ico)? > 0,
                "ico_sphere has vertices"
            );

            let monkey = Object::try_new_mesh_primitive_monkey(access, 2.0, uvs, z, z, one)?;
            assert!(object_vertex_count(py, &monkey)? > 0, "monkey has vertices");

            let plane = Object::try_new_mesh_primitive_plane(access, 2.0, uvs, z, z, one)?;
            assert!(object_vertex_count(py, &plane)? > 0, "plane has vertices");

            let torus = Object::try_new_mesh_primitive_torus(
                access,
                z,
                z,
                12,
                6,
                TorusRadii::MajorMinor {
                    major_radius: 1.0,
                    minor_radius: 0.25,
                },
                uvs,
            )?;
            assert!(object_vertex_count(py, &torus)? > 0, "torus has vertices");

            let uv = Object::try_new_mesh_primitive_uv_sphere(access, 16, 8, 1.0, uvs, z, z, one)?;
            assert!(object_vertex_count(py, &uv)? > 0, "uv_sphere has vertices");
            assert_eq!(objects.len()?, object_count + 9);
            assert_eq!(meshes.len()?, mesh_count + 9);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    #[expect(
        clippy::too_many_lines,
        reason = "linear live-Blender scenario reads clearest as one sequence"
    )]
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
            let cube = Object::try_new_mesh_primitive_cube(
                access,
                2.0,
                PrimitiveUvs::Generate,
                z,
                z,
                one,
            )?;
            let mesh = Mesh::from_active(access)?;
            let anchor = Object::try_new_empty(access, [3.0, 0.0, 0.0], z)?;
            select_object(py, &cube, true)?;
            select_object(py, &anchor, true)?;
            anchor.set_active(access)?;
            let context_before = context_oracle(py)?;
            let mut count = mesh_vertex_count(py, &mesh)?;

            mesh.add_primitive_circle(
                access,
                16,
                1.0,
                PrimitiveFill::Nothing,
                PrimitiveUvs::Generate,
                z,
                z,
                one,
            )?;
            assert_eq!(
                context_oracle(py)?,
                context_before,
                "circle context restoration"
            );
            let next = mesh_vertex_count(py, &mesh)?;
            assert!(next > count, "circle grows geometry");
            count = next;

            mesh.add_primitive_cone(
                access,
                16,
                1.0,
                0.0,
                2.0,
                PrimitiveFill::Ngon,
                PrimitiveUvs::Generate,
                z,
                z,
                one,
            )?;
            assert_eq!(
                context_oracle(py)?,
                context_before,
                "cone context restoration"
            );
            let next = mesh_vertex_count(py, &mesh)?;
            assert!(next > count, "cone grows geometry");
            count = next;

            mesh.add_primitive_cylinder(
                access,
                16,
                1.0,
                2.0,
                PrimitiveFill::Ngon,
                PrimitiveUvs::Generate,
                z,
                z,
                one,
            )?;
            assert_eq!(
                context_oracle(py)?,
                context_before,
                "cylinder context restoration"
            );
            let next = mesh_vertex_count(py, &mesh)?;
            assert!(next > count, "cylinder grows geometry");
            count = next;

            mesh.add_primitive_grid(access, 4, 4, 2.0, PrimitiveUvs::Generate, z, z, one)?;
            assert_eq!(
                context_oracle(py)?,
                context_before,
                "grid context restoration"
            );
            let next = mesh_vertex_count(py, &mesh)?;
            assert!(next > count, "grid grows geometry");
            count = next;

            mesh.add_primitive_ico_sphere(access, 2, 1.0, PrimitiveUvs::Generate, z, z, one)?;
            assert_eq!(
                context_oracle(py)?,
                context_before,
                "icosphere context restoration"
            );
            let next = mesh_vertex_count(py, &mesh)?;
            assert!(next > count, "ico_sphere grows geometry");
            count = next;

            mesh.add_primitive_monkey(access, 1.0, PrimitiveUvs::Generate, z, z, one)?;
            assert_eq!(
                context_oracle(py)?,
                context_before,
                "monkey context restoration"
            );
            let next = mesh_vertex_count(py, &mesh)?;
            assert!(next > count, "monkey grows geometry");
            count = next;

            mesh.add_primitive_plane(access, 2.0, PrimitiveUvs::Generate, z, z, one)?;
            assert_eq!(
                context_oracle(py)?,
                context_before,
                "plane context restoration"
            );
            let next = mesh_vertex_count(py, &mesh)?;
            assert!(next > count, "plane grows geometry");
            count = next;

            mesh.add_primitive_uv_sphere(access, 16, 8, 1.0, PrimitiveUvs::Generate, z, z, one)?;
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
                TorusRadii::MajorMinor {
                    major_radius: 1.0,
                    minor_radius: 0.25,
                },
                PrimitiveUvs::Generate,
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
    #[expect(
        clippy::too_many_lines,
        reason = "one live scene checks each invalid input against the same baseline"
    )]
    fn invalid_edit_primitive_inputs_do_not_mutate_mode_or_geometry() {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let object =
                Object::try_new_mesh(access, [0.0; 3], [0.0; 3]).expect("empty mesh object");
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
                    access,
                    2,
                    1.0,
                    PrimitiveFill::Nothing,
                    PrimitiveUvs::Skip,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3],
                )
                .expect_err("fewer than three circle vertices must be rejected");
            assert!(
                matches!(error, BlError::ValueError(_)),
                "circle rejects fewer than three vertices"
            );
            assert_unchanged("invalid circle vertex count");

            let error = mesh
                .add_primitive_cone(
                    access,
                    8,
                    f64::NAN,
                    0.0,
                    2.0,
                    PrimitiveFill::Ngon,
                    PrimitiveUvs::Skip,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3],
                )
                .expect_err("non-finite cone radius must be rejected");
            assert!(
                matches!(error, BlError::ValueError(_)),
                "cone rejects non-finite radius"
            );
            assert_unchanged("non-finite cone radius");

            let error = mesh
                .add_primitive_cube(
                    access,
                    f64::NAN,
                    PrimitiveUvs::Skip,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3],
                )
                .expect_err("non-finite cube size must be rejected");
            assert!(
                matches!(error, BlError::ValueError(_)),
                "cube rejects non-finite size"
            );
            assert_unchanged("non-finite cube size");

            let error = mesh
                .add_primitive_cylinder(
                    access,
                    2,
                    1.0,
                    2.0,
                    PrimitiveFill::Ngon,
                    PrimitiveUvs::Skip,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3],
                )
                .expect_err("fewer than three cylinder vertices must be rejected");
            assert!(
                matches!(error, BlError::ValueError(_)),
                "cylinder rejects fewer than three vertices"
            );
            assert_unchanged("invalid cylinder vertex count");

            let error = mesh
                .add_primitive_grid(
                    access,
                    0,
                    4,
                    2.0,
                    PrimitiveUvs::Skip,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3],
                )
                .expect_err("zero grid subdivisions must be rejected");
            assert!(
                matches!(error, BlError::ValueError(_)),
                "grid rejects zero subdivisions"
            );
            assert_unchanged("invalid grid subdivision count");

            let error = mesh
                .add_primitive_ico_sphere(
                    access,
                    11,
                    1.0,
                    PrimitiveUvs::Skip,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3],
                )
                .expect_err("icosphere subdivisions above Blender's bound must be rejected");
            assert!(
                matches!(error, BlError::ValueError(_)),
                "icosphere rejects excessive subdivisions"
            );
            assert_unchanged("invalid icosphere subdivision count");

            let error = mesh
                .add_primitive_monkey(
                    access,
                    -1.0,
                    PrimitiveUvs::Skip,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3],
                )
                .expect_err("negative monkey size must be rejected");
            assert!(
                matches!(error, BlError::ValueError(_)),
                "monkey rejects negative size"
            );
            assert_unchanged("negative monkey size");

            let error = mesh
                .add_primitive_plane(
                    access,
                    1.0,
                    PrimitiveUvs::Skip,
                    [f64::INFINITY, 0.0, 0.0],
                    [0.0; 3],
                    [1.0; 3],
                )
                .expect_err("non-finite plane location must be rejected");
            assert!(
                matches!(error, BlError::ValueError(_)),
                "plane rejects non-finite location"
            );
            assert_unchanged("non-finite plane location");

            let error = mesh
                .add_primitive_torus(
                    access,
                    [0.0; 3],
                    [0.0; 3],
                    8,
                    6,
                    TorusRadii::MajorMinor {
                        major_radius: f64::NAN,
                        minor_radius: 0.25,
                    },
                    PrimitiveUvs::Skip,
                )
                .expect_err("non-finite torus radius must be rejected");
            assert!(
                matches!(error, BlError::ValueError(_)),
                "torus rejects non-finite radius"
            );
            assert_unchanged("non-finite torus radius");

            let error = mesh
                .add_primitive_uv_sphere(
                    access,
                    2,
                    8,
                    1.0,
                    PrimitiveUvs::Skip,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3],
                )
                .expect_err("fewer than three UV-sphere segments must be rejected");
            assert!(
                matches!(error, BlError::ValueError(_)),
                "uv sphere rejects fewer than three segments"
            );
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

            let error = Object::try_new_mesh_primitive_circle(
                access,
                2,
                1.0,
                PrimitiveFill::Nothing,
                PrimitiveUvs::Skip,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )
            .expect_err("constructor must reject invalid circle vertices");
            assert!(
                matches!(error, BlError::ValueError(_)),
                "circle constructor rejects fewer than three vertices"
            );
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

            let error = Object::try_new_mesh_primitive_torus(
                access,
                [0.0; 3],
                [0.0; 3],
                8,
                6,
                TorusRadii::MajorMinor {
                    major_radius: f64::NAN,
                    minor_radius: 0.25,
                },
                PrimitiveUvs::Skip,
            )
            .expect_err("constructor must reject non-finite torus radius");
            assert!(
                matches!(error, BlError::ValueError(_)),
                "torus constructor rejects non-finite radius"
            );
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
                Object::try_new_mesh_primitive_cone(
                    access,
                    8,
                    -f64::EPSILON,
                    0.5,
                    2.0,
                    PrimitiveFill::Ngon,
                    PrimitiveUvs::Skip,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3]
                )
            );
            reject_constructor!(
                "cube",
                Object::try_new_mesh_primitive_cube(
                    access,
                    f64::NAN,
                    PrimitiveUvs::Skip,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3]
                )
            );
            reject_constructor!(
                "cylinder",
                Object::try_new_mesh_primitive_cylinder(
                    access,
                    8,
                    1.0,
                    f64::INFINITY,
                    PrimitiveFill::Ngon,
                    PrimitiveUvs::Skip,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3]
                )
            );
            reject_constructor!(
                "grid",
                Object::try_new_mesh_primitive_grid(
                    access,
                    0,
                    4,
                    2.0,
                    PrimitiveUvs::Skip,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3]
                )
            );
            reject_constructor!(
                "icosphere",
                Object::try_new_mesh_primitive_ico_sphere(
                    access,
                    0,
                    1.0,
                    PrimitiveUvs::Skip,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3]
                )
            );
            reject_constructor!(
                "monkey",
                Object::try_new_mesh_primitive_monkey(
                    access,
                    -f64::EPSILON,
                    PrimitiveUvs::Skip,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3]
                )
            );
            reject_constructor!(
                "plane",
                Object::try_new_mesh_primitive_plane(
                    access,
                    1.0,
                    PrimitiveUvs::Skip,
                    [f64::INFINITY, 0.0, 0.0],
                    [0.0; 3],
                    [1.0; 3]
                )
            );
            reject_constructor!(
                "uv sphere",
                Object::try_new_mesh_primitive_uv_sphere(
                    access,
                    2,
                    8,
                    1.0,
                    PrimitiveUvs::Skip,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3]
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
    #[expect(
        clippy::too_many_lines,
        reason = "one live scene injects each uncertain operator failure in turn"
    )]
    fn uncertain_edit_operator_failures_are_partial_after_geometry_mutation() {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let object =
                Object::try_new_mesh(access, [0.0; 3], [0.0; 3]).expect("empty mesh object");
            let anchor =
                Object::try_new_empty(access, [3.0, 0.0, 0.0], [0.0; 3]).expect("anchor object");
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
            let globals = PyDict::new(py);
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
                    access,
                    8,
                    1.0,
                    PrimitiveFill::Nothing,
                    PrimitiveUvs::Skip,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3],
                )
                .expect_err("post-mutation operator failure must fail");

            assert!(
                matches!(
                    circle_error,
                    BlError::PartialMutation {
                        operation: "add mesh primitive in Edit mode",
                        completed_steps: 1,
                        ..
                    }
                ),
                "circle operator failure reports partial mutation"
            );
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
                    TorusRadii::MajorMinor {
                        major_radius: 1.0,
                        minor_radius: 0.25,
                    },
                    PrimitiveUvs::Skip,
                )
                .expect_err("post-mutation torus operator failure must fail");
            bpy.setattr(pyo3::intern!(py, "ops"), &original_ops)
                .expect("restore bpy.ops");

            assert!(
                matches!(
                    torus_error,
                    BlError::PartialMutation {
                        operation: "add mesh primitive in Edit mode",
                        completed_steps: 1,
                        ..
                    }
                ),
                "torus operator failure reports partial mutation"
            );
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
    #[expect(
        clippy::too_many_lines,
        reason = "linear live-Blender scenario reads clearest as one sequence"
    )]
    fn edit_mode_entry_failure_restores_context_and_consumes_snapshot() {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let object =
                Object::try_new_mesh(access, [0.0; 3], [0.0; 3]).expect("empty mesh object");
            let anchor =
                Object::try_new_empty(access, [3.0, 0.0, 0.0], [0.0; 3]).expect("anchor object");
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
            let globals = PyDict::new(py);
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
                    access,
                    8,
                    1.0,
                    PrimitiveFill::Nothing,
                    PrimitiveUvs::Skip,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3],
                )
                .expect_err("Edit-mode entry failure must fail");
            bpy.setattr(pyo3::intern!(py, "ops"), &original_ops)
                .expect("restore bpy.ops");

            assert!(
                matches!(
                    error,
                    BlError::PartialMutation {
                        operation: "add mesh primitive in Edit mode",
                        completed_steps: 0,
                        ..
                    }
                ),
                "Edit-mode entry failure reports no completed operator step"
            );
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
                .set_mode(access, Object_mode::Edit)
                .expect("enter Edit mode after failed entry");
            object
                .set_mode(access, Object_mode::Object)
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
            let object =
                Object::try_new_mesh(access, [0.0; 3], [0.0; 3]).expect("empty mesh object");
            let anchor =
                Object::try_new_empty(access, [3.0, 0.0, 0.0], [0.0; 3]).expect("anchor object");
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
            let globals = PyDict::new(py);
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
                    access,
                    8,
                    1.0,
                    PrimitiveFill::Nothing,
                    PrimitiveUvs::Skip,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3],
                )
                .expect_err("mode-exit failure after a successful operator must fail");
            bpy.setattr(pyo3::intern!(py, "ops"), &original_ops)
                .expect("restore bpy.ops");

            assert!(
                matches!(
                    error,
                    BlError::PartialMutation {
                        operation: "add mesh primitive in Edit mode",
                        completed_steps: 1,
                        ..
                    }
                ),
                "mode-exit failure reports partial mutation"
            );

            // The injected exit failure leaves the receiver in Edit mode; with the proxy removed,
            // the normal mode setter must still complete cleanup and restore the caller context.
            object
                .set_mode(access, Object_mode::Object)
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
