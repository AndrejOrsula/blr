//! `nalgebra` conversions for Blender's raw array layouts.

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

pub(super) fn normalized_quaternion(wxyz: [f64; 4]) -> Option<[f64; 4]> {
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

/// A rotation of `angle` radians about a unit `axis`, in Blender's axis-angle convention.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AxisAngle {
    /// Rotation angle in radians.
    pub angle: f64,
    /// Rotation axis.
    pub axis: Unit<Vector3<f64>>,
}

/// Blender `[angle, x, y, z]` -> [`AxisAngle`] with a normalized axis.
///
/// This is a raw layout conversion and does not validate its input. Finite, nonzero axes are
/// normalized after scaling by their maximum absolute component, avoiding overflow and underflow
/// across the `f64` range. A zero or non-finite axis retains the raw behavior of
/// [`Unit::new_normalize`]. The safe hand-layer path
/// ([`crate::PoseBoneExt`]) rejects those inputs before conversion; validate yourself when calling
/// this directly with values that did not come from Blender.
#[must_use]
pub fn axis_angle_from(axis_angle: [f64; 4]) -> AxisAngle {
    let [angle, x, y, z] = axis_angle;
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
    AxisAngle {
        angle,
        axis: normalized,
    }
}

/// [`AxisAngle`] -> Blender `[angle, x, y, z]`.
#[must_use]
pub fn axis_angle_to(axis_angle: &AxisAngle) -> [f64; 4] {
    let axis = axis_angle.axis.as_ref();
    [axis_angle.angle, axis.x, axis.y, axis.z]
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
