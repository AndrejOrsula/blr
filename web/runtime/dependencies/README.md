# Ordinary dependency path remapping

`scripts/dep_common.sh` appends an Emscripten `-ffile-prefix-map` to the C and C++ flags that its
`em_cmake` helper passes to CMake dependency builds. It maps the owned runtime cache root to
`/blr-runtime`, covering the dependency source, build, and sysroot paths while preserving recipe
and caller flags. The root is quoted for CMake's command-line parsing, including cache paths
containing spaces. No unverified SDK or external path is mapped.

Three recipes do not use `em_cmake` and pass the plain, unremapped `WASM_CFLAGS` /
`WASM_CXXFLAGS`: `build_brotli.sh` (direct `emcmake cmake`), `build_pystring.sh` (direct `em++`)
and `build_zlib.sh` (`emconfigure`). Their archives may record cache-root paths; no binary path
leak has been shown, but neither has their remapping. Changing them changes
production source and requires rebuilding and re-qualifying the dependent sysroot and runtime.

With the pinned Emscripten 6.0.13 SDK, run the fast source/macro fixture. It creates and removes
its own external cache and isolated `EM_CACHE`:

```sh
env EMSDK=/absolute/path/to/pinned-emsdk-6.0.13 \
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
EMSDK=/absolute/path/to/pinned-emsdk-6.0.13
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
