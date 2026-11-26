# Ordinary dependency path remapping

`scripts/dep_common.sh` adds quoted `-ffile-prefix-map` flags to `em_cmake`, mapping the owned cache
to `/blr-runtime` and preserving caller flags. Unverified external paths remain unmapped.

## Blender 5.3 source identities

Blender 5.3.0 `versions.cmake` pins Brotli 1.0.10, minizip-ng 4.2.2, OpenEXR 3.4.10 and
OpenImageIO 3.1.16.0. Recipes use Blender's source URLs and verify each downloaded archive hash:

| Dependency | Source archive | SHA-256 |
| --- | --- | --- |
| Brotli 1.0.10 | `https://github.com/google/brotli/archive/refs/tags/v1.0.10.tar.gz` | `b517ebdb5266b963d28d6e639b973479874ec72086deb6ee4a2d639e1b13606b` |
| minizip-ng 4.2.2 | `https://github.com/zlib-ng/minizip-ng/archive/4.2.2.tar.gz` | `71af7b9799856d8b03619df3949e9c1be9703f8de0795af71399ba283cb27aac` |
| OpenEXR 3.4.10 | `https://github.com/AcademySoftwareFoundation/openexr/archive/v3.4.10.tar.gz` | `b61ae2d0fa4872c5f5fc45618f107945df37c0eba4853263091b949c513d3319` |
| OpenImageIO 3.1.16.0 | `https://github.com/AcademySoftwareFoundation/OpenImageIO/archive/refs/tags/v3.1.16.0.tar.gz` | `5af7221be05bbe69d7ec4eb74b5656c6d15b8d1a332410d6af937b1df48647c0` |

Minizip-ng provides OpenColorIO `.ocioz` support with `MZ_PPMD=OFF`. A Wasm consumer round-tripped
a deflated archive.

Blender pins OpenJPH 0.25.2. This runtime uses 0.33.0 from
`https://github.com/aous72/OpenJPH/archive/refs/tags/0.33.0.tar.gz` (SHA-256
`3437f296ff8531b35558650b0ed7fde45cad39394329eef4064a3d4900cf101f`). OpenEXR 3.4.10 uses its
standalone target. The pair passed pthread-Wasm HTJ2K and downstream link checks, but not full sysroot
or Blender verification.

`build_brotli.sh`, `build_pystring.sh` and `build_zlib.sh` bypass `em_cmake`, so their paths are not
remapped. Archive path leakage remains. Fixes require rebuilding and rechecking the
sysroot/runtime.

Run the fast source/macro fixture with pinned Emscripten 7.0.1. It owns an external cache and isolated
`EM_CACHE`:

```sh
env EMSDK=/absolute/path/to/pinned-emsdk-7.0.1 \
  bash web/runtime/dependencies/path-remap-fixture-test.sh
```

To rebuild only OpenJPH/OpenImageIO, copy the exact accepted sysroot to a new private cache and run
the pinned recipes in order. Outputs: `libopenjph.a`, `libOpenImageIO.a`, `libOpenImageIO_Util.a`.
Keep `ACCEPTED_SYSROOT` immutable.

```sh
CACHE=/absolute/path/to/new-private-dependency-cache
ACCEPTED_SYSROOT=/absolute/path/to/verified-wasm-sysroot
EMSDK=/absolute/path/to/pinned-emsdk-7.0.1
EM_CACHE=/absolute/path/to/existing-private-em-cache
mkdir -m 700 "$CACHE"
touch "$CACHE/.blr-runtime-cache-v1"
cp -a "$ACCEPTED_SYSROOT" "$CACHE/wasm-sysroot"
env BLR_RUNTIME_CACHE_ROOT="$CACHE" BLR_RUNTIME_SYSROOT="$CACHE/wasm-sysroot" \
  EMSDK="$EMSDK" EM_CACHE="$EM_CACHE" \
  bash web/runtime/dependencies/scripts/build_openjph.sh
env BLR_RUNTIME_CACHE_ROOT="$CACHE" BLR_RUNTIME_SYSROOT="$CACHE/wasm-sysroot" \
  EMSDK="$EMSDK" EM_CACHE="$EM_CACHE" \
  bash web/runtime/dependencies/scripts/build_oiio.sh
sha256sum "$CACHE/wasm-sysroot/lib/libopenjph.a" \
  "$CACHE/wasm-sysroot/lib/libOpenImageIO.a" \
  "$CACHE/wasm-sysroot/lib/libOpenImageIO_Util.a"
```

Keep output hashes and source archive hashes from `$CACHE/dependency-archive-sha256.txt` as private
provenance. Recreate dependent sysroot/runtime/source-freeze receipts with their producers before
full verification. Never edit accepted archives or receipts in place.
