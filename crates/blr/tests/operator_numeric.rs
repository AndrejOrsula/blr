//! Typed operator arguments keep the stored integer width and floating-point precision of each
//! numeric value.

use blr::domain::{OperatorArguments, OperatorValue};

#[test]
fn typed_numeric_arguments_preserve_stored_width_and_precision() {
    let fractional = 1.000_000_000_000_000_2_f64;
    let arguments = OperatorArguments::new()
        .with("signed_min", i64::MIN)
        .with("signed_precision", 9_007_199_254_740_993_i64)
        .with("unsigned_max", u64::MAX)
        .with("fractional", fractional);

    assert_eq!(
        arguments.get("signed_min"),
        Some(&OperatorValue::Signed(i64::MIN))
    );
    assert_eq!(
        arguments.get("signed_precision"),
        Some(&OperatorValue::Signed(9_007_199_254_740_993_i64))
    );
    assert_eq!(
        arguments.get("unsigned_max"),
        Some(&OperatorValue::Unsigned(u64::MAX))
    );
    assert_eq!(
        arguments.get("fractional"),
        Some(&OperatorValue::Float(fractional))
    );
    let OperatorValue::Float(actual_fractional) = arguments
        .get("fractional")
        .expect("fractional argument is present")
    else {
        panic!("f64 argument must remain a float");
    };
    assert_eq!(actual_fractional.to_bits(), fractional.to_bits());
}
