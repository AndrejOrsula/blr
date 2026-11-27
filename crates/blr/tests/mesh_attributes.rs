//! Live round-trip for `MeshAttributeExt` — run one-test-per-process in the bpy container
//! (`bpy` is thread-bound). Compile-verified locally with `--no-run`.

mod common;

#[cfg(test)]
mod tests {
    use crate::common;
    use blr::prelude::PyObjectBase;
    use blr::{
        Attribute_data_type, Attribute_domain, BlError, BlResult, BlendProject, BlenderSession,
        Mesh, Object, PrimitiveUvs,
    };
    use pyo3::intern;
    use pyo3::prelude::{Bound, PyAny, PyAnyMethods, Python};

    fn foreach_get_f32(
        py: Python<'_>,
        collection: &Bound<'_, PyAny>,
        elem: &str,
        len: usize,
    ) -> BlResult<Vec<f32>> {
        let buffer = py
            .import(intern!(py, "array"))?
            .call_method1(intern!(py, "array"), ("f", vec![0.0_f32; len]))?;
        collection.call_method1(intern!(py, "foreach_get"), (elem, &buffer))?;
        Ok(buffer.extract()?)
    }

    fn foreach_get_i32(
        py: Python<'_>,
        collection: &Bound<'_, PyAny>,
        elem: &str,
        len: usize,
    ) -> BlResult<Vec<i32>> {
        let buffer = py
            .import(intern!(py, "array"))?
            .call_method1(intern!(py, "array"), ("i", vec![0_i32; len]))?;
        collection.call_method1(intern!(py, "foreach_get"), (elem, &buffer))?;
        Ok(buffer.extract()?)
    }

    fn foreach_get_bool(
        py: Python<'_>,
        collection: &Bound<'_, PyAny>,
        elem: &str,
        len: usize,
    ) -> BlResult<Vec<bool>> {
        let buffer = py
            .import(intern!(py, "array"))?
            .call_method1(intern!(py, "array"), ("b", vec![0_i8; len]))?;
        collection.call_method1(intern!(py, "foreach_get"), (elem, &buffer))?;
        let values: Vec<i8> = buffer.extract()?;
        values
            .into_iter()
            .enumerate()
            .map(|(index, value)| match value {
                0 => Ok(false),
                1 => Ok(true),
                value => Err(BlError::ValueError(format!(
                    "boolean readback at index {index} returned {value}"
                ))),
            })
            .collect()
    }

    fn assert_f32_readback(actual: &[f32], expected: &[f32], what: &str) {
        assert_eq!(actual.len(), expected.len(), "{what} readback length");
        for (index, (&actual, &expected)) in actual.iter().zip(expected).enumerate() {
            assert!(
                expected.is_finite() && actual.is_finite() && (actual - expected).abs() <= 1.0e-6,
                "{what} readback mismatch at {index}: got {actual}, expected {expected}"
            );
        }
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    #[expect(
        clippy::too_many_lines,
        reason = "linear live-Blender scenario covers every attribute type in one sequence"
    )]
    fn mesh_attributes_round_trip() {
        use blr::{MeshAttributeExt, MeshExt, ObjectPrimitivesExt};

        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let _cube = Object::try_new_mesh_primitive_cube(
                access,
                2.0,
                PrimitiveUvs::Skip,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )
            .expect("cube");
            let mesh = Mesh::from_active(access).expect("active mesh");
            let attributes = mesh
                .bind(py)
                .getattr(intern!(py, "attributes"))
                .expect("Blender property exists");

            let vertex_count = mesh
                .bind(py)
                .getattr(intern!(py, "attributes"))
                .expect("Blender property exists")
                .call_method1(intern!(py, "domain_size"), ("POINT",))
                .expect("Blender method call succeeds")
                .extract::<usize>()
                .expect("Python value has the expected type");
            let loop_count = mesh
                .bind(py)
                .getattr(intern!(py, "attributes"))
                .expect("Blender property exists")
                .call_method1(intern!(py, "domain_size"), ("CORNER",))
                .expect("Blender method call succeeds")
                .extract::<usize>()
                .expect("Python value has the expected type");
            assert_eq!(vertex_count, 8);
            assert_eq!(loop_count, 24);

            // Float attribute on POINT, then read a value back.
            let temps: Vec<f32> = (0_u16..)
                .take(vertex_count)
                .map(|i| f32::from(i) * 0.5)
                .collect();
            let float_attr = mesh
                .set_float_attribute(access, "temp", Attribute_domain::Point, &temps)
                .expect("set float");
            assert_eq!(
                float_attr
                    .bind(py)
                    .getattr(intern!(py, "data_type"))
                    .expect("Blender property exists")
                    .extract::<String>()
                    .expect("Python value has the expected type"),
                "FLOAT"
            );
            // Re-read element 3 directly to assert.
            let v3: f32 = float_attr
                .bind(py)
                .getattr(intern!(py, "data"))
                .expect("Blender property exists")
                .call_method1(intern!(py, "__getitem__"), (3usize,))
                .expect("Blender method call succeeds")
                .getattr(intern!(py, "value"))
                .expect("Blender property exists")
                .extract()
                .expect("Python value has the expected type");
            assert!(
                (v3 - 1.5).abs() < 1e-6,
                "float attribute element 3 readback"
            );
            let float_data = float_attr
                .bind(py)
                .getattr(intern!(py, "data"))
                .expect("Blender property exists");
            assert_f32_readback(
                &foreach_get_f32(py, &float_data, "value", vertex_count)
                    .expect("attribute readback succeeds"),
                &temps,
                "float attribute",
            );

            // Vector attribute on POINT.
            let vectors: Vec<[f32; 3]> = (0_u16..)
                .take(vertex_count)
                .map(|i| [f32::from(i), 0.0, 0.0])
                .collect();
            let vector_attr = mesh
                .set_vector_attribute(access, "vel", Attribute_domain::Point, &vectors)
                .expect("set vector");
            let vector_data = vector_attr
                .bind(py)
                .getattr(intern!(py, "data"))
                .expect("Blender property exists");
            let vector_expected: Vec<f32> = vectors.iter().flatten().copied().collect();
            assert_f32_readback(
                &foreach_get_f32(py, &vector_data, "vector", vector_expected.len())
                    .expect("attribute readback succeeds"),
                &vector_expected,
                "vector attribute",
            );

            let ints: Vec<i32> = (0..vertex_count)
                .map(|i| (i32::try_from(i).expect("cube vertex index fits i32") * 7) - 3)
                .collect();
            let int_attr = mesh
                .set_int_attribute(access, "ids", Attribute_domain::Point, &ints)
                .expect("set int");
            let int_data = int_attr
                .bind(py)
                .getattr(intern!(py, "data"))
                .expect("Blender property exists");
            assert_eq!(
                foreach_get_i32(py, &int_data, "value", vertex_count)
                    .expect("attribute readback succeeds"),
                ints,
                "integer attribute readback"
            );

            let bools: Vec<bool> = (0..vertex_count).map(|i| i % 2 == 0).collect();
            let bool_attr = mesh
                .set_bool_attribute(access, "flags", Attribute_domain::Point, &bools)
                .expect("set bool");
            let bool_data = bool_attr
                .bind(py)
                .getattr(intern!(py, "data"))
                .expect("Blender property exists");
            assert_eq!(
                foreach_get_bool(py, &bool_data, "value", vertex_count)
                    .expect("attribute readback succeeds"),
                bools,
                "boolean attribute readback"
            );

            // Color attribute on CORNER — must become the active color.
            let color_values: Vec<[f32; 4]> = vec![[0.125, 0.25, 0.5, 1.0]; loop_count];
            let col_attr = mesh
                .set_color_attribute(access, "Col", Attribute_domain::Corner, &color_values)
                .expect("set color");
            let colors = mesh
                .bind(py)
                .getattr(intern!(py, "color_attributes"))
                .expect("Blender property exists");
            assert_eq!(
                colors
                    .len()
                    .expect("Blender collection length is available"),
                1,
                "color write creates one color attribute"
            );
            let active_name: String = mesh
                .bind(py)
                .getattr(intern!(py, "color_attributes"))
                .expect("Blender property exists")
                .getattr(intern!(py, "active_color"))
                .expect("Blender property exists")
                .getattr(intern!(py, "name"))
                .expect("Blender property exists")
                .extract()
                .expect("Python value has the expected type");
            assert_eq!(active_name, "Col");
            assert_eq!(
                colors
                    .getattr(intern!(py, "active_color_index"))
                    .expect("Blender property exists")
                    .extract::<i64>()
                    .expect("Python value has the expected type"),
                0,
                "the sole color attribute must be active at index zero"
            );
            assert_eq!(
                common::rna_pointer(
                    &colors
                        .getattr(intern!(py, "active_color"))
                        .expect("Blender property exists")
                )
                .expect("RNA pointer is available"),
                common::rna_pointer(col_attr.bind(py).as_any()).expect("RNA pointer is available"),
                "active color pointer must be the returned attribute"
            );
            assert_eq!(
                col_attr
                    .bind(py)
                    .getattr(intern!(py, "data_type"))
                    .expect("Blender property exists")
                    .extract::<String>()
                    .expect("Python value has the expected type"),
                "FLOAT_COLOR"
            );
            let color_data = col_attr
                .bind(py)
                .getattr(intern!(py, "data"))
                .expect("Blender property exists");
            let color_expected: Vec<f32> = color_values.iter().flatten().copied().collect();
            assert_f32_readback(
                &foreach_get_f32(py, &color_data, "color", color_expected.len())
                    .expect("attribute readback succeeds"),
                &color_expected,
                "color attribute",
            );

            // UV map — must appear in uv_layers and become the active render UV.
            let uvs: Vec<[f32; 2]> = vec![[0.25, 0.75]; loop_count];
            let uv_layers_before = mesh
                .bind(py)
                .getattr(intern!(py, "uv_layers"))
                .expect("Blender property exists");
            let uv_count_before = uv_layers_before
                .len()
                .expect("Blender collection length is available");
            mesh.set_uv_map(access, "UVMap", &uvs).expect("set uv");
            let uv_layers = mesh
                .bind(py)
                .getattr(intern!(py, "uv_layers"))
                .expect("Blender property exists");
            assert_eq!(
                uv_layers
                    .len()
                    .expect("Blender collection length is available"),
                uv_count_before + 1,
                "new UV map adds exactly one layer"
            );
            let first_uv = uv_layers
                .call_method1(intern!(py, "get"), ("UVMap",))
                .expect("Blender method call succeeds");
            let first_uv_pointer =
                common::rna_pointer(&first_uv).expect("RNA pointer is available");
            let display_uv: String = uv_layers
                .getattr(intern!(py, "active"))
                .expect("Blender property exists")
                .getattr(intern!(py, "name"))
                .expect("Blender property exists")
                .extract()
                .expect("Python value has the expected type");
            assert_eq!(display_uv, "UVMap");
            let render_uv: String = uv_layers
                .getattr(intern!(py, "active_render"))
                .expect("Blender property exists")
                .getattr(intern!(py, "name"))
                .expect("Blender property exists")
                .extract()
                .expect("Python value has the expected type");
            assert_eq!(render_uv, "UVMap");
            assert_eq!(
                common::rna_pointer(
                    &uv_layers
                        .getattr(intern!(py, "active_render"))
                        .expect("Blender property exists")
                )
                .expect("RNA pointer is available"),
                first_uv_pointer,
                "new UV map becomes the exact active-render layer"
            );
            assert_eq!(
                uv_layers
                    .getattr(intern!(py, "active_render_index"))
                    .expect("Blender property exists")
                    .extract::<i64>()
                    .expect("Python value has the expected type"),
                0,
                "new UV map must be active-render at its collection index"
            );
            let first_uv_data = first_uv
                .getattr(intern!(py, "data"))
                .expect("Blender property exists");
            let uv_expected: Vec<f32> = uvs.iter().flatten().copied().collect();
            assert_f32_readback(
                &foreach_get_f32(py, &first_uv_data, "uv", uv_expected.len())
                    .expect("attribute readback succeeds"),
                &uv_expected,
                "UV map",
            );

            // A second, previously-absent UV map exercises the create branch (uv_layers.new)
            // and must become the sole active-render UV (active_render is exclusive).
            let uvs2: Vec<[f32; 2]> = vec![[0.1, 0.2]; loop_count];
            let uv_count_before_second = uv_layers
                .len()
                .expect("Blender collection length is available");
            mesh.set_uv_map(access, "Secondary", &uvs2)
                .expect("set second uv");
            let uv_layers = mesh
                .bind(py)
                .getattr(intern!(py, "uv_layers"))
                .expect("Blender property exists");
            assert_eq!(
                uv_layers
                    .len()
                    .expect("Blender collection length is available"),
                uv_count_before_second + 1,
                "second UV map adds exactly one layer"
            );
            assert_eq!(
                common::rna_pointer(
                    &uv_layers
                        .call_method1(intern!(py, "get"), ("UVMap",))
                        .expect("Blender method call succeeds")
                )
                .expect("RNA pointer is available"),
                first_uv_pointer,
                "existing UV layer retains its RNA identity"
            );
            let secondary_render: bool = uv_layers
                .call_method1(intern!(py, "get"), ("Secondary",))
                .expect("Blender method call succeeds")
                .getattr(intern!(py, "active_render"))
                .expect("Blender property exists")
                .extract()
                .expect("Python value has the expected type");
            let first_render: bool = uv_layers
                .call_method1(intern!(py, "get"), ("UVMap",))
                .expect("Blender method call succeeds")
                .getattr(intern!(py, "active_render"))
                .expect("Blender property exists")
                .extract()
                .expect("Python value has the expected type");
            assert!(
                secondary_render,
                "newly created UV map must be the active render UV"
            );
            assert!(
                !first_render,
                "prior UV map must no longer be the active render UV"
            );
            assert_eq!(
                common::rna_pointer(
                    &uv_layers
                        .getattr(intern!(py, "active_render"))
                        .expect("Blender property exists")
                )
                .expect("RNA pointer is available"),
                common::rna_pointer(
                    &uv_layers
                        .call_method1(intern!(py, "get"), ("Secondary",))
                        .expect("Blender method call succeeds")
                )
                .expect("RNA pointer is available"),
                "active-render collection pointer follows the selected layer"
            );
            assert_eq!(
                uv_layers
                    .getattr(intern!(py, "active_render_index"))
                    .expect("Blender property exists")
                    .extract::<i64>()
                    .expect("Python value has the expected type"),
                1,
                "second UV map must be active-render at index one"
            );
            let secondary_data = uv_layers
                .call_method1(intern!(py, "get"), ("Secondary",))
                .expect("Blender method call succeeds")
                .getattr(intern!(py, "data"))
                .expect("Blender property exists");
            let uv_expected2: Vec<f32> = uvs2.iter().flatten().copied().collect();
            assert_f32_readback(
                &foreach_get_f32(py, &secondary_data, "uv", uv_expected2.len())
                    .expect("attribute readback succeeds"),
                &uv_expected2,
                "second UV map",
            );

            // Display-active and render-active UVs are independent in Blender 5.2. Re-select
            // the first layer for display while keeping the second layer as the render default,
            // then exercise the existing-layer branch without allowing it to clobber either
            // display identity/index.
            let display_uv = uv_layers
                .call_method1(intern!(py, "get"), ("UVMap",))
                .expect("Blender method call succeeds");
            let secondary_uv = uv_layers
                .call_method1(intern!(py, "get"), ("Secondary",))
                .expect("Blender method call succeeds");
            uv_layers
                .setattr(intern!(py, "active"), display_uv.clone())
                .expect("Blender property assignment succeeds");
            uv_layers
                .setattr(intern!(py, "active_index"), 0_i64)
                .expect("Blender property assignment succeeds");
            let display_pointer_before =
                common::rna_pointer(&display_uv).expect("RNA pointer is available");
            let display_index_before: i64 = uv_layers
                .getattr(intern!(py, "active_index"))
                .expect("Blender property exists")
                .extract()
                .expect("Python value has the expected type");
            let render_pointer_before = common::rna_pointer(
                &uv_layers
                    .getattr(intern!(py, "active_render"))
                    .expect("Blender property exists"),
            )
            .expect("RNA pointer is available");
            let render_index_before: i64 = uv_layers
                .getattr(intern!(py, "active_render_index"))
                .expect("Blender property exists")
                .extract()
                .expect("Python value has the expected type");
            assert_eq!(
                render_pointer_before,
                common::rna_pointer(&secondary_uv).expect("RNA pointer is available")
            );
            mesh.set_uv_map(access, "Secondary", &uvs2)
                .expect("reuse existing uv with distinct display/render state");
            let uv_layers_after_reuse = mesh
                .bind(py)
                .getattr(intern!(py, "uv_layers"))
                .expect("Blender property exists");
            assert_eq!(
                common::rna_pointer(
                    &uv_layers_after_reuse
                        .getattr(intern!(py, "active"))
                        .expect("Blender property exists")
                )
                .expect("RNA pointer is available"),
                display_pointer_before,
                "existing UV write preserves display-active identity"
            );
            assert_eq!(
                uv_layers_after_reuse
                    .getattr(intern!(py, "active_index"))
                    .expect("Blender property exists")
                    .extract::<i64>()
                    .expect("Python value has the expected type"),
                display_index_before,
                "existing UV write preserves display-active index"
            );
            assert_eq!(
                common::rna_pointer(
                    &uv_layers_after_reuse
                        .getattr(intern!(py, "active_render"))
                        .expect("Blender property exists")
                )
                .expect("RNA pointer is available"),
                render_pointer_before,
                "existing UV write retains active-render identity"
            );
            assert_eq!(
                uv_layers_after_reuse
                    .getattr(intern!(py, "active_render_index"))
                    .expect("Blender property exists")
                    .extract::<i64>()
                    .expect("Python value has the expected type"),
                render_index_before,
                "existing UV write retains active-render index"
            );

            // Generic create + idempotent remove.
            let _ids = mesh
                .add_attribute(
                    access,
                    "fid",
                    Attribute_data_type::Int,
                    Attribute_domain::Face,
                )
                .expect("create");
            assert!(
                mesh.remove_attribute(access, "fid").expect("remove"),
                "generic attribute removal succeeds"
            );
            assert!(
                !mesh.remove_attribute(access, "fid").expect("remove again"),
                "generic attribute removal is idempotent"
            );

            // Length mismatch -> ValueError, and the mesh is untouched (validate-before-create:
            // no "bad" attribute is left behind).
            let attribute_count_before_bad = attributes
                .len()
                .expect("Blender collection length is available");
            let bad =
                mesh.set_float_attribute(access, "bad", Attribute_domain::Point, &[0.0f32, 1.0]);
            assert!(
                matches!(bad, Err(BlError::ValueError(_))),
                "float attribute length mismatch returns value error"
            );
            assert_eq!(
                attributes
                    .len()
                    .expect("Blender collection length is available"),
                attribute_count_before_bad,
                "length mismatch leaves generic attribute collection unchanged"
            );
            let bad_absent: bool = mesh
                .bind(py)
                .getattr(intern!(py, "attributes"))
                .expect("Blender property exists")
                .call_method1(intern!(py, "get"), ("bad",))
                .expect("Blender method call succeeds")
                .is_none();
            assert!(
                bad_absent,
                "a length-mismatch error must not create an attribute"
            );

            // Color length mismatch must also preserve both collection size and the exact active
            // color handle established above.
            let colors = mesh
                .bind(py)
                .getattr(intern!(py, "color_attributes"))
                .expect("Blender property exists");
            let color_count = colors
                .len()
                .expect("Blender collection length is available");
            let default_color_before: String = colors
                .getattr(intern!(py, "default_color_name"))
                .expect("Blender property exists")
                .extract()
                .expect("Python value has the expected type");
            let active_color_before = colors
                .getattr(intern!(py, "active_color"))
                .expect("Blender property exists");
            let active_color_pointer =
                common::rna_pointer(&active_color_before).expect("RNA pointer is available");
            let bad_color = mesh.set_color_attribute(
                access,
                "bad_color",
                Attribute_domain::Corner,
                &[[0.0, 0.0, 0.0, 1.0]],
            );
            assert!(
                matches!(bad_color, Err(BlError::ValueError(_))),
                "color attribute length mismatch returns value error"
            );
            let colors_after = mesh
                .bind(py)
                .getattr(intern!(py, "color_attributes"))
                .expect("Blender property exists");
            assert_eq!(
                colors_after
                    .len()
                    .expect("Blender collection length is available"),
                color_count
            );
            assert_eq!(
                colors_after
                    .getattr(intern!(py, "default_color_name"))
                    .expect("Blender property exists")
                    .extract::<String>()
                    .expect("Python value has the expected type"),
                default_color_before,
                "color length mismatch preserves exact default color name"
            );
            assert_eq!(
                common::rna_pointer(
                    &colors_after
                        .getattr(intern!(py, "active_color"))
                        .expect("Blender property exists")
                )
                .expect("RNA pointer is available"),
                active_color_pointer,
                "color length mismatch preserves active RNA identity"
            );

            // UV length mismatch must preserve the collection and active-render flags exactly.
            let secondary = uv_layers
                .call_method1(intern!(py, "get"), ("Secondary",))
                .expect("Blender method call succeeds");
            let uv_count = uv_layers
                .len()
                .expect("Blender collection length is available");
            let secondary_pointer =
                common::rna_pointer(&secondary).expect("RNA pointer is available");
            let active_pointer = common::rna_pointer(
                &uv_layers
                    .getattr(intern!(py, "active"))
                    .expect("Blender property exists"),
            )
            .expect("RNA pointer is available");
            let active_index: i64 = uv_layers
                .getattr(intern!(py, "active_index"))
                .expect("Blender property exists")
                .extract()
                .expect("Python value has the expected type");
            let active_render_pointer = common::rna_pointer(
                &uv_layers
                    .getattr(intern!(py, "active_render"))
                    .expect("Blender property exists"),
            )
            .expect("RNA pointer is available");
            let active_render_index: i64 = uv_layers
                .getattr(intern!(py, "active_render_index"))
                .expect("Blender property exists")
                .extract()
                .expect("Python value has the expected type");
            let bad_uv = mesh.set_uv_map(access, "bad_uv", &[[0.0, 0.0]; 1]);
            assert!(
                matches!(bad_uv, Err(BlError::ValueError(_))),
                "uv map length mismatch returns value error"
            );
            let uv_layers_after = mesh
                .bind(py)
                .getattr(intern!(py, "uv_layers"))
                .expect("Blender property exists");
            assert_eq!(
                uv_layers_after
                    .len()
                    .expect("Blender collection length is available"),
                uv_count
            );
            let secondary_after = uv_layers_after
                .call_method1(intern!(py, "get"), ("Secondary",))
                .expect("Blender method call succeeds");
            assert_eq!(
                common::rna_pointer(&secondary_after).expect("RNA pointer is available"),
                secondary_pointer
            );
            assert_eq!(
                common::rna_pointer(
                    &uv_layers_after
                        .getattr(intern!(py, "active_render"))
                        .expect("Blender property exists")
                )
                .expect("RNA pointer is available"),
                active_render_pointer,
                "UV length mismatch preserves active-render RNA identity"
            );
            assert_eq!(
                common::rna_pointer(
                    &uv_layers_after
                        .getattr(intern!(py, "active"))
                        .expect("Blender property exists")
                )
                .expect("RNA pointer is available"),
                active_pointer,
                "UV length mismatch preserves display-active RNA identity"
            );
            assert_eq!(
                uv_layers_after
                    .getattr(intern!(py, "active_index"))
                    .expect("Blender property exists")
                    .extract::<i64>()
                    .expect("Python value has the expected type"),
                active_index,
                "UV length mismatch preserves display-active index"
            );
            assert_eq!(
                uv_layers_after
                    .getattr(intern!(py, "active_render_index"))
                    .expect("Blender property exists")
                    .extract::<i64>()
                    .expect("Python value has the expected type"),
                active_render_index,
                "UV length mismatch preserves active-render index"
            );
            assert!(
                secondary_after
                    .getattr(intern!(py, "active_render"))
                    .expect("Blender property exists")
                    .extract::<bool>()
                    .expect("Python value has the expected type"),
                "secondary uv layer remains active for render"
            );

            // Upsert reuse -> still exactly one "temp" attribute (no ".001").
            mesh.set_float_attribute(access, "temp", Attribute_domain::Point, &temps)
                .expect("upsert");
            let no_dup: bool = mesh
                .bind(py)
                .getattr(intern!(py, "attributes"))
                .expect("Blender property exists")
                .call_method1(intern!(py, "get"), ("temp.001",))
                .expect("Blender method call succeeds")
                .is_none();
            assert!(no_dup, "upsert must not create a duplicate .001 attribute");
        });
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    #[expect(
        clippy::too_many_lines,
        reason = "each bulk setter's non-finite rejection is checked against one shared snapshot"
    )]
    fn non_finite_bulk_inputs_leave_attribute_collections_unchanged() {
        use blr::{MeshAttributeExt, MeshExt, ObjectPrimitivesExt};

        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let _cube = Object::try_new_mesh_primitive_cube(
                access,
                2.0,
                PrimitiveUvs::Skip,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )
            .expect("cube");
            let mesh = Mesh::from_active(access).expect("active mesh");
            let vertex_count: usize = mesh
                .bind(py)
                .getattr(intern!(py, "attributes"))
                .expect("Blender property exists")
                .call_method1(intern!(py, "domain_size"), ("POINT",))
                .expect("Blender method call succeeds")
                .extract::<i64>()
                .expect("Python value has the expected type")
                .try_into()
                .expect("domain size fits usize");
            let loop_count: usize = mesh
                .bind(py)
                .getattr(intern!(py, "attributes"))
                .expect("Blender property exists")
                .call_method1(intern!(py, "domain_size"), ("CORNER",))
                .expect("Blender method call succeeds")
                .extract::<i64>()
                .expect("Python value has the expected type")
                .try_into()
                .expect("domain size fits usize");

            let attributes = mesh
                .bind(py)
                .getattr(intern!(py, "attributes"))
                .expect("Blender property exists");
            let colors = mesh
                .bind(py)
                .getattr(intern!(py, "color_attributes"))
                .expect("Blender property exists");
            let uv_layers = mesh
                .bind(py)
                .getattr(intern!(py, "uv_layers"))
                .expect("Blender property exists");
            let counts = (
                attributes
                    .len()
                    .expect("Blender collection length is available"),
                colors
                    .len()
                    .expect("Blender collection length is available"),
                uv_layers
                    .len()
                    .expect("Blender collection length is available"),
            );

            let mut float_values = vec![0.0_f32; vertex_count];
            float_values[vertex_count / 2] = f32::NAN;
            assert!(
                matches!(
                    mesh.set_float_attribute(
                        access,
                        "bad_float",
                        Attribute_domain::Point,
                        &float_values
                    ),
                    Err(BlError::ValueError(_))
                ),
                "non-finite float attribute input returns value error"
            );

            let mut vector_values = vec![[0.0_f32; 3]; vertex_count];
            vector_values[vertex_count / 2][1] = f32::INFINITY;
            assert!(
                matches!(
                    mesh.set_vector_attribute(
                        access,
                        "bad_vector",
                        Attribute_domain::Point,
                        &vector_values
                    ),
                    Err(BlError::ValueError(_))
                ),
                "non-finite vector attribute input returns value error"
            );

            let mut color_values = vec![[0.0_f32; 4]; loop_count];
            color_values[loop_count / 2][2] = f32::NEG_INFINITY;
            assert!(
                matches!(
                    mesh.set_color_attribute(
                        access,
                        "bad_color",
                        Attribute_domain::Corner,
                        &color_values
                    ),
                    Err(BlError::ValueError(_))
                ),
                "non-finite color attribute input returns value error"
            );

            let mut uv_values = vec![[0.0_f32; 2]; loop_count];
            uv_values[loop_count / 2][0] = f32::NAN;
            assert!(
                matches!(
                    mesh.set_uv_map(access, "bad_uv", &uv_values),
                    Err(BlError::ValueError(_))
                ),
                "non-finite uv map input returns value error"
            );

            assert_eq!(
                (
                    attributes
                        .len()
                        .expect("Blender collection length is available"),
                    colors
                        .len()
                        .expect("Blender collection length is available"),
                    uv_layers
                        .len()
                        .expect("Blender collection length is available")
                ),
                counts,
                "rejecting a non-finite value must not create or remove collection members"
            );
            for (collection, name) in [
                (&attributes, "bad_float"),
                (&attributes, "bad_vector"),
                (&colors, "bad_color"),
                (&uv_layers, "bad_uv"),
            ] {
                assert!(
                    collection
                        .call_method1(intern!(py, "get"), (name,))
                        .expect("Blender method call succeeds")
                        .is_none(),
                    "failed {name} input must not leave a collection member"
                );
            }
        });
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn typed_attribute_collection_get_by_key_matches_remove() {
        use blr::raw::blr_sys::bpy::types::MeshMethods;
        use blr::{MeshAttributeExt, MeshExt, ObjectPrimitivesExt};

        // Typed read surface: Mesh.attributes as PyCollection<Attribute> — len, indexed get, and
        // string-keyed lookup must agree. Backs `MeshAttributeExt::remove_attribute`.
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let _cube = Object::try_new_mesh_primitive_cube(
                access,
                2.0,
                PrimitiveUvs::Generate,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )
            .expect("cube");
            let mesh = Mesh::from_active(access).expect("active mesh");

            mesh.add_attribute(
                access,
                "fid",
                Attribute_data_type::Int,
                Attribute_domain::Face,
            )
            .expect("create");

            let attributes = mesh.attributes(py).expect("attributes collection");
            let n = attributes.len(py).expect("len");
            assert!(
                !attributes.is_empty(py).expect("is_empty"),
                "typed attribute collection contains the created attribute"
            );
            let found = attributes
                .get_by_key(py, "fid")
                .expect("get_by_key")
                .expect("fid attribute present");
            assert_eq!(
                found
                    .bind(py)
                    .getattr(intern!(py, "name"))
                    .expect("Blender property exists")
                    .extract::<String>()
                    .expect("Python value has the expected type"),
                "fid"
            );
            assert!(
                attributes
                    .get_by_key(py, "nope")
                    .expect("get_by_key miss")
                    .is_none(),
                "missing key -> None"
            );
            assert!(
                attributes
                    .get(py, n)
                    .expect("collection lookup succeeds")
                    .is_none(),
                "out-of-range indexing is Ok(None)"
            );

            // The converted helper still removes exactly the matching attribute.
            assert!(
                mesh.remove_attribute(access, "fid").expect("remove"),
                "typed lookup attribute is removed"
            );
            assert!(
                mesh.attributes(py)
                    .expect("attributes collection")
                    .get_by_key(py, "fid")
                    .expect("get_by_key after remove")
                    .is_none(),
                "fid must be gone after remove_attribute"
            );
            assert!(
                !mesh.remove_attribute(access, "fid").expect("remove again"),
                "repeated typed lookup attribute removal returns false"
            );
        });
    }
}
