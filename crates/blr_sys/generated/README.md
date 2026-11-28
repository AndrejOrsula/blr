# Generated bindings

This guide describes the repository source checkout. Published crates include committed bindings;
the RNA schema and regeneration tools are excluded.

Edit generator inputs, then regenerate `blr.rs`; `build.rs` stages it in `OUT_DIR` with `python`.
[provenance.json](provenance.json) records pinned inputs and output hashes/counts. Generation and
freshness checks reject malformed, stale, or mismatched provenance.

## Surface and ownership

The full RNA dump (`crates/blr_sys/schema/rna_5_3.json`, checkout-only) feeds `crates/blr_sys/tools/build_schema_ir.py` (checkout-only), which reduces it to
the generic `SchemaIr` envelope (`{"schema": {...}}`) for pinned `pyo3_bindgen`. The audited `USED_TYPES`
set plus ancestors retain the hand-layer and test surface. Missing entries fail except for reviewed
absence-allowlist entries; `--allow-absent-used-types` is only for synthetic tests.

The provider requires non-null `fixed_type`, `collection_srna`, and `nested` identities. Omitted declared
types become `PyAny`/`Any` or `list[Any]`. Bindings cover `bpy.data`, `bpy.context`, properties,
methods, and enums. Operators remain dynamic hand-layer calls. Nullable pointers use `Option<T>`
unless `is_never_none`. Enum names use the pinned ASCII mirror; non-ASCII identifiers fail, and
`self` becomes `VSelf`. Add required classes to `USED_TYPES`, then regenerate and verify all
targets.

[INDEX.md](INDEX.md) is derived navigation checked by [the generated-index
test](../tests/generated_index.rs). After binding bytes change, regenerate it:

```bash
BLR_REGEN_INDEX=1 cargo test --locked -p blr_sys --test generated_index
```

## Regeneration

Installing the crate uses the committed bindings; the generator source is not included here. To
regenerate, supply a clean [`pyo3_bindgen`](https://github.com/AndrejOrsula/pyo3_bindgen) checkout
containing the exact revision and tree recorded in `provenance.json`, with a tracked manifest and
lockfile that resolve the recorded PyO3 version. Verify the checkout and set
`PYO3_BINDGEN_MANIFEST_DIR` to its `Cargo.toml`:

```bash
test "$(git -C /path/to/pyo3_bindgen rev-parse HEAD)" = "6f8414914894a08dcd57921a00e6b6d01b2c7247"
test "$(git -C /path/to/pyo3_bindgen rev-parse 'HEAD^{tree}')" = "d4142fd53aaf2054473a2c113e9ca283dda7d591"
export PYO3_BINDGEN_MANIFEST_DIR=/path/to/pyo3_bindgen/Cargo.toml
```

Then run from the repository root:

```bash
cargo run --locked -p blr_sys --example generate
cargo run --locked -p blr_sys --example generate -- --check
cargo test --locked -p blr_sys --test codegen_contract -- --test-threads=1
BLR_CHECK_GENERATED=1 cargo test --locked -p blr_sys --test generated_drift -- --test-threads=1
```

Generation takes no arguments; freshness checks accept only `--check`. `--help`/`-h` prints
usage. Unknown or extra arguments fail before work or output.

`PYO3_PYTHON` selects the interpreter (default `python3`). The child reads PyO3 from provenance and
builds `--locked` in a private target. `PYO3_BINDGEN_BIN` skips checkout verification only with `PYO3_BINDGEN_BIN_UNPINNED_OK=1`;
published bindings require a pinned run.

When inputs or output bytes change, update provenance hashes, counts, and sizes. To change the
generator pin, verify the new commit/tree pair against the supplied checkout, update
`generator.revision` and `generator.tree` in provenance, then regenerate and verify the output
hashes. For changed bindings, regenerate the index, then run the codegen contract, freshness, and
enforced generated-binding checks above. Also run all-target compilation, host tests, and the
isolated Blender suite. Ordinary host tests can skip regeneration.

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

`../schema/schema_ir.json` and `blr.report.json` are ignored scratch files. Remove them
after inspection. The repository's schema re-dump procedure is in
`crates/blr_sys/tools/README.md` (not included in the published crate).
