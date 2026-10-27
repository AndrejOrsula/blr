use super::KeyframeTransformOutcome;

#[test]
fn keyframe_transform_outcome_preserves_false_channels() {
    let outcome = KeyframeTransformOutcome {
        location: true,
        rotation_euler: false,
        scale: true,
    };
    assert!(!outcome.all_inserted());
    assert!(outcome.location);
    assert!(!outcome.rotation_euler);
    assert!(outcome.scale);
}
