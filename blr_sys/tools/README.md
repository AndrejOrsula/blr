# `blr_sys` codegen tools (offline)

These produce the pinned schema that drives `blr_sys` generation. They run **offline**,
once per Blender release, and require a built `bpy` — not needed for normal `cargo build`.

| file | role |
|---|---|
| `dump_rna.py` | Runs `_rna_info.BuildRNAInfo()` against a built `bpy`, emits `../schema/rna_5_2.json` (full RNA: types, inheritance, typed pointers, collections, enums, operator + function arg schemas). |
| `build_schema_ir.py` | Translates `rna_5_2.json` → the **generic, Blender-free** `SchemaIr` (the `pyo3_bindgen` CR1 input). Lives here, not in `pyo3_bindgen` (zero-Blender invariant). Self-checks against pinned counts. |
| `Dockerfile.blr` | `ubuntu:24.04` + `gcc-14` + Blender's Debian build deps (Blender 5.2 needs GCC ≥ 14 / Clang ≥ 17; host toolchains are too old). |

## Producing the pinned dump

Blender 5.2 has no published `bpy` wheel yet, so build the module from source in the
toolchain container, then run the dumper with the bundled Python.

```bash
# 1. 5.2 worktree + precompiled libs (Git LFS submodule)
git worktree add --detach ../blender-v5.2 origin/blender-v5.2-release
( cd ../blender-v5.2 && python3 build_files/utils/make_update.py --no-blender )

# 2. build bpy in the gcc-14 container, run the dumper
docker build -t blr-bpy-builder -f Dockerfile.blr .
docker run --rm -v "$PWD/../..:/work" -w /work/external/blender-v5.2 blr-bpy-builder bash -c '
  CC=gcc-14 CXX=g++-14 make bpy'
docker run --rm -v "$PWD/../..:/work" -w /work blr-bpy-builder bash -c '
  BIN=/work/external/build_linux_bpy/bin
  PYBIN=/work/external/blender-v5.2/lib/linux_x64/python/bin/python3.13
  LD_LIBRARY_PATH="$BIN/lib:$BIN" PYTHONPATH="$BIN" "$PYBIN" \
    blr/blr_sys/tools/dump_rna.py blr/blr_sys/schema/rna_5_2.json'

# 3. (optional) regenerate + self-check the generic IR
python3 build_schema_ir.py ../schema/rna_5_2.json /tmp/schema_ir.json
```

> Pre-release pin: the current dump is **5.2.0 LTS Beta**. Re-pin against the final
> 5.2 LTS release and re-run the drift check before publishing (D7).
