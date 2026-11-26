# RNA schema tools

Consumers use committed bindings. Re-dumping needs Blender’s real `bpy` module and network
access to build Blender; dumper and provider runs use local inputs.

- `dump_rna.py` calls `_rna_info.BuildRNAInfo()`, exits on introspection errors, and imports `_rna_info` from `bpy` script paths or `$BLR_BLENDER_SOURCE_DIR/scripts/modules`.
- `build_schema_ir.py` reduces the dump for the generic generator. [generated/README.md](../generated/README.md) covers its keep-set, validation, reserved output, and publication.
- `Dockerfile.blr` builds on amd64 with gcc-14. Match its base, signed apt snapshot, packages, and installer pins to the root Dockerfile; contract tests enforce this. Recipe files hold canonical versions.

`dump_rna.py` writes `rna_dump.json` by default or accepts one output path. `--help`/`-h` prints
usage. Invalid arguments fail before importing `bpy`; prefix a leading-dash path with
`--`.

## Producing the pinned dump

To reproduce the pinned schema without an external wheel, build `bpy` from Blender `v5.3.0`
in the toolchain container, then run the dumper with Blender’s bundled Python. `$WS` is the
checkout’s parent; source and build output go in its sibling `external/` directory.

```bash
WS="$(cd "$(git rev-parse --show-toplevel)/.." && pwd)"   # parent of the repo checkout

# 1. Fetch pinned Blender source and libraries outside the checkout.
git clone --branch v5.3.0 --depth 1 \
  https://projects.blender.org/blender/blender.git "$WS/external/blender-v5.3"
( cd "$WS/external/blender-v5.3" && test "$(git rev-parse HEAD)" = "02f0899d78e374b63e7181d9061e1f7ab03419cc" )
( cd "$WS/external/blender-v5.3" && make update )
( cd "$WS/external/blender-v5.3" && test "$(git -C lib/linux_x64 rev-parse HEAD)" = "e92f1a54a92c774fbeb0cf51c4652bc510d9a50a" && ( cd lib/linux_x64 && git lfs fsck --objects --pointers ) )

# 2. Build bpy in the gcc-14 container. Docker defaults to root. These bind mounts sit outside
# the build context and `.dockerignore`; --user keeps new files caller-owned.
( cd "$WS/blr/crates/blr_sys" && docker build -t blr-bpy-builder -f tools/Dockerfile.blr . )
mkdir -p "$WS/external/build_linux_bpy"
docker run --rm \
  --user "$(id -u):$(id -g)" \
  --mount type=bind,src="$WS/external/blender-v5.3",dst=/work/blender-v5.3 \
  --mount type=bind,src="$WS/external/build_linux_bpy",dst=/work/build_linux_bpy \
  -w /work/blender-v5.3 \
  blr-bpy-builder bash -c '
  CC=gcc-14 CXX=g++-14 make bpy'

# 3. Dump with read-only source/build mounts and a writable output directory.
schema_output="$(mktemp -d "${TMPDIR:-/tmp}/blr-rna-output.XXXXXX")"
trap 'rm -rf -- "$schema_output"' EXIT
docker run --rm \
  --user "$(id -u):$(id -g)" \
  --mount type=bind,src="$WS/blr/crates/blr_sys/tools/dump_rna.py",dst=/work/dump_rna.py,readonly \
  --mount type=bind,src="$WS/external/blender-v5.3",dst=/work/blender-v5.3,readonly \
  --mount type=bind,src="$WS/external/build_linux_bpy/bin",dst=/work/bpy-bin,readonly \
  --mount type=bind,src="$schema_output",dst=/work/output \
  -w /work \
  blr-bpy-builder bash -c '
  BIN=/work/bpy-bin
  PYBIN=/work/blender-v5.3/lib/linux_x64/python/bin/python3.13
  LD_LIBRARY_PATH="$BIN/lib:$BIN" PYTHONPATH="$BIN" BLR_BLENDER_SOURCE_DIR=/work/blender-v5.3 \
    "$PYBIN" /work/dump_rna.py /work/output/rna_5_3.json'
cp "$schema_output/rna_5_3.json" "$WS/blr/crates/blr_sys/schema/rna_5_3.json"

# Optional: regenerate and self-check the generic IR.
python3 "$WS/blr/crates/blr_sys/tools/build_schema_ir.py" \
  "$WS/blr/crates/blr_sys/schema/rna_5_3.json" "$schema_output/schema_ir.json"
```

After updating the schema, regenerate bindings and provenance, then run generator freshness checks
and enforced generated-binding tests, all-target compilation, and the isolated Blender suite.
Freshness checks use the committed dump; they do not rebuild Blender.
