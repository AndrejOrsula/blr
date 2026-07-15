# Generated `blr_sys` bindings

This directory stores the packaged `pyo3_bindgen` artifact for Blender's `bpy`. It is
**not** compiled directly from `src`; `build.rs` stages `blr.rs` into `OUT_DIR`, and
`src/generated.rs` includes the staged artifact. The file is **generated, never
hand-edited**.

## Provenance

- Source schema: `../schema/rna_5_2.json` (Blender **5.2.0 LTS** final, tag `v5.2.0`,
  dumped via `_rna_info.BuildRNAInfo()` — see `../tools/`).
- Generic IR: produced by `../tools/build_schema_ir.py` (RNA → Blender-free `SchemaIr`).
- Emitter: `pyo3_bindgen` via its external schema-source seam (`--ir`).
- Generator pin: `pyo3_bindgen` 0.6.0 @ `944cb3410aa49a35901034bc4783282720234488`
  (the CI drift job checks out this exact commit; bump it in lockstep when the
  artifact is regenerated).

## Status

`blr.rs` is the real generated artifact (~35 MB): the full `bpy` type/operator surface
emitted from the pinned schema through `pyo3_bindgen`'s external schema-source seam
(`--ir`). It is committed, shipped, and drift-checked. Regenerate it (never hand-edit) as
below when re-pinning to a new Blender release.

## Regenerate

```bash
# offline (one-time / per Blender release): produce schema/rna_5_2.json — see ../tools/README.md
cargo run -p blr_sys --example generate            # RNA dump -> SchemaIr -> generated/blr.rs
```

## Drift check (opt-in)

```bash
cargo run -p blr_sys --example generate -- --check
BLR_CHECK_GENERATED=1 cargo test -p blr_sys --test generated_drift
```
