//! Math conversions between Blender's raw `bpy`/`blr_sys` array layouts and a typed math backend.
//!
//! # Conventions (pinned)
//!
//! `blr_sys` returns every numeric vector/matrix as `f64` (RNA C-float is widened to `f64`),
//! so this layer standardizes on `f64` throughout.
//!
//! - **Vectors**: `[f64; 3]` (location, scale, dimensions, euler-as-vector, rgb).
//! - **Quaternions**: Blender stores quaternions as **WXYZ** (`rotation_quaternion`), whereas
//!   `nalgebra::Quaternion::new` takes `(w, i, j, k)` and `glam::DQuat` is **XYZW**. The reorder
//!   is performed explicitly here — see [`quat_from_wxyz`] / [`quat_to_wxyz`]. Finite, non-zero
//!   inputs are normalized by both backends; zero or non-finite input returns the identity.
//! - **Axis-angle**: Blender stores `rotation_axis_angle` as `[angle, x, y, z]`.
//! - **Matrices**: RNA / `blr_sys` yields `[[f64; 4]; 4]` in **row-major** order (outer index =
//!   first RNA dimension = row). `nalgebra::Matrix4` is **column-major**, so [`mat4_from_rows`]
//!   builds it via `from_row_iterator` (which interprets the flattened input row-major) and
//!   [`mat4_to_rows`] reads element `(row, col)`. `glam::DMat4` is column-major and is built by
//!   transposing into columns.
//! - **Euler**: `[f64; 3]` interpreted as the default Blender `XYZ` order. Non-`XYZ`
//!   `rotation_mode` values need per-mode handling and are not covered by [`euler_xyz_from`].
//! - **Colors**: `rgb = [f64; 3]`, `rgba = [f64; 4]`.
//!
//! `nalgebra` is the always-on default backend; `glam` conversions live behind the optional
//! `glam` feature.

#![cfg_attr(
    feature = "glam",
    doc = "The optional [`glam_conv`] module provides the glam backend."
)]
#![cfg_attr(
    not(feature = "glam"),
    doc = "The optional `glam_conv` module provides the glam backend when the `glam` feature is enabled."
)]

mod conversions;

pub use conversions::{
    AxisAngle, axis_angle_from, axis_angle_to, euler_xyz_from, euler_xyz_to, mat4_from_rows,
    mat4_to_rows, quat_from_wxyz, quat_to_wxyz, rgb_to_vec3, rgba_to_vec4, vec3_from, vec3_to,
};

/// `glam` (f64) conversions, gated behind the `glam` feature.
#[cfg(feature = "glam")]
#[path = "glam_conv.rs"]
pub mod glam_conv;

#[cfg(test)]
mod tests {
    use super::*;
    use nalgebra::Vector3;
    use std::f64::consts::FRAC_1_SQRT_2;

    fn approx(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-12, "expected {b}, got {a}");
    }

    #[test]
    #[allow(
        clippy::float_cmp,
        reason = "components are copied without arithmetic, so exact equality is the contract"
    )]
    fn math_vec3_roundtrip() {
        let v = [1.5, -2.0, 3.25];
        assert_eq!(vec3_to(&vec3_from(v)), v);
    }

    #[test]
    #[allow(
        clippy::float_cmp,
        reason = "identity input and the invalid-input fallback yield exact literal components"
    )]
    fn math_quat_wxyz_roundtrip() {
        // Already-unit quaternion (norm == 1) so normalization is a no-op.
        let wxyz = [0.5, 0.5, 0.5, 0.5];
        let back = quat_to_wxyz(&quat_from_wxyz(wxyz));
        for i in 0..4 {
            approx(back[i], wxyz[i]);
        }
        // Identity.
        assert_eq!(
            quat_to_wxyz(&quat_from_wxyz([1.0, 0.0, 0.0, 0.0])),
            [1.0, 0.0, 0.0, 0.0]
        );
        // The infallible conversion has an explicit identity fallback for invalid source data.
        assert_eq!(
            quat_to_wxyz(&quat_from_wxyz([0.0; 4])),
            [1.0, 0.0, 0.0, 0.0]
        );
        assert_eq!(
            quat_to_wxyz(&quat_from_wxyz([f64::NAN, 0.0, 0.0, 0.0])),
            [1.0, 0.0, 0.0, 0.0]
        );
    }

    #[test]
    fn math_quat_wxyz_semantics() {
        // A 180-degree rotation about +X is WXYZ = [0, 1, 0, 0].
        let q = quat_from_wxyz([0.0, 1.0, 0.0, 0.0]);
        // The component ordering must survive: i == 1, the rest zero.
        let wxyz = quat_to_wxyz(&q);
        approx(wxyz[0], 0.0);
        approx(wxyz[1], 1.0);
        approx(wxyz[2], 0.0);
        approx(wxyz[3], 0.0);
        // And it must actually rotate +Y -> -Y (catches a w/x swap).
        let rotated = q.transform_vector(&Vector3::new(0.0, 1.0, 0.0));
        approx(rotated.x, 0.0);
        approx(rotated.y, -1.0);
        approx(rotated.z, 0.0);
    }

    #[test]
    fn math_axis_angle_roundtrip() {
        let rotation = axis_angle_from([1.2, 0.0, 0.0, 1.0]);
        approx(rotation.angle, 1.2);
        let aa = axis_angle_to(&rotation);
        approx(aa[0], 1.2);
        approx(aa[1], 0.0);
        approx(aa[2], 0.0);
        approx(aa[3], 1.0);
    }

    #[test]
    fn math_axis_angle_normalizes_extreme_finite_axes() {
        let max = f64::MAX;
        let AxisAngle { angle, axis } = axis_angle_from([2.75, max, -max, 0.0]);
        approx(angle, 2.75);
        approx(axis.x, FRAC_1_SQRT_2);
        approx(axis.y, -FRAC_1_SQRT_2);
        approx(axis.z, 0.0);
        approx(axis.norm(), 1.0);

        let min_subnormal = f64::from_bits(1);
        let AxisAngle { angle, axis } =
            axis_angle_from([-3.5, min_subnormal, min_subnormal, -min_subnormal]);
        approx(angle, -3.5);
        approx(axis.x, 1.0 / 3.0_f64.sqrt());
        approx(axis.y, 1.0 / 3.0_f64.sqrt());
        approx(axis.z, -1.0 / 3.0_f64.sqrt());
        approx(axis.norm(), 1.0);
    }

    #[test]
    #[allow(
        clippy::float_cmp,
        reason = "zero components divided by an infinite norm are exactly zero"
    )]
    fn math_axis_angle_keeps_raw_invalid_axis_behavior() {
        let zero_axis = axis_angle_from([1.0, 0.0, 0.0, 0.0]).axis;
        assert!(
            zero_axis.iter().all(|component| component.is_nan()),
            "a zero axis must preserve non-finite component behavior"
        );

        let nonfinite_axis = axis_angle_from([1.0, f64::INFINITY, 0.0, 0.0]).axis;
        assert!(
            nonfinite_axis.x.is_nan(),
            "a non-finite input axis must keep its x component non-finite"
        );
        assert_eq!(nonfinite_axis.y, 0.0);
        assert_eq!(nonfinite_axis.z, 0.0);
    }

    #[test]
    fn math_mat4_rows_roundtrip() {
        let rows = [
            [1.0, 2.0, 3.0, 4.0],
            [5.0, 6.0, 7.0, 8.0],
            [9.0, 10.0, 11.0, 12.0],
            [13.0, 14.0, 15.0, 16.0],
        ];
        assert_eq!(mat4_to_rows(&mat4_from_rows(rows)), rows);
    }

    #[test]
    fn math_mat4_row_major_semantics() {
        let rows = [
            [1.0, 2.0, 3.0, 4.0],
            [5.0, 6.0, 7.0, 8.0],
            [9.0, 10.0, 11.0, 12.0],
            [13.0, 14.0, 15.0, 16.0],
        ];
        let m = mat4_from_rows(rows);
        // Element at (row 0, col 1) is 2.0; at (row 1, col 0) is 5.0.
        // If the transpose were wrong these would be swapped.
        approx(m[(0, 1)], 2.0);
        approx(m[(1, 0)], 5.0);
    }

    #[test]
    fn math_euler_xyz_roundtrip() {
        let e = [0.3, -0.4, 0.5];
        let back = euler_xyz_to(&euler_xyz_from(e));
        for i in 0..3 {
            approx(back[i], e[i]);
        }
    }

    /// Blender's `XYZ` mode rotates about X, then Y, then Z (extrinsic), i.e. `Rz * Ry * Rx`. A
    /// round trip cannot see the order, so pin it on vectors whose images differ per order.
    #[test]
    fn math_euler_xyz_applies_x_then_y_then_z() {
        use std::f64::consts::FRAC_PI_2;
        let rotate = |e: [f64; 3], v: [f64; 3]| euler_xyz_from(e) * Vector3::from(v);
        // X then Z: +Y goes to +Z, which Z keeps; Z first would send it to -X.
        let v = rotate([FRAC_PI_2, 0.0, FRAC_PI_2], [0.0, 1.0, 0.0]);
        for (got, want) in v.iter().zip([0.0, 0.0, 1.0]) {
            approx(*got, want);
        }
        // Y then Z: +X goes to -Z, which Z keeps; Z first would send it to +Y.
        let v = rotate([0.0, FRAC_PI_2, FRAC_PI_2], [1.0, 0.0, 0.0]);
        for (got, want) in v.iter().zip([0.0, 0.0, -1.0]) {
            approx(*got, want);
        }
        // X then Y: +Y goes to +Z, then Y sends +Z to +X; Y first would leave +Y for X to map to +Z.
        let v = rotate([FRAC_PI_2, FRAC_PI_2, 0.0], [0.0, 1.0, 0.0]);
        for (got, want) in v.iter().zip([1.0, 0.0, 0.0]) {
            approx(*got, want);
        }
    }

    #[cfg(feature = "glam")]
    mod glam_backend {
        use super::super::glam_conv;

        fn approx(a: f64, b: f64) {
            assert!((a - b).abs() < 1e-12, "expected {b}, got {a}");
        }

        #[test]
        #[allow(
            clippy::float_cmp,
            reason = "components are copied without arithmetic, so exact equality is the contract"
        )]
        fn glam_vec3_roundtrip() {
            let v = [1.5, -2.0, 3.25];
            assert_eq!(glam_conv::dvec3_to(glam_conv::dvec3_from(v)), v);
        }

        #[test]
        fn glam_quat_wxyz_semantics() {
            // 180deg about +X is WXYZ [0,1,0,0]; ordering must survive the XYZW store.
            let q = glam_conv::dquat_from_wxyz([0.0, 1.0, 0.0, 0.0]);
            let wxyz = glam_conv::dquat_to_wxyz(q);
            approx(wxyz[0], 0.0);
            approx(wxyz[1], 1.0);
            approx(wxyz[2], 0.0);
            approx(wxyz[3], 0.0);
        }

        #[test]
        fn glam_quat_normalization_matches_nalgebra_for_finite_nonzero_inputs() {
            for wxyz in [
                [2.0, -1.0, 3.0, 4.0],
                [0.25, 2.0, -0.5, 1.5],
                [f64::MAX, -f64::MAX, 0.0, 0.0],
            ] {
                let na = super::super::quat_from_wxyz(wxyz);
                let gl = glam_conv::dquat_from_wxyz(wxyz);
                let gl_wxyz = glam_conv::dquat_to_wxyz(gl);
                let na_wxyz = super::super::quat_to_wxyz(&na);
                for i in 0..4 {
                    approx(gl_wxyz[i], na_wxyz[i]);
                }
                assert!(gl.is_normalized(), "glam quaternion must be unit length");
            }
        }

        #[test]
        fn glam_quat_min_subnormal_all_components_matches_nalgebra() {
            let wxyz = [f64::from_bits(1); 4];
            let na = super::super::quat_from_wxyz(wxyz);
            let gl = glam_conv::dquat_from_wxyz(wxyz);
            let gl_wxyz = glam_conv::dquat_to_wxyz(gl);
            let na_wxyz = super::super::quat_to_wxyz(&na);
            for i in 0..4 {
                approx(gl_wxyz[i], na_wxyz[i]);
                approx(na_wxyz[i], 0.5);
            }
            assert!(gl.is_normalized(), "glam quaternion must be unit length");
        }

        #[test]
        fn glam_quat_invalid_inputs_use_identity_policy() {
            assert_eq!(glam_conv::dquat_from_wxyz([0.0; 4]), glam::DQuat::IDENTITY);
            assert_eq!(
                glam_conv::dquat_from_wxyz([f64::NAN, 0.0, 0.0, 0.0]),
                glam::DQuat::IDENTITY
            );
            assert_eq!(
                glam_conv::dquat_from_wxyz([f64::INFINITY, 0.0, 0.0, 0.0]),
                glam::DQuat::IDENTITY
            );
        }

        #[test]
        fn glam_mat4_row_major_semantics() {
            let rows = [
                [1.0, 2.0, 3.0, 4.0],
                [5.0, 6.0, 7.0, 8.0],
                [9.0, 10.0, 11.0, 12.0],
                [13.0, 14.0, 15.0, 16.0],
            ];
            assert_eq!(
                glam_conv::dmat4_to_rows(glam_conv::dmat4_from_rows(rows)),
                rows
            );
        }

        #[test]
        fn glam_matches_nalgebra() {
            // Same inputs must produce equal element layouts across both backends.
            let rows = [
                [1.0, 2.0, 3.0, 4.0],
                [5.0, 6.0, 7.0, 8.0],
                [9.0, 10.0, 11.0, 12.0],
                [13.0, 14.0, 15.0, 16.0],
            ];
            let na = super::super::mat4_from_rows(rows);
            let gl = glam_conv::dmat4_from_rows(rows);
            for r in 0..4 {
                for c in 0..4 {
                    approx(na[(r, c)], gl.col(c)[r]);
                }
            }
            let wxyz = [0.5, 0.5, 0.5, 0.5];
            let na_q = super::super::quat_from_wxyz(wxyz);
            let gl_q = glam_conv::dquat_from_wxyz(wxyz);
            approx(na_q.w, gl_q.w);
            approx(na_q.i, gl_q.x);
            approx(na_q.j, gl_q.y);
            approx(na_q.k, gl_q.z);
        }
    }
}
