//! f64 conversions for `glam` types, available with the `glam` feature.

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
    if let Some([w, x, y, z]) = super::conversions::normalized_quaternion(wxyz) {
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
