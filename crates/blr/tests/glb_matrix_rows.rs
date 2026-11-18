//! `GlbObjectDescription::matrix_world_rows` keeps row order and every `f64` value, converts to
//! the math matrix type and rejects each malformed shape with context.

use blr::gltf::GlbObjectDescription;
use blr::{BlError, math};

fn description(matrix_world: Vec<Vec<f64>>) -> GlbObjectDescription {
    GlbObjectDescription {
        name: "Observed".into(),
        object_type: "MESH".into(),
        data_name: None,
        matrix_world,
    }
}

#[test]
fn matrix_world_rows_preserves_row_order_and_converts_to_math_matrix() {
    let expected = [
        [1.0, 2.0, 3.0, 4.0],
        [5.0, 6.0, 7.0, 8.0],
        [9.0, 10.0, 11.0, 12.0],
        [13.0, 14.0, 15.0, 16.0],
    ];
    let object = description(expected.into_iter().map(Vec::from).collect());

    let rows = object.matrix_world_rows().expect("four by four matrix");
    assert_eq!(rows, expected);
    assert_eq!(math::mat4_to_rows(&math::mat4_from_rows(rows)), expected);
}

#[test]
fn matrix_world_rows_rejects_each_malformed_shape_with_context() {
    let cases = [
        (Vec::new(), "0 rows"),
        (vec![vec![0.0; 4]; 3], "3 rows"),
        (vec![vec![0.0; 4]; 5], "5 rows"),
        (
            vec![vec![0.0; 4], vec![0.0; 3], vec![0.0; 4], vec![0.0; 4]],
            "row 1 has 3 columns",
        ),
        (
            vec![vec![0.0; 4], vec![0.0; 5], vec![0.0; 4], vec![0.0; 4]],
            "row 1 has 5 columns",
        ),
    ];

    for (matrix, expected_message) in cases {
        let error = description(matrix)
            .matrix_world_rows()
            .expect_err("malformed matrix shape");
        assert!(
            matches!(&error, BlError::ValueError(message) if message.contains(expected_message)),
            "unexpected shape error: {error}"
        );
    }
}

#[test]
fn matrix_world_rows_preserves_all_f64_values() {
    let payload_nan = f64::from_bits(0x7ff8_0000_0000_0042);
    let expected = [
        [payload_nan, f64::INFINITY, f64::NEG_INFINITY, -0.0],
        [1.0, 2.0, 3.0, 4.0],
        [5.0, 6.0, 7.0, 8.0],
        [9.0, 10.0, 11.0, 12.0],
    ];
    let object = description(expected.into_iter().map(Vec::from).collect());

    let actual = object.matrix_world_rows().expect("valid matrix shape");
    let components = actual
        .into_iter()
        .flatten()
        .zip(expected.into_iter().flatten())
        .enumerate();
    for (index, (actual, expected)) in components {
        assert_eq!(
            actual.to_bits(),
            expected.to_bits(),
            "matrix_world component {index} did not preserve its f64 bits"
        );
    }
}
