# Ordinary dependency path remapping

`scripts/dep_common.sh` appends an Emscripten `-ffile-prefix-map` to the C and C++ flags that its
`em_cmake` helper passes to CMake dependency builds. It maps the owned runtime cache root to
`/blr-runtime`, covering the dependency source, build, and sysroot paths while preserving recipe
and caller flags. The root is quoted for CMake's command-line parsing, including cache paths
containing spaces. No unverified SDK or external path is mapped.

## Blender 5.3 source identities

The 5.3.0 `versions.cmake` archive hashes require Brotli 1.0.10, minizip-ng 4.2.2,
OpenEXR 3.4.10, and OpenImageIO 3.1.16.0. The recipes now use the corresponding Blender
source URLs and verify these downloaded archive hashes:

| Dependency | Source archive | SHA-256 |
| --- | --- | --- |
| Brotli 1.0.10 | `https://github.com/google/brotli/archive/refs/tags/v1.0.10.tar.gz` | `b517ebdb5266b963d28d6e639b973479874ec72086deb6ee4a2d639e1b13606b` |
| minizip-ng 4.2.2 | `https://github.com/zlib-ng/minizip-ng/archive/4.2.2.tar.gz` | `71af7b9799856d8b03619df3949e9c1be9703f8de0795af71399ba283cb27aac` |
| OpenEXR 3.4.10 | `https://github.com/AcademySoftwareFoundation/openexr/archive/v3.4.10.tar.gz` | `b61ae2d0fa4872c5f5fc45618f107945df37c0eba4853263091b949c513d3319` |
| OpenImageIO 3.1.16.0 | `https://github.com/AcademySoftwareFoundation/OpenImageIO/archive/refs/tags/v3.1.16.0.tar.gz` | `5af7221be05bbe69d7ec4eb74b5656c6d15b8d1a332410d6af937b1df48647c0` |

Minizip-ng supplies ZIP support for OpenColorIO's `.ocioz` archives. Version 4.2.2 enables an
additional PPMd codec by default. The recipe follows Blender's `MZ_PPMD=OFF` setting so its
static archive links with the selected zlib and zstd libraries. A Wasm consumer wrote a deflated
archive and read its contents back with the resulting Minizip library.

The Blender 5.3.0 source pins OpenJPH 0.25.2, but the runtime uses separately pinned OpenJPH
0.33.0. A real pthread-Wasm HTJ2K encode/decode and downstream `find_package(OpenEXR)` link
passed with this pair; OpenEXR 3.4.10's CMake package requires the standalone OpenJPH target.
The source URL is `https://github.com/aous72/OpenJPH/archive/refs/tags/0.33.0.tar.gz` and its
archive SHA-256 is `3437f296ff8531b35558650b0ed7fde45cad39394329eef4064a3d4900cf101f`.
These identities do not constitute a complete sysroot or Blender runtime qualification.

Three recipes do not use `em_cmake` and pass the plain, unremapped `WASM_CFLAGS` /
`WASM_CXXFLAGS`: `build_brotli.sh` (direct `emcmake cmake`), `build_pystring.sh` (direct `em++`)
and `build_zlib.sh` (`emconfigure`). Their archives may record cache-root paths; no binary path
leak has been shown, but neither has their remapping. Changing them changes
production source and requires rebuilding and re-qualifying the dependent sysroot and runtime.

With the pinned Emscripten 7.0.1 SDK, run the fast source/macro fixture. It creates and removes
its own external cache and isolated `EM_CACHE`:

```sh
env EMSDK=/absolute/path/to/pinned-emsdk-7.0.1 \
  bash web/runtime/dependencies/path-remap-fixture-test.sh
```

To rebuild only the three OpenJPH and OpenImageIO archives (not the three unremapped recipes
above), create a new private cache root, copy the accepted
dependency sysroot into it, and run the two pinned recipes in dependency order. The OpenJPH recipe
produces `libopenjph.a`; the OpenImageIO recipe produces `libOpenImageIO.a` and
`libOpenImageIO_Util.a`. `ACCEPTED_SYSROOT` must identify the exact verified sysroot used for the
current runtime. Keep its original tree immutable.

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

Retain those output hashes and the exact source archive hashes from
`$CACHE/dependency-archive-sha256.txt` as new private build provenance. Recreate dependent
sysroot, runtime, and source-freeze receipts through their owning producers before running the full
runtime verifier. Never edit accepted archives or receipts in place.
