# Generated bindings

Edit inputs to regenerate `blr.rs`. `build.rs` stages it in `OUT_DIR` with `python`.
[provenance.json](provenance.json) records Blender, schema/provider, generator revision, PyO3,
flags, IR version, and output hashes/counts. Generation and drift reject malformed, stale, or
mismatched provenance.

## Surface and ownership

In a source checkout, maintainers run `../tools/build_schema_ir.py` to reduce
`../schema/rna_5_3.json` to a versioned `SchemaIr` envelope (`{"schema_version": 1, "schema": {...}}`)
for pinned `pyo3_bindgen`. The audited `USED_TYPES` set and ancestors retain the hand-layer and test
surface; missing entries fail unless on the reviewed absence allowlist. Use
`--allow-absent-used-types` only in synthetic tests.

The provider requires non-null `fixed_type`, `collection_srna`, and `nested` identities.
Omitted declared types become `PyAny`/`Any` or `list[Any]`. Bindings cover `bpy.data`, `bpy.context`, class
properties, methods, and enums; operators remain dynamic hand-layer calls. Nullable pointers use
`Option<T>` unless `is_never_none`. Enum names use the pinned ASCII mirror; non-ASCII identifiers
fail, and `self` becomes `VSelf`. Add required classes to `USED_TYPES`, then regenerate and verify
all targets.

[INDEX.md](INDEX.md) provides generated navigation; `tests/generated_index.rs` checks it. Regenerate
after changing binding bytes:

```bash
BLR_REGEN_INDEX=1 cargo test --locked -p blr_sys --test generated_index
```

## Regeneration

From the repository root, use a clean scratch clone at the exact `pyo3_bindgen` revision in
`provenance.json`, with a tracked root `Cargo.toml` and lockfile resolving the recorded PyO3
version. Dirty or ahead checkouts fail. The default lookup is
`../pyo3_bindgen/Cargo.toml`. Despite its name, `PYO3_BINDGEN_MANIFEST_DIR` takes a **Cargo.toml
path**, not a directory.

Set the variable to the clean pinned manifest, then run:

```bash
cargo run --locked -p blr_sys --example generate
cargo run --locked -p blr_sys --example generate -- --check
BLR_CHECK_GENERATED=1 cargo test --locked -p blr_sys --test generated_drift -- --test-threads=1
```

Regeneration takes no arguments; freshness checks accept only `--check`. `--help`/`-h` prints usage.
Unknown or extra arguments fail before work or output.

`PYO3_PYTHON` selects the interpreter (default `python3`). The child reads PyO3 from provenance and
builds `--locked` in a private target. `PYO3_BINDGEN_BIN` bypasses checkout verification only with
`PYO3_BINDGEN_BIN_UNPINNED_OK=1`; such runs are not pinned release evidence.

Update provenance hashes, counts, and sizes with input or output byte changes. Review diffs. Changed emissions require all-target compilation, host tests, enforced drift, and the isolated Blender suite; ordinary host tests can skip regeneration.

## Output durability

The generator writes to an exclusive temporary directory, then publishes `blr.rs` through a staged
same-directory file, file fsync, atomic replacement, and directory fsync. `--check` never replaces
output. The provider and dumper use the same pattern. With `--reserved-output`, the provider writes
to the caller's exclusive 0600 IR reservation and preserves its checked device and inode. The tools
remove temporary IR and reports on exit.

JSON publication requires `O_NOFOLLOW`, `O_DIRECTORY`, and directory fsync; unsupported platforms
fail closed. Interrupted serialization may leave a staging file but preserves the old destination.
A directory-sync error after replacement may leave new bytes without proven durability. Same-UID
interference after checks is outside the trust boundary.

`../schema/schema_ir.json` and `blr.report.json` are ignored legacy scratch files, not evidence.
Remove them after inspection. The source checkout contains schema re-dump instructions in
`crates/blr_sys/tools/README.md`.
