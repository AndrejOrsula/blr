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
- Generator pin: `pyo3_bindgen` 0.6.0 @ `2f891ea9af2133927d00c96d25af9d1ef1cb680d`.
  The machine-readable pin lives in `pyo3_bindgen.pin` (this directory); both
  `../examples/generate.rs` and the CI drift gate assert the resolved checkout's `git HEAD`
  equals it before regenerating, so an off-pin checkout can never silently overwrite `blr.rs`.
  Bump `pyo3_bindgen.pin`, this line, and the CI drift job (`.github/workflows/rust.yml`) in
  lockstep when the artifact is regenerated. Emitted with `--lenient-ir --no-inherent-forwarders`
  (see `../examples/generate.rs`).

## Status

`blr.rs` is the real generated artifact (~7 MB): a **reduced** `bpy` surface emitted from
the pinned schema through `pyo3_bindgen`'s external schema-source seam (`--ir`).
`../tools/build_schema_ir.py` blocklists the parts of `bpy` the `blr` hand-layer never
reaches, shrinking the artifact ~79 % (from ~34 MB / ~818k lines) with no loss of surface
blr actually uses:

- the entire `bpy.ops` operator tree (~2491 operators) — blr invokes operators
  dynamically via `bpy::ops_call`, never through the generated bindings;
- every `bpy.types` class outside the transitive base-closure of blr's audited
  `USED_TYPES` keep-set (~1865 → ~215 classes) — references to dropped classes degrade
  to `Bound<'py, PyAny>`, so the surface stays sound;
- a few 1033-variant built-in UI icon enums that only appear as unused metadata.

See the header and `USED_TYPES` set in `../tools/build_schema_ir.py` for the rationale. It
is committed, shipped, and drift-checked. Regenerate it (never hand-edit) as below; if blr
starts using a new `bpy.types` class, add it to `USED_TYPES` first, then regenerate.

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
