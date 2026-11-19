use super::KeyframeTransformOutcome;

#[test]
fn keyframe_transform_outcome_preserves_false_channels() {
    let outcome = KeyframeTransformOutcome {
        location: true,
        rotation_euler: false,
        scale: true,
    };
    assert!(
        !outcome.all_inserted(),
        "mixed keyframe channels are not all inserted"
    );
    assert!(outcome.location, "location channel remains inserted");
    assert!(
        !outcome.rotation_euler,
        "rotation channel remains not inserted"
    );
    assert!(outcome.scale, "scale channel remains inserted");
}
