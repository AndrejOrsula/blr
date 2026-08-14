# `blr_sys` codegen tools (offline)

These produce the pinned schema that drives `blr_sys` generation. They run **offline**,
once per Blender release, and require a built `bpy` — not needed for normal `cargo build`.

| file | role |
|---|---|
| `dump_rna.py` | Runs `_rna_info.BuildRNAInfo()` against a built `bpy`, emits `../schema/rna_5_2.json` (full RNA: types, inheritance, typed pointers, collections, enums, operator + function arg schemas). |
| `build_schema_ir.py` | Translates the full `rna_5_2.json` into the **generic, Blender-free**, reduced `SchemaIr` consumed by `pyo3_bindgen` (wrapped in the versioned external-IR envelope, `schema_version: 1`). It keeps `USED_TYPES` plus ancestors, emits 215 classes/427 enums at the current pin, and drops all operators. `USED_TYPES` entries absent from the schema are a **hard error** by default; deliberate divergences go in the commented `USED_TYPES_ABSENCE_ALLOWLIST` (empty at the current pin), and only synthetic-schema test harnesses may set `BLR_SCHEMA_IR_ALLOW_ABSENT_USED_TYPES=1` to downgrade the error to a warning. Lives here so `pyo3_bindgen` remains Blender-agnostic. Its SHA-256 is recorded in `../generated/provenance.json`; changing it requires regenerating and updating that manifest. |
| `Dockerfile.blr` | `ubuntu:24.04` + `gcc-14` + Blender's Debian build deps (Blender 5.2 needs GCC ≥ 14 / Clang ≥ 17; host toolchains are too old). |

## Producing the pinned dump

To reproduce the pinned schema independently of external wheel availability, build `bpy` from
Blender tag `v5.2.0` in the toolchain container, then run the dumper with Blender's bundled Python.

All paths below are anchored to a single **workspace root** `$WS` — the directory that
contains this repository checkout (`$WS/blr`) alongside a sibling `external/` holding the
(large, out-of-repo) Blender source and build tree. This is the layout the current pin was
actually produced with; keep every command anchored to `$WS` so the paths stay consistent:

```
$WS/blr/                       ← this repository
$WS/external/blender-v5.2/     ← Blender source at tag v5.2.0
$WS/external/build_linux_bpy/  ← incremental `make bpy` output
```

```bash
WS="$(cd "$(git rev-parse --show-toplevel)/.." && pwd)"   # parent of the repo checkout

# 1. Blender 5.2 source at the pinned tag + precompiled libs (large; out of repo).
#    `--branch v5.2.0 --depth 1` avoids cloning Blender's full history for a one-off dump.
git clone --branch v5.2.0 --depth 1 \
  https://projects.blender.org/blender/blender.git "$WS/external/blender-v5.2"
( cd "$WS/external/blender-v5.2" && python3 build_files/utils/make_update.py --no-blender )

# 2. build bpy in the gcc-14 container (mount $WS as /work), then run the dumper.
( cd "$WS/blr/crates/blr_sys" && docker build -t blr-bpy-builder -f tools/Dockerfile.blr . )
docker run --rm -v "$WS:/work" -w /work/external/blender-v5.2 blr-bpy-builder bash -c '
  CC=gcc-14 CXX=g++-14 make bpy'
docker run --rm -v "$WS:/work" -w /work blr-bpy-builder bash -c '
  BIN=/work/external/build_linux_bpy/bin
  PYBIN=/work/external/blender-v5.2/lib/linux_x64/python/bin/python3.13
  LD_LIBRARY_PATH="$BIN/lib:$BIN" PYTHONPATH="$BIN" "$PYBIN" \
    blr/crates/blr_sys/tools/dump_rna.py blr/crates/blr_sys/schema/rna_5_2.json'

# 3. (optional) regenerate + self-check the generic IR.
python3 "$WS/blr/crates/blr_sys/tools/build_schema_ir.py" \
  "$WS/blr/crates/blr_sys/schema/rna_5_2.json" /tmp/schema_ir.json
```

> Pinned to the **final 5.2.0 LTS release** (tag `v5.2.0`). Re-run this pipeline and the
> drift check only when re-pinning to a newer Blender release, and dry-run it end to end
> first — the paths above are anchored to `$WS` so they resolve regardless of your CWD.
