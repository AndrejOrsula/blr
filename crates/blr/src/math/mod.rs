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

use nalgebra::{Matrix4, Quaternion, Rotation3, Unit, UnitQuaternion, Vector3, Vector4};

// ---------------------------------------------------------------------------------------------
// Vectors
// ---------------------------------------------------------------------------------------------

/// `[x, y, z]` -> `Vector3`.
#[must_use]
pub fn vec3_from(v: [f64; 3]) -> Vector3<f64> {
    Vector3::from(v)
}

/// `Vector3` -> `[x, y, z]`.
#[must_use]
pub fn vec3_to(v: &Vector3<f64>) -> [f64; 3] {
    [v.x, v.y, v.z]
}

// ---------------------------------------------------------------------------------------------
// Quaternions (Blender WXYZ)
// ---------------------------------------------------------------------------------------------

fn normalized_quaternion(wxyz: [f64; 4]) -> Option<[f64; 4]> {
    if wxyz.iter().any(|component| !component.is_finite()) {
        return None;
    }

    // Scale before measuring the length so finite values do not overflow their squared norm (or
    // underflow it to zero) merely because the source uses a large or tiny unit system.
    let scale = wxyz
        .iter()
        .map(|component| component.abs())
        .fold(0.0_f64, f64::max);
    if scale == 0.0 {
        return None;
    }
    let scaled = wxyz.map(|component| component / scale);
    let length = scaled[0].hypot(scaled[1]).hypot(scaled[2]).hypot(scaled[3]);
    if !length.is_finite() || length == 0.0 {
        return None;
    }
    Some(scaled.map(|component| component / length))
}

/// Blender `[w, x, y, z]` -> unit quaternion (normalizing).
///
/// Finite, non-zero inputs are normalized. Zero or non-finite input returns the identity because
/// this compatibility-preserving, infallible conversion cannot report invalid source data.
#[must_use]
pub fn quat_from_wxyz(wxyz: [f64; 4]) -> UnitQuaternion<f64> {
    if let Some([w, x, y, z]) = normalized_quaternion(wxyz) {
        UnitQuaternion::from_quaternion(Quaternion::new(w, x, y, z))
    } else {
        UnitQuaternion::identity()
    }
}

/// Unit quaternion -> Blender `[w, x, y, z]`.
#[must_use]
pub fn quat_to_wxyz(q: &UnitQuaternion<f64>) -> [f64; 4] {
    let q = q.quaternion();
    [q.w, q.i, q.j, q.k]
}

// ---------------------------------------------------------------------------------------------
// Axis-angle (Blender [angle, x, y, z])
// ---------------------------------------------------------------------------------------------

/// Blender `[angle, x, y, z]` -> `(angle, normalized axis)`.
///
/// This is a raw layout conversion and does not validate its input. Finite, nonzero axes are
/// normalized after scaling by their maximum absolute component, avoiding overflow and underflow
/// across the `f64` range. A zero or non-finite axis retains the raw behavior of
/// [`Unit::new_normalize`]. The safe hand-layer path
/// ([`crate::PoseBoneExt`]) rejects those inputs before conversion; validate yourself when calling
/// this directly with values that did not come from Blender.
#[must_use]
pub fn axis_angle_from(aa: [f64; 4]) -> (f64, Unit<Vector3<f64>>) {
    let [angle, x, y, z] = aa;
    let axis = Vector3::new(x, y, z);
    let scale = axis
        .iter()
        .map(|component| component.abs())
        .fold(0.0, f64::max);
    let normalized = if scale.is_finite() && scale > 0.0 {
        Unit::new_normalize(axis / scale)
    } else {
        Unit::new_normalize(axis)
    };
    (angle, normalized)
}

/// `(angle, axis)` -> Blender `[angle, x, y, z]`.
#[must_use]
pub fn axis_angle_to(angle: f64, axis: &Unit<Vector3<f64>>) -> [f64; 4] {
    let a = axis.as_ref();
    [angle, a.x, a.y, a.z]
}

// ---------------------------------------------------------------------------------------------
// Euler (XYZ)
// ---------------------------------------------------------------------------------------------

/// Blender `XYZ` euler `[x, y, z]` -> rotation.
#[must_use]
pub fn euler_xyz_from(e: [f64; 3]) -> Rotation3<f64> {
    Rotation3::from_euler_angles(e[0], e[1], e[2])
}

/// Rotation -> `XYZ` euler `[x, y, z]`.
#[must_use]
pub fn euler_xyz_to(r: &Rotation3<f64>) -> [f64; 3] {
    let (x, y, z) = r.euler_angles();
    [x, y, z]
}

// ---------------------------------------------------------------------------------------------
// Matrices (RNA row-major <-> nalgebra column-major)
// ---------------------------------------------------------------------------------------------

/// Row-major `[[f64; 4]; 4]` (RNA layout) -> column-major `Matrix4`.
#[must_use]
pub fn mat4_from_rows(rows: [[f64; 4]; 4]) -> Matrix4<f64> {
    Matrix4::from_row_iterator(rows.into_iter().flatten())
}

/// `Matrix4` -> row-major `[[f64; 4]; 4]` (RNA layout).
#[must_use]
pub fn mat4_to_rows(m: &Matrix4<f64>) -> [[f64; 4]; 4] {
    let mut out = [[0.0_f64; 4]; 4];
    for (r, row) in out.iter_mut().enumerate() {
        for (c, cell) in row.iter_mut().enumerate() {
            *cell = m[(r, c)];
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Colors
// ---------------------------------------------------------------------------------------------

/// `[r, g, b]` -> `Vector3`.
#[must_use]
pub fn rgb_to_vec3(rgb: [f64; 3]) -> Vector3<f64> {
    Vector3::from(rgb)
}

/// `[r, g, b, a]` -> `Vector4`.
#[must_use]
pub fn rgba_to_vec4(rgba: [f64; 4]) -> Vector4<f64> {
    Vector4::from(rgba)
}

// ---------------------------------------------------------------------------------------------
// glam backend (optional)
// ---------------------------------------------------------------------------------------------

/// `glam` (f64) conversions, gated behind the `glam` feature.
#[cfg(feature = "glam")]
#[cfg_attr(docsrs, doc(cfg(feature = "glam")))]
pub mod glam_conv {
    use glam::{DMat4, DQuat, DVec3, DVec4};

    /// `[x, y, z]` -> `DVec3`.
    #[must_use]
    pub fn dvec3_from(v: [f64; 3]) -> DVec3 {
        DVec3::from_array(v)
    }

    /// `DVec3` -> `[x, y, z]`.
    #[must_use]
    pub fn dvec3_to(v: DVec3) -> [f64; 3] {
        v.to_array()
    }

    /// Blender `[w, x, y, z]` -> normalized `DQuat` (glam stores XYZW).
    ///
    /// Finite, non-zero inputs are normalized to match [`crate::math::quat_from_wxyz`]. Zero or
    /// non-finite input returns [`DQuat::IDENTITY`]; the infallible compatibility API has no error
    /// channel for invalid source data.
    #[must_use]
    pub fn dquat_from_wxyz(wxyz: [f64; 4]) -> DQuat {
        if let Some([w, x, y, z]) = super::normalized_quaternion(wxyz) {
            DQuat::from_xyzw(x, y, z, w).normalize()
        } else {
            DQuat::IDENTITY
        }
    }

    /// `DQuat` -> Blender `[w, x, y, z]`.
    #[must_use]
    pub fn dquat_to_wxyz(q: DQuat) -> [f64; 4] {
        [q.w, q.x, q.y, q.z]
    }

    /// Row-major `[[f64; 4]; 4]` (RNA layout) -> column-major `DMat4`.
    #[must_use]
    pub fn dmat4_from_rows(rows: [[f64; 4]; 4]) -> DMat4 {
        DMat4::from_cols(
            DVec4::new(rows[0][0], rows[1][0], rows[2][0], rows[3][0]),
            DVec4::new(rows[0][1], rows[1][1], rows[2][1], rows[3][1]),
            DVec4::new(rows[0][2], rows[1][2], rows[2][2], rows[3][2]),
            DVec4::new(rows[0][3], rows[1][3], rows[2][3], rows[3][3]),
        )
    }

    /// `DMat4` -> row-major `[[f64; 4]; 4]` (RNA layout).
    #[must_use]
    pub fn dmat4_to_rows(m: DMat4) -> [[f64; 4]; 4] {
        let mut out = [[0.0_f64; 4]; 4];
        for (r, row) in out.iter_mut().enumerate() {
            let v = m.row(r);
            *row = [v.x, v.y, v.z, v.w];
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-12, "expected {b}, got {a}");
    }

    #[test]
    #[expect(
        clippy::float_cmp,
        reason = "components are copied without arithmetic, so exact equality is the contract"
    )]
    fn math_vec3_roundtrip() {
        let v = [1.5, -2.0, 3.25];
        assert_eq!(vec3_to(&vec3_from(v)), v);
    }

    #[test]
    #[expect(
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
        let (angle, axis) = axis_angle_from([1.2, 0.0, 0.0, 1.0]);
        approx(angle, 1.2);
        let aa = axis_angle_to(angle, &axis);
        approx(aa[0], 1.2);
        approx(aa[1], 0.0);
        approx(aa[2], 0.0);
        approx(aa[3], 1.0);
    }

    #[test]
    fn math_axis_angle_normalizes_extreme_finite_axes() {
        let max = f64::MAX;
        let (angle, axis) = axis_angle_from([2.75, max, -max, 0.0]);
        approx(angle, 2.75);
        approx(axis.x, std::f64::consts::FRAC_1_SQRT_2);
        approx(axis.y, -std::f64::consts::FRAC_1_SQRT_2);
        approx(axis.z, 0.0);
        approx(axis.norm(), 1.0);

        let min_subnormal = f64::from_bits(1);
        let (angle, axis) = axis_angle_from([-3.5, min_subnormal, min_subnormal, -min_subnormal]);
        approx(angle, -3.5);
        approx(axis.x, 1.0 / 3.0_f64.sqrt());
        approx(axis.y, 1.0 / 3.0_f64.sqrt());
        approx(axis.z, -1.0 / 3.0_f64.sqrt());
        approx(axis.norm(), 1.0);
    }

    #[test]
    #[expect(
        clippy::float_cmp,
        reason = "zero components divided by an infinite norm are exactly zero"
    )]
    fn math_axis_angle_keeps_raw_invalid_axis_behavior() {
        let (_, zero_axis) = axis_angle_from([1.0, 0.0, 0.0, 0.0]);
        assert!(zero_axis.iter().all(|component| component.is_nan()));

        let (_, nonfinite_axis) = axis_angle_from([1.0, f64::INFINITY, 0.0, 0.0]);
        assert!(nonfinite_axis.x.is_nan());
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

    #[cfg(feature = "glam")]
    mod glam_backend {
        use super::super::glam_conv::*;

        fn approx(a: f64, b: f64) {
            assert!((a - b).abs() < 1e-12, "expected {b}, got {a}");
        }

        #[test]
        #[expect(
            clippy::float_cmp,
            reason = "components are copied without arithmetic, so exact equality is the contract"
        )]
        fn glam_vec3_roundtrip() {
            let v = [1.5, -2.0, 3.25];
            assert_eq!(dvec3_to(dvec3_from(v)), v);
        }

        #[test]
        fn glam_quat_wxyz_semantics() {
            // 180deg about +X is WXYZ [0,1,0,0]; ordering must survive the XYZW store.
            let q = dquat_from_wxyz([0.0, 1.0, 0.0, 0.0]);
            let wxyz = dquat_to_wxyz(q);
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
                let gl = dquat_from_wxyz(wxyz);
                let gl_wxyz = dquat_to_wxyz(gl);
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
            let gl = dquat_from_wxyz(wxyz);
            let gl_wxyz = dquat_to_wxyz(gl);
            let na_wxyz = super::super::quat_to_wxyz(&na);
            for i in 0..4 {
                approx(gl_wxyz[i], na_wxyz[i]);
                approx(na_wxyz[i], 0.5);
            }
            assert!(gl.is_normalized(), "glam quaternion must be unit length");
        }

        #[test]
        fn glam_quat_invalid_inputs_use_identity_policy() {
            assert_eq!(dquat_from_wxyz([0.0; 4]), glam::DQuat::IDENTITY);
            assert_eq!(
                dquat_from_wxyz([f64::NAN, 0.0, 0.0, 0.0]),
                glam::DQuat::IDENTITY
            );
            assert_eq!(
                dquat_from_wxyz([f64::INFINITY, 0.0, 0.0, 0.0]),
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
            assert_eq!(dmat4_to_rows(dmat4_from_rows(rows)), rows);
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
            let gl = dmat4_from_rows(rows);
            for r in 0..4 {
                for c in 0..4 {
                    approx(na[(r, c)], gl.col(c)[r]);
                }
            }
            let wxyz = [0.5, 0.5, 0.5, 0.5];
            let na_q = super::super::quat_from_wxyz(wxyz);
            let gl_q = dquat_from_wxyz(wxyz);
            approx(na_q.w, gl_q.w);
            approx(na_q.i, gl_q.x);
            approx(na_q.j, gl_q.y);
            approx(na_q.k, gl_q.z);
        }
    }
}
