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
//!   is performed explicitly here — see [`quat_from_wxyz`] / [`quat_to_wxyz`].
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
//! `glam` feature in [`glam_conv`].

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

/// Blender `[w, x, y, z]` -> unit quaternion (normalizing).
#[must_use]
pub fn quat_from_wxyz(wxyz: [f64; 4]) -> UnitQuaternion<f64> {
    let [w, x, y, z] = wxyz;
    UnitQuaternion::from_quaternion(Quaternion::new(w, x, y, z))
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
/// This is a raw layout conversion and does not validate its input: a zero or non-finite axis
/// normalizes to `NaN` components, exactly as `Unit::new_normalize` defines. The safe hand-layer
/// path ([`crate::PoseBoneExt`]) rejects those inputs before conversion; validate yourself when
/// calling this directly with values that did not come from Blender.
#[must_use]
pub fn axis_angle_from(aa: [f64; 4]) -> (f64, Unit<Vector3<f64>>) {
    let [angle, x, y, z] = aa;
    (angle, Unit::new_normalize(Vector3::new(x, y, z)))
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

    /// Blender `[w, x, y, z]` -> `DQuat` (glam stores XYZW).
    #[must_use]
    pub fn dquat_from_wxyz(wxyz: [f64; 4]) -> DQuat {
        let [w, x, y, z] = wxyz;
        DQuat::from_xyzw(x, y, z, w)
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
    fn math_vec3_roundtrip() {
        let v = [1.5, -2.0, 3.25];
        assert_eq!(vec3_to(&vec3_from(v)), v);
    }

    #[test]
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
