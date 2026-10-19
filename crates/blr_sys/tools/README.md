# RNA schema tools

Normal consumers build the committed binding without these tools. Re-dumping the schema requires
real Blender `bpy`; building its source/dependencies requires network access. The dump/provider
steps run locally without fetching data.

- `dump_rna.py` uses `_rna_info.BuildRNAInfo()` and fails on introspection errors rather than
  publishing an incomplete dump. It imports `_rna_info` from `bpy`'s script paths; otherwise it
  falls back to `$BLR_BLENDER_SOURCE_DIR/scripts/modules`, which the dump command below sets to
  the mounted Blender source tree, and fails with that guidance when neither provides it.
- `build_schema_ir.py` reduces that dump for the generic generator. Its keep-set, type/enum
  validation, reserved-output protocol and durable publication contract are documented once in
  [generated/README.md](../generated/README.md).
- `Dockerfile.blr` is the standalone amd64 gcc-14 builder. Its base, signed apt snapshot/package
  and verified installer pins must stay aligned with the root Dockerfile; tooling contracts check
  them. The recipes are the canonical version list.

`dump_rna.py` accepts no arguments (writes `rna_dump.json`) or one output path. It supports
`--help`/`-h`; extra arguments and unknown options fail before importing `bpy`. To use an
output path beginning with `-`, pass it after `--`, for example `dump_rna.py -- -rna.json`.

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
( cd "$WS/external/blender-v5.2" && test "$(git rev-parse HEAD)" = "fbe6228777e7d9afefcd61a413844e790ae75db7" )
( cd "$WS/external/blender-v5.2" && python3 build_files/utils/make_update.py --no-blender )
( cd "$WS/external/blender-v5.2" && test "$(git -C lib/linux_x64 rev-parse HEAD)" = "30d9f881c4b62c52323fd11637eeea56d460e35c" && ( cd lib/linux_x64 && git lfs fsck --objects --pointers ) )

# 2. Build bpy in the gcc-14 container.
#
# SECURITY: Dockerfile.blr has no USER instruction and defaults to root. Bind mounts
# are independent of the Docker build context and `.dockerignore`; never mount `$WS`
# or `$WS/external`. `make bpy` writes the source checkout and its sibling build cache,
# so expose only those two exact directories. The explicit host UID/GID keeps new files
# caller-owned; without `--user`, root can modify or chown only these two read-write
# mounts. Use only trusted host paths and a trusted Blender checkout.
( cd "$WS/blr/crates/blr_sys" && docker build -t blr-bpy-builder -f tools/Dockerfile.blr . )
mkdir -p "$WS/external/build_linux_bpy"
docker run --rm \
  --user "$(id -u):$(id -g)" \
  --mount type=bind,src="$WS/external/blender-v5.2",dst=/work/blender-v5.2 \
  --mount type=bind,src="$WS/external/build_linux_bpy",dst=/work/build_linux_bpy \
  -w /work/blender-v5.2 \
  blr-bpy-builder bash -c '
  CC=gcc-14 CXX=g++-14 make bpy'

# The dumper reads its exact script, the checkout, and Blender tree read-only. Only the
# separate output directory is writable; the built `bin` directory is the only build
# output exposed. Copy the result back as the invoking host user.
schema_output="$(mktemp -d "${TMPDIR:-/tmp}/blr-rna-output.XXXXXX")"
trap 'rm -rf -- "$schema_output"' EXIT
docker run --rm \
  --user "$(id -u):$(id -g)" \
  --mount type=bind,src="$WS/blr/crates/blr_sys/tools/dump_rna.py",dst=/work/dump_rna.py,readonly \
  --mount type=bind,src="$WS/external/blender-v5.2",dst=/work/blender-v5.2,readonly \
  --mount type=bind,src="$WS/external/build_linux_bpy/bin",dst=/work/bpy-bin,readonly \
  --mount type=bind,src="$schema_output",dst=/work/output \
  -w /work \
  blr-bpy-builder bash -c '
  BIN=/work/bpy-bin
  PYBIN=/work/blender-v5.2/lib/linux_x64/python/bin/python3.13
  LD_LIBRARY_PATH="$BIN/lib:$BIN" PYTHONPATH="$BIN" BLR_BLENDER_SOURCE_DIR=/work/blender-v5.2 \
    "$PYBIN" /work/dump_rna.py /work/output/rna_5_2.json'
cp "$schema_output/rna_5_2.json" "$WS/blr/crates/blr_sys/schema/rna_5_2.json"

# 3. (optional) regenerate + self-check the generic IR.
python3 "$WS/blr/crates/blr_sys/tools/build_schema_ir.py" \
  "$WS/blr/crates/blr_sys/schema/rna_5_2.json" "$schema_output/schema_ir.json"
```

After a deliberate schema update, regenerate bindings, update provenance, and run enforced drift,
all-target compilation and the isolated Blender suite. A schema re-dump changes the input;
ordinary freshness checks use the existing dump and do not require rebuilding Blender.
