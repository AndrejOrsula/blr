# Generated `blr_sys` bindings

This directory stores the packaged `pyo3_bindgen` artifact for Blender's `bpy`. It is
**not** compiled directly from `src`; `build.rs` stages `blr.rs` into `OUT_DIR`, and
`src/generated.rs` includes the staged artifact. The file is **generated, never
hand-edited**.

## Provenance

- Source schema: `../schema/rna_5_2.json` (Blender **5.2.0 LTS Beta**, dumped via
  `_rna_info.BuildRNAInfo()` — see `../tools/`).
- Generic IR: produced by `../tools/build_schema_ir.py` (RNA → Blender-free `SchemaIr`).
- Emitter: `pyo3_bindgen` via its external schema-source seam (`--ir`).

## Status

`blr.rs` is currently a **placeholder**. Real generation is blocked on the
`pyo3_bindgen` external schema-source change request (CR1, the `--ir` flag) — see
`../../blr/docs/PYO3_BINDGEN_CHANGE_REQUESTS.md`. The validated `SchemaIr` is ready to
feed the moment CR1 lands.

## Regenerate

```bash
# offline (one-time / per Blender release): produce schema/rna_5_2.json — see ../tools/README.md
cargo run -p blr_sys --example generate            # RNA dump -> SchemaIr -> generated/blr.rs
```

## Drift check (opt-in)

```bash
cargo run -p blr_sys --example generate -- --check
BLR_CHECK_GENERATED=1 cargo test -p blr_sys generated_bindings_are_current_when_requested
```
