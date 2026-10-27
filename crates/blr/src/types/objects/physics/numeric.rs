//! Pure checks for numbers passed to Blender RNA's float and integer properties.
use crate::error::BlError;
use crate::result::Result;

#[expect(
    clippy::cast_possible_truncation,
    reason = "the f32 cast is the range probe: values beyond f32 become infinite and are rejected"
)]
pub(super) fn validate_f32(field: &str, value: f64) -> Result<()> {
    if !value.is_finite() || !(value as f32).is_finite() {
        return Err(BlError::ValueError(format!(
            "{field} must be finite and representable as a Blender float"
        )));
    }
    Ok(())
}

pub(super) fn validate_i32(field: &str, value: i64) -> Result<()> {
    i32::try_from(value).map_err(|_| {
        BlError::ValueError(format!(
            "{field} must fit Blender's signed 32-bit integer range"
        ))
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blender_float_validation_rejects_nonfinite_and_overflow() {
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, f64::MAX] {
            assert!(validate_f32("value", value).is_err(), "accepted {value}");
        }
        for value in [0.0, -3.5, f64::from(f32::MAX), f64::MIN_POSITIVE] {
            assert!(validate_f32("value", value).is_ok(), "rejected {value}");
        }
    }

    #[test]
    fn blender_integer_validation_accepts_i32_boundaries_only() {
        for value in [i64::from(i32::MIN), 0, i64::from(i32::MAX)] {
            assert!(validate_i32("value", value).is_ok(), "rejected {value}");
        }
        for value in [
            i64::from(i32::MIN) - 1,
            i64::from(i32::MAX) + 1,
            i64::MIN,
            i64::MAX,
        ] {
            assert!(validate_i32("value", value).is_err(), "accepted {value}");
        }
    }
}
