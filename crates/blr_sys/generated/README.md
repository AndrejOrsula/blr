# Generated bindings

Edit generator inputs to regenerate `blr.rs`; `build.rs` stages it in `OUT_DIR` with `python`.
[provenance.json](provenance.json) records Blender, schema/provider, generator revision, PyO3, flags, IR version, and output
hashes/counts. Generation and freshness checks reject malformed, stale, or mismatched provenance.

## Surface and ownership

The full RNA dump (`crates/blr_sys/schema/rna_5_3.json`, checkout-only) feeds `crates/blr_sys/tools/build_schema_ir.py` (checkout-only), which reduces it to
the versioned generic `SchemaIr` envelope (`{"schema_version": 1, "schema": {...}}`) for pinned `pyo3_bindgen`. The audited `USED_TYPES`
set plus ancestors retain the hand-layer and test surface. Missing entries fail except for reviewed
absence-allowlist entries; `--allow-absent-used-types` is only for synthetic tests.

The provider requires non-null `fixed_type`, `collection_srna`, and `nested` identities. Omitted declared
types become `PyAny`/`Any` or `list[Any]`. Bindings cover `bpy.data`, `bpy.context`, properties,
methods, and enums. Operators remain dynamic hand-layer calls. Nullable pointers use `Option<T>`
unless `is_never_none`. Enum names use the pinned ASCII mirror; non-ASCII identifiers fail, and
`self` becomes `VSelf`. Add required classes to `USED_TYPES`, then regenerate and verify all
targets.

### Blender 5.3.0 API changes

Compared with the previous 5.2.2 schema, the generated surface renames `Brush::use_inverse_smooth_pressure` to `use_smooth_pressure`;
changes `Node::internal_links` from `PyCollection<NodeLink>` to `Vec<Bound<PyAny>>`; replaces the `p_size_written` parameter of `Window::asset_library_status_ping_asset_file_progress`
with `p_size_written_high` and `p_size_written_low`; and adds `p_auto_keymap` to `Window::popover_begin__internal`. These changes come from
Blender's RNA metadata. The checked-in `blr` hand layer does not call these members.

[INDEX.md](INDEX.md) is derived navigation checked by `tests/generated_index.rs`. After changing binding bytes, refresh it
through the generator:

```bash
BLR_REGEN_INDEX=1 cargo test --locked -p blr_sys --test generated_index
```

## Regeneration

From the repository root, set `PYO3_BINDGEN_MANIFEST_DIR` to a clean scratch clone’s `Cargo.toml` at the exact
`pyo3_bindgen` revision in `provenance.json`. Its tracked root manifest and lockfile must resolve the recorded
PyO3 version; dirty or ahead clones fail. The default is `../pyo3_bindgen/Cargo.toml`. Despite its name, the variable
takes a manifest path, not a directory. Then run:

```bash
cargo run --locked -p blr_sys --example generate
cargo run --locked -p blr_sys --example generate -- --check
BLR_CHECK_GENERATED=1 cargo test --locked -p blr_sys --test generated_drift -- --test-threads=1
```

Generation takes no arguments; freshness checks accept only `--check`. `--help`/`-h` prints
usage. Unknown or extra arguments fail before work or output.

`PYO3_PYTHON` selects the interpreter (default `python3`). The child reads PyO3 from provenance and
builds `--locked` in a private target. `PYO3_BINDGEN_BIN` skips checkout verification only with `PYO3_BINDGEN_BIN_UNPINNED_OK=1`;
release evidence requires a pinned run.

When input or output bytes change, update provenance hashes, counts, and sizes. Review the diffs. For changed bindings, run all-target compilation, host tests, enforced generated-binding tests, and the isolated Blender suite. Ordinary host tests can skip regeneration.

## Output durability

The generator writes in an exclusive temporary directory, then publishes `blr.rs` through a staged
same-directory file, file fsync, atomic replacement, and directory fsync. `--check` never replaces
output. The provider and dumper use the same pattern. With `--reserved-output`, the provider writes to the
caller’s exclusive 0600 IR reservation and preserves its checked device and inode. Tools remove
temporary IR and reports on exit.

JSON publication requires `O_NOFOLLOW`, `O_DIRECTORY`, and directory fsync; unsupported platforms fail
closed. Interrupted serialization may leave a staging file but preserves the old destination. A
directory-sync error after replacement may leave new bytes without proven durability. Same-UID
interference after checks is outside the trust boundary.

`../schema/schema_ir.json` and `blr.report.json` are ignored scratch, not evidence. Remove them after inspection. For
schema re-dumps, see `crates/blr_sys/tools/README.md` in a source checkout; schema and tools are not in the published
crate.
