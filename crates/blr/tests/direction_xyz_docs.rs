//! The `DirectionXYZ` type documentation must not present a bare `DirectionXYZ` as
//! the value of the C++ IO operators' `forward_axis`/`up_axis` fields. Those fields take
//! `AxisEnum`, which emits `NEGATIVE_X`, while a bare `DirectionXYZ` displays as `-X`.

use blr::{AxisEnum, DirectionXYZ};

const SOURCE: &str = include_str!("../src/enums/direction_xyz.rs");

/// Returns the outer doc comment directly above `item`, one line per entry.
fn doc_above(item: &str) -> Vec<&'static str> {
    let lines = SOURCE.lines().collect::<Vec<_>>();
    let index = lines
        .iter()
        .position(|line| line.starts_with(item))
        .unwrap_or_else(|| panic!("`{item}` is declared in direction_xyz.rs"));
    let mut doc = lines[..index]
        .iter()
        .rev()
        .skip_while(|line| line.starts_with("#["))
        .map_while(|line| line.strip_prefix("///"))
        .map(str::trim)
        .collect::<Vec<_>>();
    doc.reverse();
    doc
}

#[test]
fn direction_xyz_docs_distinguish_cpp_io_axis_enum() {
    let doc = doc_above("pub enum DirectionXYZ").join(" ");
    assert!(
        doc.contains("[`AxisEnum`]") && doc.contains("`NEGATIVE_X`"),
        "the DirectionXYZ type doc must point the C++ IO forward_axis/up_axis fields at AxisEnum: {doc}"
    );
    let summary = doc.split(". ").next().unwrap_or_default();
    assert!(
        !summary.contains("forward_axis") && !summary.contains("up_axis"),
        "the DirectionXYZ summary must not offer the bare type for forward_axis/up_axis: {summary}"
    );

    let axis_doc = doc_above("pub struct AxisEnum").join(" ");
    assert!(
        axis_doc.contains("`forward_axis`/`up_axis`") && axis_doc.contains("`NEGATIVE_X`"),
        "the AxisEnum doc names the fields it serves: {axis_doc}"
    );

    // The documented spellings are the ones the types emit.
    assert_eq!(
        DirectionXYZ::NegX.to_string(),
        "-X",
        "DirectionXYZ display keeps the legacy spelling"
    );
    assert_eq!(
        AxisEnum(DirectionXYZ::NegX).0.as_axis_enum(),
        "NEGATIVE_X",
        "wrapped axis enum uses the C++ IO spelling"
    );
}
