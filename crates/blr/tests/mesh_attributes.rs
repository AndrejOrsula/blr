//! Live round-trip for `MeshAttributeExt` — run one-test-per-process in the bpy container
//! (`bpy` is thread-bound). Compile-verified locally with `--no-run`.

#[cfg(test)]
mod tests {
    use blr::prelude::*;
    use blr::{Attribute_domain, BlError, Mesh, Object};
    use pyo3::intern;
    use pyo3::prelude::*;

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn mesh_attributes_round_trip() {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let _cube =
                Object::new_mesh_primitive_cube(access, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3])
                    .expect("cube");
            let mesh = Mesh::from_active(access).expect("active mesh");

            let n_verts = mesh
                .bind(py)
                .getattr(intern!(py, "attributes"))
                .unwrap()
                .call_method1(intern!(py, "domain_size"), ("POINT",))
                .unwrap()
                .extract::<i64>()
                .unwrap() as usize;
            let n_loops = mesh
                .bind(py)
                .getattr(intern!(py, "attributes"))
                .unwrap()
                .call_method1(intern!(py, "domain_size"), ("CORNER",))
                .unwrap()
                .extract::<i64>()
                .unwrap() as usize;
            assert_eq!(n_verts, 8);
            assert_eq!(n_loops, 24);

            // Float attribute on POINT, then read a value back.
            let temps: Vec<f32> = (0..n_verts).map(|i| i as f32 * 0.5).collect();
            let float_attr = mesh
                .set_float_attribute(access, "temp", Attribute_domain::Point, &temps)
                .expect("set float");
            assert_eq!(
                float_attr
                    .bind(py)
                    .getattr(intern!(py, "data_type"))
                    .unwrap()
                    .extract::<String>()
                    .unwrap(),
                "FLOAT"
            );
            // Re-read element 3 directly to assert.
            let v3: f32 = float_attr
                .bind(py)
                .getattr(intern!(py, "data"))
                .unwrap()
                .call_method1(intern!(py, "__getitem__"), (3usize,))
                .unwrap()
                .getattr(intern!(py, "value"))
                .unwrap()
                .extract()
                .unwrap();
            assert!((v3 - 1.5).abs() < 1e-6);

            // Vector attribute on POINT.
            let vecs: Vec<[f32; 3]> = (0..n_verts).map(|i| [i as f32, 0.0, 0.0]).collect();
            mesh.set_vector_attribute(access, "vel", Attribute_domain::Point, &vecs)
                .expect("set vector");

            // Color attribute on CORNER — must become the active color.
            let cols: Vec<[f32; 4]> = vec![[1.0, 0.0, 0.0, 1.0]; n_loops];
            let col_attr = mesh
                .set_color_attribute(access, "Col", Attribute_domain::Corner, &cols)
                .expect("set color");
            let active_name: String = mesh
                .bind(py)
                .getattr(intern!(py, "color_attributes"))
                .unwrap()
                .getattr(intern!(py, "active_color"))
                .unwrap()
                .getattr(intern!(py, "name"))
                .unwrap()
                .extract()
                .unwrap();
            assert_eq!(active_name, "Col");
            assert_eq!(
                col_attr
                    .bind(py)
                    .getattr(intern!(py, "data_type"))
                    .unwrap()
                    .extract::<String>()
                    .unwrap(),
                "FLOAT_COLOR"
            );

            // UV map — must appear in uv_layers and become the active render UV.
            let uvs: Vec<[f32; 2]> = vec![[0.25, 0.75]; n_loops];
            mesh.set_uv_map(access, "UVMap", &uvs).expect("set uv");
            let render_uv: String = mesh
                .bind(py)
                .getattr(intern!(py, "uv_layers"))
                .unwrap()
                .getattr(intern!(py, "active"))
                .unwrap()
                .getattr(intern!(py, "name"))
                .unwrap()
                .extract()
                .unwrap();
            assert_eq!(render_uv, "UVMap");

            // A second, previously-absent UV map exercises the create branch (uv_layers.new)
            // and must become the sole active-render UV (active_render is exclusive).
            let uvs2: Vec<[f32; 2]> = vec![[0.1, 0.2]; n_loops];
            mesh.set_uv_map(access, "Secondary", &uvs2)
                .expect("set second uv");
            let uv_layers = mesh.bind(py).getattr(intern!(py, "uv_layers")).unwrap();
            let secondary_render: bool = uv_layers
                .call_method1(intern!(py, "get"), ("Secondary",))
                .unwrap()
                .getattr(intern!(py, "active_render"))
                .unwrap()
                .extract()
                .unwrap();
            let first_render: bool = uv_layers
                .call_method1(intern!(py, "get"), ("UVMap",))
                .unwrap()
                .getattr(intern!(py, "active_render"))
                .unwrap()
                .extract()
                .unwrap();
            assert!(
                secondary_render,
                "newly created UV map must be the active render UV"
            );
            assert!(
                !first_render,
                "prior UV map must no longer be the active render UV"
            );

            // Generic create + idempotent remove.
            let _ids = mesh
                .add_attribute(
                    access,
                    "fid",
                    blr::Attribute_data_type::Int,
                    Attribute_domain::Face,
                )
                .expect("create");
            assert!(mesh.remove_attribute(access, "fid").expect("remove"));
            assert!(!mesh.remove_attribute(access, "fid").expect("remove again"));

            // Length mismatch -> ValueError, and the mesh is untouched (validate-before-create:
            // no "bad" attribute is left behind).
            let bad =
                mesh.set_float_attribute(access, "bad", Attribute_domain::Point, &[0.0f32, 1.0]);
            assert!(matches!(bad, Err(BlError::ValueError(_))));
            let bad_absent: bool = mesh
                .bind(py)
                .getattr(intern!(py, "attributes"))
                .unwrap()
                .call_method1(intern!(py, "get"), ("bad",))
                .unwrap()
                .is_none();
            assert!(
                bad_absent,
                "a length-mismatch error must not create an attribute"
            );

            // Upsert reuse -> still exactly one "temp" attribute (no ".001").
            mesh.set_float_attribute(access, "temp", Attribute_domain::Point, &temps)
                .expect("upsert");
            let no_dup: bool = mesh
                .bind(py)
                .getattr(intern!(py, "attributes"))
                .unwrap()
                .call_method1(intern!(py, "get"), ("temp.001",))
                .unwrap()
                .is_none();
            assert!(no_dup, "upsert must not create a duplicate .001 attribute");
        });
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn typed_attribute_collection_get_by_key_matches_remove() {
        // Typed read surface: Mesh.attributes as PyCollection<Attribute> — len, indexed get, and
        // string-keyed lookup must agree. Backs `MeshAttributeExt::remove_attribute`.
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let _cube =
                Object::new_mesh_primitive_cube(access, 2.0, true, [0.0; 3], [0.0; 3], [1.0; 3])
                    .expect("cube");
            let mesh = Mesh::from_active(access).expect("active mesh");

            mesh.add_attribute(
                access,
                "fid",
                blr::Attribute_data_type::Int,
                Attribute_domain::Face,
            )
            .expect("create");

            let attributes = mesh.attributes(py).expect("attributes collection");
            let n = attributes.len(py).expect("len");
            assert!(!attributes.is_empty(py).expect("is_empty"));
            let found = attributes
                .get_by_key(py, "fid")
                .expect("get_by_key")
                .expect("fid attribute present");
            assert_eq!(
                found
                    .bind(py)
                    .getattr(intern!(py, "name"))
                    .unwrap()
                    .extract::<String>()
                    .unwrap(),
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
                attributes.get(py, n).unwrap().is_none(),
                "out-of-range indexing is Ok(None)"
            );

            // The converted helper still removes exactly the matching attribute.
            assert!(mesh.remove_attribute(access, "fid").expect("remove"));
            assert!(
                mesh.attributes(py)
                    .expect("attributes collection")
                    .get_by_key(py, "fid")
                    .expect("get_by_key after remove")
                    .is_none(),
                "fid must be gone after remove_attribute"
            );
            assert!(!mesh.remove_attribute(access, "fid").expect("remove again"));
        });
    }
}
