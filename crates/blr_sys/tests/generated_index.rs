//! Drift-checked compact navigation index for the generated binding (TOOL-01).
//!
//! `generated/blr.rs` is a single 6.5 MB file; editors and code indexers struggle to
//! navigate it. `generated/INDEX.md` is a small committed map — every public
//! struct/enum/trait with its module path and line anchor — derived deterministically
//! from the committed artifact bytes (never from a live generator or Python).
//!
//! Drift story: this unconditional host test recomputes the index from
//! `generated/blr.rs` on every run and fails when the committed `INDEX.md` does not
//! match byte-for-byte, so the index cannot rot silently behind a regeneration.
//! Refresh after regenerating the binding:
//!
//! ```bash
//! BLR_REGEN_INDEX=1 cargo test --locked -p blr_sys --test generated_index
//! ```
//!
//! The index is derived navigation metadata only; `blr.rs` and `provenance.json`
//! remain the sole authorities (see `generated/README.md`).

use std::env;
use std::fs;
use std::path::Path;

/// Leading-space indentation width of a line.
fn indent_of(line: &str) -> usize {
    line.bytes().take_while(|byte| *byte == b' ').count()
}

/// Leading Rust identifier of `rest` (the token before any `<`, `:`, `(`, or `{`).
fn ident_prefix(rest: &str) -> &str {
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(rest.len());
    &rest[..end]
}

/// Renders the index markdown from the committed `blr.rs` source text.
fn render_index(source: &str) -> String {
    use std::fmt::Write as _;
    // Module nesting is tracked by indentation: the generated artifact is
    // consistently machine-formatted with 4-space levels, so a declaration at an
    // indent less than or equal to a module's own indent closes that module.
    let mut stack: Vec<(usize, &str)> = Vec::new();
    let mut rows = String::new();
    let (mut structs, mut enums, mut traits) = (0usize, 0usize, 0usize);
    for (index, line) in source.lines().enumerate() {
        let indent = indent_of(line);
        let trimmed = line.trim_start();
        if !trimmed.starts_with("pub ") {
            continue;
        }
        while stack.last().is_some_and(|(depth, _)| *depth >= indent) {
            stack.pop();
        }
        if let Some(rest) = trimmed.strip_prefix("pub mod ") {
            let name = ident_prefix(rest);
            if !name.is_empty() && rest[name.len()..].trim() == "{" {
                stack.push((indent, name));
            }
            continue;
        }
        for (kind, counter) in [
            ("struct", &mut structs),
            ("enum", &mut enums),
            ("trait", &mut traits),
        ] {
            let Some(rest) = trimmed.strip_prefix(&format!("pub {kind} ")) else {
                continue;
            };
            let name = ident_prefix(rest);
            if name.is_empty() {
                continue;
            }
            *counter += 1;
            let mut path = String::new();
            for (_, module) in &stack {
                path.push_str(module);
                path.push_str("::");
            }
            writeln!(rows, "| {} | {kind} | `{path}{name}` |", index + 1)
                .expect("formatting into a String cannot fail");
            break;
        }
    }
    format!(
        "# Generated binding index\n\n\
         <!-- AUTO-GENERATED from `blr.rs` by `tests/generated_index.rs`; do not edit.\n     \
         Refresh: BLR_REGEN_INDEX=1 cargo test --locked -p blr_sys --test generated_index -->\n\n\
         Line anchors into [`blr.rs`](blr.rs) for every generated public item \
         ({structs} structs, {enums} enums, {traits} traits). Drift-checked against \
         the committed artifact by `tests/generated_index.rs`.\n\n\
         | Line | Kind | Item |\n|---|---|---|\n{rows}"
    )
}

#[test]
fn generated_index_matches_committed_artifact() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source_path = root.join("generated/blr.rs");
    let source = fs::read_to_string(&source_path)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", source_path.display()));
    let expected = render_index(&source);

    // Sanity anchors: the reduced surface always exposes the collection helper at the
    // top level and the class/enum/trait surface under `bpy::types`.
    assert!(
        expected.contains("`PyCollection`"),
        "index misses the top-level PyCollection row — parser drift?"
    );
    assert!(
        expected.contains("`bpy::types::"),
        "index misses bpy::types rows — module tracking drift?"
    );

    let index_path = root.join("generated/INDEX.md");
    if env::var("BLR_REGEN_INDEX").as_deref() == Ok("1") {
        fs::write(&index_path, &expected)
            .unwrap_or_else(|error| panic!("failed to write {}: {error}", index_path.display()));
        println!("regenerated {}", index_path.display());
    }
    let committed = fs::read_to_string(&index_path).unwrap_or_else(|error| {
        panic!(
            "failed to read {}: {error}\ngenerate it with: BLR_REGEN_INDEX=1 cargo test --locked -p \
             blr_sys --test generated_index",
            index_path.display()
        )
    });
    assert!(
        committed == expected,
        "generated/INDEX.md is stale relative to generated/blr.rs — refresh it with: \
         BLR_REGEN_INDEX=1 cargo test --locked -p blr_sys --test generated_index"
    );
}
