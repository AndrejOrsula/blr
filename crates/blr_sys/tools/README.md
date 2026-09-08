# `blr_sys` codegen tools (offline)

These produce the pinned schema that drives `blr_sys` generation. They run **offline**,
once per Blender release, and require a built `bpy` — not needed for normal `cargo build`.

| file | role |
|---|---|
| `dump_rna.py` | Runs `_rna_info.BuildRNAInfo()` against a built `bpy`, emits `../schema/rna_5_2.json` (full RNA: types, inheritance, typed pointers, collections, enums, operator + function arg schemas). Any type/property introspection failure is fatal; the dumper never writes an incomplete schema. The final JSON uses same-directory atomic replacement after file and directory fsync. |
| `build_schema_ir.py` | Translates the full `rna_5_2.json` into the **generic, Blender-free**, reduced `SchemaIr` consumed by `pyo3_bindgen` (wrapped in the versioned external-IR envelope, `schema_version: 1`). Before reachability reduction, it validates every non-null `fixed_type`, `collection_srna`, and `nested` reference against the full set of declared RNA type identities. The pinned schema has no external or builtin targets for these fields, so no broad exception list exists. References to declared types omitted from the reduced surface intentionally degrade to `Any`/`list[Any]`. It keeps the manually audited `USED_TYPES` based on `crates/blr/src`, `crates/blr/tests`, and committed `crates/blr_sys/tests`, plus ancestors, emits 215 classes/427 enums at the current pin, and drops all operators. `USED_TYPES` entries absent from the schema are a **hard error** by default; deliberate divergences go in the commented `USED_TYPES_ABSENCE_ALLOWLIST` (empty at the current pin), and only synthetic-schema test harnesses may pass `--allow-absent-used-types` to downgrade the error to a warning. Production generation never reads an ambient escape variable. Enum names outside the pinned ASCII naming mirror fail closed; the reserved `self` spelling maps to `VSelf`. Ordinary output uses same-directory atomic replacement after file and directory fsync. The generator and drift tests pass the explicit `--reserved-output` mode only for their exclusive 0600 IR reservation, whose device/inode is checked after the child exits. Lives here so `pyo3_bindgen` remains Blender-agnostic. Its SHA-256 is recorded in `../generated/provenance.json`; changing it requires regenerating and updating that manifest. |
| `Dockerfile.blr` | Digest-pinned amd64 Ubuntu 24.04 + `gcc-14` + Blender's Debian build deps (Blender 5.2 needs GCC ≥ 14 / Clang ≥ 17; host toolchains are too old). |

Both JSON tools require `O_NOFOLLOW`; durable publication also requires `O_DIRECTORY` and a
directory `fsync`. They fail closed on platforms without those primitives, rather than falling back
to a check-then-open race. The atomic path protects the previous destination until replacement and
cleans staging files when publication fails in the current process. A process terminated during
serialization can leave an unreferenced staging file, while the previous destination remains
intact. A same-UID process racing after the checks is outside the
tooling trust boundary. A directory-sync failure after replacement can leave the new bytes installed
while making durability uncertain, so callers must treat that error as an indeterminate publication.

## Reproducibility pins

The two Docker recipes use amd64 explicitly. Facts below were checked against the primary
sources on 2026-09-03 (UTC):

- Base image: `ubuntu:24.04@sha256:33ceb71981b602c1a7443a53469e4dba065f7503eab3078a2d7a57a2ab987517`
  ([Docker Official Image layer](https://hub.docker.com/layers/library/ubuntu/24.04/)).
- APT: snapshot `20260810T000000Z` from the
  [Ubuntu Snapshot Service](https://snapshot.ubuntu.com/). Every direct package in both
  recipes carries its exact version; sources use the Ubuntu archive keyring and APT's signed
  Release metadata.
- Blender source: tag `v5.2.0` must resolve to
  `fbe6228777e7d9afefcd61a413844e790ae75db7`; its `lib/linux_x64` checkout must resolve to
  `30d9f881c4b62c52323fd11637eeea56d460e35c` and pass
  `git lfs fsck --objects --pointers` (the pinned Git LFS supports these explicit object and
  pointer checks; see the [Git LFS 3.4.1 fsck reference](https://github.com/git-lfs/git-lfs/blob/v3.4.1/docs/man/git-lfs-fsck.adoc).
  See the [Blender source commit](https://projects.blender.org/blender/blender/commit/fbe6228777e7d9afefcd61a413844e790ae75db7)
  and [linux_x64 library commit](https://projects.blender.org/blender/lib-linux_x64/commit/30d9f881c4b62c52323fd11637eeea56d460e35c).
- Rust bootstrap: x86_64 `rustup-init` 1.29.1 is downloaded from the
  [official archive](https://static.rust-lang.org/rustup/archive/1.29.1/x86_64-unknown-linux-gnu/rustup-init),
  checked against SHA-256
  `dda7234360b7f578ca8b0ddcb80145646fa61a67c1720a5abc7051b35c9fcb71` (the
  [official checksum](https://static.rust-lang.org/rustup/archive/1.29.1/x86_64-unknown-linux-gnu/rustup-init.sha256)),
  then executed to install exact Rust `1.92.0`. The Docker recipes do not stream an installer
  into a shell.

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
  LD_LIBRARY_PATH="$BIN/lib:$BIN" PYTHONPATH="$BIN" "$PYBIN" \
    /work/dump_rna.py /work/output/rna_5_2.json'
cp "$schema_output/rna_5_2.json" "$WS/blr/crates/blr_sys/schema/rna_5_2.json"

# 3. (optional) regenerate + self-check the generic IR.
python3 "$WS/blr/crates/blr_sys/tools/build_schema_ir.py" \
  "$WS/blr/crates/blr_sys/schema/rna_5_2.json" /tmp/schema_ir.json
```

> Pinned to the **final 5.2.0 LTS release** (tag `v5.2.0`). Re-run this pipeline and the
> drift check only when re-pinning to a newer Blender release, and dry-run it end to end
> first — the paths above are anchored to `$WS` so they resolve regardless of your CWD.
