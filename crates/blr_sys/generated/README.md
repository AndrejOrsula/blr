# Generated bindings

`blr.rs` is generator output; edit its inputs, never the binding itself. `build.rs` stages it in
`OUT_DIR` only when the `python` feature is enabled. [provenance.json](provenance.json) is the
canonical identity: Blender/schema/provider, generator repository and revision, PyO3, flags,
IR envelope version and output hash/bytes/counts. Generation and drift reject malformed, stale,
redirected or mismatched provenance.

## Surface and ownership

In a source checkout, `../tools/build_schema_ir.py` reads the full `../schema/rna_5_3.json`
dump and emits a versioned generic
`SchemaIr` envelope (`{"schema_version": 1, "schema": {...}}`) for the pinned `pyo3_bindgen` CLI.
The manually audited `USED_TYPES` set plus ancestors retains the surface used by the hand layer
and tests. Missing entries fail, except for explicitly reviewed entries in the currently empty
absence allowlist; only synthetic test inputs may use `--allow-absent-used-types`.

The provider validates all non-null `fixed_type`, `collection_srna` and `nested` identities before
reduction. References to declared but omitted types lower to `PyAny`/`Any` or `list[Any]`.
It retains `bpy.data` and `bpy.context`, class properties/methods and enums; operators are dynamic
hand-layer calls. Nullable pointers use `Option<T>` unless marked `is_never_none`. Enum lowering
uses the pinned ASCII naming mirror; unsupported non-ASCII identifiers fail closed and `self`
becomes `VSelf`. Add newly required classes to `USED_TYPES`, then regenerate and verify all targets.

### Blender 5.3.0 API changes

Compared with the previous 5.2.2 schema, the generated surface renames
`Brush::use_inverse_smooth_pressure` to `use_smooth_pressure`; changes `Node::internal_links` from
`PyCollection<NodeLink>` to `Vec<Bound<PyAny>>`; replaces the `p_size_written` parameter of
`Window::asset_library_status_ping_asset_file_progress` with `p_size_written_high` and
`p_size_written_low`; and adds `p_auto_keymap` to `Window::popover_begin__internal`. These changes
come from Blender's RNA metadata. The checked-in `blr` hand layer does not call these members.

[INDEX.md](INDEX.md) is derived navigation, checked by `tests/generated_index.rs`. Refresh it
through its generator after changing binding bytes:

```bash
env BLR_REGEN_INDEX=1 cargo test --locked -p blr_sys --test generated_index
```

## Regeneration

From the repository root, use a clean scratch clone at the exact revision in `provenance.json`.
The checkout must contain a tracked root `Cargo.toml` and a lockfile resolving the recorded PyO3
version. A dirty/ahead sibling is rejected; tooling never repairs it. The default lookup is the
sibling `../pyo3_bindgen/Cargo.toml`. Despite its legacy name, `PYO3_BINDGEN_MANIFEST_DIR` takes a
**Cargo.toml path**, not a directory.

Set that variable to the clean pinned manifest, then run:

```bash
cargo run --locked -p blr_sys --example generate
cargo run --locked -p blr_sys --example generate -- --check
env BLR_CHECK_GENERATED=1 cargo test --locked -p blr_sys --test generated_drift -- --test-threads=1
```

The generator accepts no arguments for regeneration, or exactly one `--check` argument for a
freshness check. `--help`/`-h` prints usage. Unknown, duplicate, and extra arguments fail before
temporary output or generator work begins.

`PYO3_PYTHON` selects the interpreter (host fallback: `python3`). The child receives
`PYO3_BINDGEN_PYO3_VERSION` from provenance, not ambient settings, and builds with `--locked` in a
private temporary target. `PYO3_BINDGEN_BIN` bypasses checkout verification only with the explicit
`PYO3_BINDGEN_BIN_UNPINNED_OK=1` acknowledgment; it is not pinned release evidence.

Changed input/output bytes require matching provenance hashes, counts and sizes in the same change. Review every emitted diff; run all-target compilation, host tests, enforced drift and the isolated Blender suite for emission changes. Ordinary host tests alone can skip regeneration.

## Output durability

The generator emits into an exclusive temporary directory before publishing `blr.rs` through a
same-directory staged file, file fsync, atomic replacement and directory fsync. `--check` compares
without replacement. Direct provider/dumper output uses the same durable-publication pattern;
`--reserved-output` instead writes the caller's exclusive 0600 IR reservation and preserves its
checked device/inode. Temporary IR/report files are removed when the caller exits.

JSON publication requires `O_NOFOLLOW`, `O_DIRECTORY` and directory fsync; unsupported platforms
fail closed. A process terminated during serialization can leave a staging file while preserving
the old destination. A post-replacement directory-sync error can leave new bytes installed without
proving durability. Same-UID interference after checks is outside the trust boundary.

`../schema/schema_ir.json` and `blr.report.json` are ignored legacy scratch, never evidence.
Remove scratch after inspection. The source checkout contains schema re-dump instructions in
`crates/blr_sys/tools/README.md`.
