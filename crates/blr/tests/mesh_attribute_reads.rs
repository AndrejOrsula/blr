//! Live typed reads of mesh attributes across data types and domains, checked against
//! index-derived fixture values.

use blr::types::objects::mesh_attributes::MeshAttributeData;
use blr::{
    Attribute_data_type, Attribute_domain, BlendProject, BlenderSession, Mesh, Object, Object_mode,
    PrimitiveUvs,
};
use pyo3::Python;

fn fixture_index(index: usize) -> f32 {
    f32::from(u16::try_from(index).expect("fixture index fits u16"))
}

fn fixture_signed_index(index: usize) -> i32 {
    i32::from(u16::try_from(index).expect("fixture index fits u16"))
}

#[test]
#[ignore = "requires a live bpy interpreter; run in the bpy container"]
#[expect(
    clippy::too_many_lines,
    reason = "one live-Blender fixture is read through every supported storage type in sequence"
)]
fn owned_mesh_attribute_reads_cover_supported_storage_and_uv_membership() {
    use blr::prelude::PyObjectBase;
    use blr::{MeshAttributeExt, MeshExt, ObjectExt, ObjectPrimitivesExt};
    use pyo3::prelude::PyAnyMethods;

    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py).expect("session");
        let _blend = BlendProject::empty(&session).expect("factory reset");
        let access = session.access(py).expect("access");
        let empty_raw = py
            .import("bpy")
            .expect("bpy")
            .getattr("data")
            .expect("bpy.data")
            .getattr("meshes")
            .expect("bpy.data.meshes")
            .call_method1("new", ("owned_empty_mesh",))
            .expect("create empty mesh");
        let empty_mesh = Mesh::from_py_any(empty_raw).expect("wrap empty mesh");
        empty_mesh
            .add_attribute(
                access,
                "empty_float",
                Attribute_data_type::Float,
                Attribute_domain::Point,
            )
            .expect("create empty attribute");
        let empty = empty_mesh
            .read_attribute(access, "empty_float")
            .expect("read empty attribute")
            .expect("empty attribute exists");
        assert_eq!(empty.info.len, 0);
        assert_eq!(empty.data, MeshAttributeData::Float(Vec::new()));

        let cube = Object::try_new_mesh_primitive_cube(
            access,
            1.0,
            PrimitiveUvs::Skip,
            [0.0; 3],
            [0.0; 3],
            [1.0; 3],
        )
        .expect("cube");
        let mesh = Mesh::from_active(access).expect("active mesh");
        cube.set_mode(access, Object_mode::Edit)
            .expect("enter edit mode");
        assert!(
            mesh.attribute_info(access)
                .expect_err("the mesh being edited must reject owned reads")
                .to_string()
                .contains("Edit Mode"),
            "the mesh being edited rejects owned metadata reads"
        );
        assert!(
            empty_mesh
                .read_attribute(access, "empty_float")
                .expect("an unrelated mesh remains readable")
                .is_some(),
            "an unrelated mesh remains readable during edit mode"
        );
        cube.set_mode(access, Object_mode::Object)
            .expect("return to object mode");
        let domains = [
            Attribute_domain::Point,
            Attribute_domain::Edge,
            Attribute_domain::Face,
            Attribute_domain::Corner,
        ];
        let types = [
            Attribute_data_type::Float,
            Attribute_data_type::Int,
            Attribute_data_type::Boolean,
            Attribute_data_type::FloatVector,
            Attribute_data_type::FloatColor,
            Attribute_data_type::ByteColor,
            Attribute_data_type::Float2,
        ];

        for data_type in types {
            for domain in domains {
                let name = format!("owned_{data_type:?}_{domain:?}");
                mesh.add_attribute(access, &name, data_type, domain)
                    .expect("create supported attribute");
                let len = match domain {
                    Attribute_domain::Point => 8,
                    Attribute_domain::Edge => 12,
                    Attribute_domain::Face => 6,
                    Attribute_domain::Corner => 24,
                    _ => unreachable!(),
                };
                let attribute_data = mesh
                    .bind(py)
                    .getattr("attributes")
                    .expect("attributes")
                    .call_method1("get", (&name,))
                    .expect("lookup attribute")
                    .getattr("data")
                    .expect("attribute data");
                let expected_data = match data_type {
                    Attribute_data_type::Float => {
                        let values: Vec<f32> = (0..len)
                            .map(|index| fixture_index(index) * 0.25 - 1.25)
                            .collect();
                        attribute_data
                            .call_method1("foreach_set", ("value", &values))
                            .expect("write float values");
                        MeshAttributeData::Float(values)
                    }
                    Attribute_data_type::Int => {
                        let values: Vec<i32> = (0..len)
                            .map(|index| fixture_signed_index(index) * 7 - 19)
                            .collect();
                        attribute_data
                            .call_method1("foreach_set", ("value", &values))
                            .expect("write signed integer values");
                        MeshAttributeData::Int(values)
                    }
                    Attribute_data_type::Boolean => {
                        let values: Vec<bool> = (0..len).map(|index| index % 3 == 1).collect();
                        attribute_data
                            .call_method1("foreach_set", ("value", &values))
                            .expect("write mixed boolean values");
                        MeshAttributeData::Bool(values)
                    }
                    Attribute_data_type::FloatVector => {
                        let values: Vec<[f32; 3]> = (0..len)
                            .map(|index| {
                                let value = fixture_index(index);
                                [value + 0.125, -value - 0.375, value * 0.5 + 0.625]
                            })
                            .collect();
                        let flat: Vec<f32> = values.iter().flatten().copied().collect();
                        attribute_data
                            .call_method1("foreach_set", ("vector", &flat))
                            .expect("write vector values");
                        MeshAttributeData::Vector(values)
                    }
                    Attribute_data_type::FloatColor | Attribute_data_type::ByteColor => {
                        let values: Vec<[f32; 4]> = (0..len)
                            .map(|index| {
                                let value = fixture_index(index);
                                [
                                    (value * 0.11 + 0.13) % 0.85 + 0.05,
                                    (value * 0.17 + 0.09) % 0.85 + 0.05,
                                    (value * 0.23 + 0.21) % 0.85 + 0.05,
                                    0.73,
                                ]
                            })
                            .collect();
                        let flat: Vec<f32> = values.iter().flatten().copied().collect();
                        attribute_data
                            .call_method1("foreach_set", ("color", &flat))
                            .expect("write scene-linear RGBA values");
                        MeshAttributeData::Color(values)
                    }
                    Attribute_data_type::Float2 => {
                        let values: Vec<[f32; 2]> = (0..len)
                            .map(|index| {
                                let value = fixture_index(index);
                                [value * 0.375 + 0.125, -value * 0.625 - 0.25]
                            })
                            .collect();
                        let flat: Vec<f32> = values.iter().flatten().copied().collect();
                        attribute_data
                            .call_method1("foreach_set", ("vector", &flat))
                            .expect("write FLOAT2 values");
                        MeshAttributeData::Float2(values)
                    }
                    _ => unreachable!("the matrix contains only supported storage types"),
                };
                let snapshot = mesh
                    .read_attribute(access, &name)
                    .expect("typed read")
                    .expect("present attribute");
                assert_eq!(snapshot.info.data_type, data_type);
                assert_eq!(snapshot.info.domain, domain);
                assert!(
                    !snapshot.info.is_internal,
                    "created attributes are not internal"
                );
                assert_eq!(snapshot.info.len, len);
                if data_type == Attribute_data_type::ByteColor {
                    let (MeshAttributeData::Color(actual), MeshAttributeData::Color(expected)) =
                        (&snapshot.data, &expected_data)
                    else {
                        panic!("byte color uses owned RGBA values");
                    };
                    let mut quantized = false;
                    let components = actual.iter().flatten().zip(expected.iter().flatten());
                    for (actual, expected) in components {
                        let difference = (actual - expected).abs();
                        assert!(
                            difference <= 1.0 / 255.0 + 1.0e-6,
                            "byte color component got {actual}, expected {expected}"
                        );
                        quantized |= difference > 1.0e-5;
                    }
                    assert!(quantized, "byte storage must retain its quantization");
                } else {
                    assert_eq!(snapshot.data, expected_data);
                }
                if data_type == Attribute_data_type::Int && domain == Attribute_domain::Point {
                    let attributes = mesh.bind(py).getattr("attributes").expect("attributes");
                    let native = attributes
                        .call_method1("get", (&name,))
                        .expect("lookup owned integer attribute");
                    attributes
                        .call_method1("remove", (&native,))
                        .expect("remove native integer attribute");
                    assert_eq!(snapshot.data, expected_data);
                }
            }
        }

        mesh.add_attribute(
            access,
            "unsupported_quaternion",
            Attribute_data_type::Quaternion,
            Attribute_domain::Point,
        )
        .expect("create unsupported storage for metadata");
        let metadata = mesh.attribute_info(access).expect("all metadata");
        assert!(
            metadata.iter().any(|info| info.is_internal),
            "attribute metadata includes internal attributes"
        );
        assert!(
            metadata.iter().any(|info| {
                info.name == "unsupported_quaternion"
                    && info.data_type == Attribute_data_type::Quaternion
            }),
            "metadata includes the unsupported quaternion attribute"
        );
        assert!(
            mesh.read_attribute(access, "unsupported_quaternion")
                .expect_err("unsupported typed read")
                .to_string()
                .contains("unsupported"),
            "unsupported attribute types reject typed reads"
        );
        assert!(
            mesh.read_attribute(access, "missing_attribute")
                .expect("missing lookup")
                .is_none(),
            "missing attributes return no typed value"
        );

        mesh.set_uv_map(access, "owned_uv", &[[0.25, 0.75]; 24])
            .expect("create uv layer");
        mesh.add_attribute(
            access,
            "uv_lookalike",
            Attribute_data_type::FloatVector,
            Attribute_domain::Corner,
        )
        .expect("create non-UV attribute with a UV-like name");
        let uv = mesh
            .read_uv_map(access, "owned_uv")
            .expect("read verified UV layer")
            .expect("UV layer present");
        assert_eq!(uv, vec![[0.25, 0.75]; 24]);
        assert!(
            mesh.read_uv_map(access, "uv_lookalike")
                .expect("lookalike membership check")
                .is_none(),
            "a UV-like attribute name does not imply UV membership"
        );
        assert!(
            mesh.read_uv_map(access, "missing_uv")
                .expect("missing UV")
                .is_none(),
            "missing UV layers return no UV data"
        );
    });
}
