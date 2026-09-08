# Generated `blr_sys` bindings

This directory stores the packaged `pyo3_bindgen` artifact for Blender's `bpy`.
`build.rs` stages `blr.rs` into `OUT_DIR`, and `src/generated.rs` includes that staged copy.
The file is generated and must never be hand-edited.

## Provenance and surface

`provenance.json` in this directory is the **canonical identity manifest** for the artifact. It
records the Blender version, schema and provider SHA-256 hashes, the exact `pyo3_bindgen`
repository revision, the PyO3 version, the emit flags, the IR envelope version, and the output
path/SHA-256/bytes/counts. The drift gate, the regeneration example, and the CI drift job all
enforce it; treat every identity claim below as a human-readable echo of that manifest. The host
contract type-checks every field, rejects unknown fields, requires the three paths to remain the
expected crate-relative files whose canonical targets stay inside `blr_sys`, recomputes the RNA
schema counts and version, and recomputes the generated source counts plus bytes and SHA-256. A
malformed, stale, or path-redirected manifest fails before any generator process starts.

- Source: `../schema/rna_5_2.json`, dumped from Blender **5.2.0 LTS** tag `v5.2.0` with
  `_rna_info.BuildRNAInfo()`.
- Provider: `../tools/build_schema_ir.py`, which validates every non-null `fixed_type`,
  `collection_srna`, and `nested` reference against the full set of declared RNA type identities
  before converting Blender RNA to generic `pyo3_bindgen` `SchemaIr` wrapped in the versioned
  external-IR envelope (`{"schema_version": 1, "schema": {...}}`, validated by the pinned
  generator's checked-in `schemas/schema_ir.v1.json`). The pinned schema has no external or builtin
  targets for these fields. A declared target may still be omitted by reachability reduction and
  then lowers to `Any`/`list[Any]` in the emitted annotations. Enum names follow the pinned
  generator's ASCII naming mirror; a future non-ASCII enum name fails closed until parity is
  implemented, while the reserved `self` spelling maps to `VSelf`.
- Emitter: `pyo3_bindgen` at the revision pinned in `provenance.json`, through its external
  `--ir` seam, targeting PyO3 0.29 and `--no-inherent-forwarders`.
- Artifact: `blr.rs`, 6,500,460 bytes and 156,436 lines at the pinned generator revision.
- Emitted report: 215 classes, 427 enums, zero free/operator functions, two root `bpy` property
  anchors, and zero diagnostics.
- Navigation: `INDEX.md` is a committed compact index of the artifact (every generated public
  struct/enum/trait with module path and line anchor). It is derived metadata, not an authority;
  the unconditional host test `tests/generated_index.rs` fails when it is stale, and
  `BLR_REGEN_INDEX=1 cargo test --locked -p blr_sys --test generated_index` refreshes it after a
  regeneration.

The schema itself is full: 1,865 RNA types and 2,491 operators. The artifact is intentionally
reduced to the surface reached by the hand-written `blr` layer and committed tests:

- manually audited `USED_TYPES` in `../tools/build_schema_ir.py`, based on `crates/blr/src`,
  `crates/blr/tests`, and committed `crates/blr_sys/tests`, plus its transitive ancestor closure;
- enum and property/method surface attached to those retained classes;
- `bpy.data` and `bpy.context` root anchors;
- no `bpy.ops` functions. The hand layer invokes operators dynamically through keyword
  dictionaries.

References to omitted classes lower to `PyAny`, so no dangling generated type is emitted. If hand
code starts naming a new `bpy.types` class or method trait, update `USED_TYPES` and regenerate. A
compile of every target and the live Blender suite are part of accepting that change.

Nullable RNA pointer properties lower to `Option<T>` unless RNA marks them `is_never_none`.
Enum lowering is declared per enum by the provider (`string_backed` and `plain_mirror`); the emitter
uses `--no-inherent-forwarders`.

## Generator identity

The generator is **pinned**: `provenance.json` records the exact `pyo3_bindgen` revision, and both
the drift gate (`tests/generated_drift.rs`) and the regeneration example (`examples/generate.rs`)
refuse to run unless the resolved checkout is at exactly that revision with a clean tree, a tracked
repository-root `Cargo.toml`, and a lockfile resolving the recorded PyO3 version (they never mutate
the checkout — a mismatch fails with the fix commands). Cargo builds into a private temporary
target directory, so ignored build products cannot affect the pinned checkout. The same `blr` commit
therefore always regenerates the same bytes. Normal regeneration asks the child generator to emit
inside the private temporary directory, then copies the completed bytes into a same-directory
staging file owned by the caller. It flushes and fsyncs that stage, atomically replaces
`generated/blr.rs`, and fsyncs the containing directory. `--check` continues to compare against the
committed path without replacing it.

`PYO3_BINDGEN_MANIFEST_DIR` selects the checkout's `Cargo.toml` path (its name is legacy and it
does not require a directory); the default is the sibling `../../../pyo3_bindgen/Cargo.toml`.
Because a development sibling is often dirty or ahead of the pin, regenerate against a clean
scratch clone:

```bash
git clone ../pyo3_bindgen /tmp/pyo3_bindgen_pin
git -C /tmp/pyo3_bindgen_pin checkout <revision from provenance.json>
export PYO3_BINDGEN_MANIFEST_DIR=/tmp/pyo3_bindgen_pin/Cargo.toml
```

`PYO3_BINDGEN_BIN` still selects a specific built CLI, but its provenance cannot be verified, so it
only works together with the explicit acknowledgment `PYO3_BINDGEN_BIN_UNPINNED_OK=1`; without it
the tooling fails closed. The child process's `PYO3_BINDGEN_PYO3_VERSION` is set from the manifest,
and the checkout's `cargo run` uses `--locked`.

## Regenerate and check

With `PYO3_BINDGEN_MANIFEST_DIR` pointing at a clean checkout at the pinned revision (see above;
`PYO3_BINDGEN_PYO3_VERSION` is supplied to the generator from `provenance.json` automatically):

```bash
PYO3_PYTHON="${PYO3_PYTHON:-python3}" cargo run --locked -p blr_sys --example generate

PYO3_PYTHON="${PYO3_PYTHON:-python3}" cargo run --locked -p blr_sys --example generate -- --check

BLR_CHECK_GENERATED=1 \
PYO3_PYTHON="${PYO3_PYTHON:-python3}" \
  cargo test --locked -p blr_sys --test generated_drift -- --test-threads=1
```

Any regeneration that changes bytes must update `provenance.json` in the same change: the drift
gate verifies the schema/provider hashes and the committed artifact's size + SHA-256 against the
manifest before it regenerates, and fails closed on a missing, unparseable, or stale manifest.

An emission-changing generator update requires all-target compilation and the live Blender 5.2
suite, not only byte drift:

```bash
cargo check --locked --workspace --all-targets --all-features
cargo test --locked --workspace --all-targets --all-features
bash scripts/run_live_tests.sh  # inside the repository's Blender 5.2 environment
```

The provider IR and generator report are created below an exclusive, mode-0700 temporary directory
and removed when the caller exits. The provider receives the explicit `--reserved-output` flag for
the pre-reserved IR file; this keeps its descriptor-checked inode intact while the child writes.
Ordinary direct provider and dumper outputs use same-directory atomic replacement, with file and
directory fsync before success. They require `O_NOFOLLOW` and `O_DIRECTORY`; unsupported platforms
fail closed instead of using a check-then-open fallback. A process terminated during serialization
can leave an unreferenced staging file, while the previous destination remains intact. A same-UID
process racing after the publication checks is outside the guarantee. If the directory fsync after
replacement fails, the new bytes may already be installed, but durable publication is unproven.

`../schema/schema_ir.json` and `blr.report.json` are legacy ignored scratch outputs; they may outlive
an older command and may represent an older full-surface pipeline. Do not use either as current-state
evidence; regenerate to a temporary path and remove it after inspection.
