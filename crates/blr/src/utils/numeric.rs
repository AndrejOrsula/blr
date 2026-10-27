//! Numeric representations shared by Blender-backed API preflight.

/// Returns whether a finite Rust `f64` lies within the closed Blender-float magnitude range.
///
/// This policy rejects values just outside `[-f32::MAX, f32::MAX]`, even when conversion would
/// round them to a finite `f32` value.
#[must_use]
pub(crate) fn is_finite_blender_float(value: f64) -> bool {
    value.is_finite() && value.abs() <= f64::from(f32::MAX)
}

#[cfg(test)]
mod tests {
    use super::is_finite_blender_float;

    #[test]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the test narrows to f32 to prove these boundary values still round to finite"
    )]
    fn blender_float_policy_uses_closed_magnitude_boundaries() {
        let max = f64::from(f32::MAX);
        let just_above_max = max.next_up();
        let just_below_negative_max = (-max).next_down();

        assert!(is_finite_blender_float(max));
        assert!(is_finite_blender_float(-max));
        assert!(!is_finite_blender_float(just_above_max));
        assert!(!is_finite_blender_float(just_below_negative_max));
        assert!(just_above_max.is_finite() && (just_above_max as f32).is_finite());
        assert!(
            just_below_negative_max.is_finite() && (just_below_negative_max as f32).is_finite()
        );

        assert!(is_finite_blender_float(0.0));
        assert!(is_finite_blender_float(f64::from_bits(1)));
        assert!(!is_finite_blender_float(f64::NAN));
        assert!(!is_finite_blender_float(f64::INFINITY));
        assert!(!is_finite_blender_float(f64::NEG_INFINITY));
    }
}
