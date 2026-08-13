# Generated `blr_sys` bindings

This directory stores the packaged `pyo3_bindgen` artifact for Blender's `bpy`.
`build.rs` stages `blr.rs` into `OUT_DIR`, and `src/generated.rs` includes that staged copy.
The file is generated and must never be hand-edited.

## Provenance and surface

- Source: `../schema/rna_5_2.json`, dumped from Blender **5.2.0 LTS** tag `v5.2.0` with
  `_rna_info.BuildRNAInfo()`.
- Provider: `../tools/build_schema_ir.py`, which converts Blender RNA to generic
  `pyo3_bindgen` `SchemaIr`.
- Emitter: sibling `pyo3_bindgen` through its external `--ir` seam, targeting PyO3 0.29 and
  `--no-inherent-forwarders`.
- Artifact: `blr.rs`, 6,500,800 bytes and 156,442 lines at the 2026-08-02 audit baseline.
- Emitted report: 215 classes, 427 enums, zero free/operator functions, two root `bpy` property
  anchors, and zero diagnostics.

The schema itself is full: 1,865 RNA types and 2,491 operators. The artifact is intentionally
reduced to the surface reached by the hand-written `blr` crate:

- `USED_TYPES` in `../tools/build_schema_ir.py`, plus its transitive ancestor closure;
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

By default, generation uses the current sibling checkout at `../../../pyo3_bindgen` on branch
`dev`. It is intentionally not pinned by this repository. Consequently, the same `blr` commit can
emit different bytes after that sibling advances.

For a reviewable regeneration, record the exact sibling commit. `PYO3_BINDGEN_BIN` can select a
specific built CLI. `PYO3_BINDGEN_MANIFEST_DIR` can select a specific `Cargo.toml` path; its name is
legacy and it does not require a directory.

## Regenerate and check

```bash
PYO3_BINDGEN_PYO3_VERSION=0.29.0 PYO3_PYTHON=/usr/bin/python3 \
  cargo run -p blr_sys --example generate

PYO3_BINDGEN_PYO3_VERSION=0.29.0 PYO3_PYTHON=/usr/bin/python3 \
  cargo run -p blr_sys --example generate -- --check

BLR_CHECK_GENERATED=1 \
PYO3_BINDGEN_PYO3_VERSION=0.29.0 \
PYO3_PYTHON=/usr/bin/python3 \
  cargo test -p blr_sys --test generated_drift -- --test-threads=1
```

An emission-changing generator update requires all-target compilation and the live Blender 5.2
suite, not only byte drift:

```bash
cargo check --workspace --all-targets --all-features
cargo test --workspace --all-targets --all-features
bash scripts/run_live_tests.sh  # inside the repository's Blender 5.2 environment
```

`../schema/schema_ir.json` and `blr.report.json` are ignored scratch outputs. They may outlive the
command that created them and may represent an older full-surface pipeline. Do not use either as
current-state evidence; regenerate to a temporary path and remove it after inspection.
