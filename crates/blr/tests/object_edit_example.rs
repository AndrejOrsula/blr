//! Runs the `object_edit` example end to end in live Blender.

#[expect(
    dead_code,
    reason = "this target uses only part of the included example, never its `main`"
)]
#[path = "../examples/object_edit.rs"]
mod object_edit;

#[test]
#[ignore = "requires live Blender 5.3.0; run in the native test image"]
fn live_object_edit_example_end_to_end() {
    object_edit::run().expect("object_edit example completes its checked edit workflow");
}
