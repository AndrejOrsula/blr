//! Host checks for the color conversions in `blr::math`, which no workflow test reaches.

use blr::math;
use blr::nalgebra::{Vector3, Vector4};

#[test]
fn rgb_to_vec3_keeps_channel_order() {
    assert_eq!(
        math::rgb_to_vec3([0.25, 0.5, 0.75]),
        Vector3::new(0.25, 0.5, 0.75)
    );
}

#[test]
fn rgba_to_vec4_keeps_channel_order_with_alpha_last() {
    assert_eq!(
        math::rgba_to_vec4([0.1, 0.2, 0.3, 0.4]),
        Vector4::new(0.1, 0.2, 0.3, 0.4)
    );
}
