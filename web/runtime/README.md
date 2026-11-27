# Blender WebAssembly runtime build

This is the source-build recipe for the headless Blender WebAssembly runtime used by
`web/bridge`. It pins Blender 5.3.0 `02f0899d78e374b63e7181d9061e1f7ab03419cc`, Emscripten 7.0.1,
CPython 3.13.18, Rust `nightly-2026-11-24`, and Node v24.19.0. `pins.json` alone names the Blender
revision, patch file and CPython version. Headless and GUI scripts read them there. Configure checks
dependency archive hashes and the staged runtime asset lock.

## GUI request transport

Headless v1 is transient; the GUI keeps a long-lived session. Its FIFO holds at most eight plain JSON
requests, with one in flight. The browser controller atomically writes request files in legacy MEMFS;
create JSON and Python source use separate sidecars. `web/runtime/gui/session_driver.py` handles
`create`, `run_python`, `snapshot` and `reset` on Blender's owner thread. IDs increase strictly;
create/Python inputs are limited to 256 KiB,
and scene results to 32 MiB plus an envelope. The driver and controller reject duplicate keys,
unsupported fields, malformed envelopes and stale/repeated IDs. The bridge validates scenes and
protects object identity.
Python runs trusted `bpy` code without a sandbox.

Loading a document invalidates the Rust lease. The driver waits for `load_post`, timer registration,
identity checks and a clear lease before resuming. Stale results are discarded. Registration, identity,
lease or result-validation failures are fatal; the lease stays invalid and recovery needs a new runtime.
Cancellation removes a request only before dispatch. After dispatch, it reports cancellation while
work finishes on Blender's owner thread and drains by a finite deadline. Uncertain cleanup and invalid
results are fatal; the frame stays mounted until close and shows only the last validated scene as stale
GLB. Safe preflight refusals do not poison cleanup. Explicit exit or unrecoverable
corruption disposes the runtime. The [GUI guide](gui/README.md) covers its build and lifecycle checks.

The GUI exports `FS`, `ccall` and `cwrap`, and acquires WebGPU in Blender's proxied owner pthread.
The filesystem probe passed on Emscripten 6.0.1; the current build pin is 7.0.1. It used
`-pthread`, `-sPROXY_TO_PTHREAD=1`, `-sFORCE_FILESYSTEM=1` and isolated `EM_CACHE`, but did not test
Blender GUI behavior. Device acquisition failure or loss triggers the fatal callback.

Use disjoint external source, cache, sysroot, build, receipt and output roots; build/output paths must
not exist. Entrypoints set `umask 077`, mark owned caches and do not install global tools or remove
existing trees. Keep pinned tools read-only and `$CACHE/wasm-sysroot` inside its marked cache.
CPython and bridge enforce this; verified sysroots may be read-only.

## Build order

Use absolute, disjoint external roots for `SOURCE`, `CACHE`, `RUST`, SDK, assets and writable `EM_CACHE`.
Compiler entrypoints reselect the cache after SDK activation and verify `em-config CACHE`.
`--native-only` CPython needs no cache. Keep SDK and accepted hashes read-only. Install pinned Rust:

```sh
rustup toolchain install nightly-2026-11-24 --profile minimal --component rust-src --component llvm-tools
```

Set `RUST` to `$RUSTUP_HOME/toolchains/nightly-2026-11-24-x86_64-unknown-linux-gnu`. Tree pins ignore
rustup records and hash modes, so extra executable-only components do not affect them.

Install the pinned emsdk in a new external directory. Verification normalizes modes, excludes only
`__pycache__` and `emscripten/cache/sanity.txt`, and rejects unsafe skipped entries. Keep the SDK
owner-private and `EM_CACHE` isolated during install, activation and builds.

```sh
git clone https://github.com/emscripten-core/emsdk.git "$EMSDK"
git -C "$EMSDK" checkout a7c808831a666cc903fedb906c171a718cd97341
EM_CACHE="$EM_CACHE" "$EMSDK/emsdk" install 7.0.1
EM_CACHE="$EM_CACHE" "$EMSDK/emsdk" activate 7.0.1
```

Acquire and patch clean Blender source. The script verifies revision, patch, tracked diff, changed
paths and reverse applicability. It hydrates only `startup.blend` and four pinned ICC LFS files. Use
depth one for build metadata and an absent external receipt path. Check with
`bash web/runtime/acquire-blender-source-receipt-fixture-test.sh`.

```sh
web/runtime/acquire-blender-source.sh \
  --source-dir "$SOURCE" \
  --cache-root "$CACHE" \
  --receipt "$CACHE/blender-source-receipt.json"
```

Build a new sysroot and CPython with system Expat (up to four jobs), or reuse a verified sysroot.
The [dependency recipes](dependencies/README.md) remap `em_cmake` cache paths; Brotli, Pystring and
zlib bypass that helper. The [CPython recipe](python/README.md) stages `/assets` and normalizes paths.
Fixtures cover both recipes. Rebuilt inputs still need archive, prefix, import and Blender-startup
checks. GUI shader remaps are in the [shader dependency recipe](gui/dependencies/README.md).

```sh
EM_CACHE="$EM_CACHE" web/runtime/build-dependencies.sh \
  --cache-root "$CACHE" --emsdk "$EMSDK" \
  --sysroot "$CACHE/wasm-sysroot" --jobs 4
EM_CACHE="$EM_CACHE" web/runtime/python/build-cpython.sh \
  --cache-root "$CACHE" --emsdk "$EMSDK" \
  --sysroot "$CACHE/wasm-sysroot" --jobs 4
```

Cold builds matched pinned archive, header and sysroot hashes across caches. `build_jpeg.sh` fixes
libjpeg's build date; the [CPython guide](python/README.md) covers `/assets` relocation failures.

After source/sysroot acquisition, the stager hash-checks and publishes locked Blender 5.3 scripts,
datafiles, license and Python assets. It rejects existing output and pin/manifest mismatches. Use
`$ASSET_ROOT` for `root/`. Remaining LFS pointers fail. Fixture: `web/runtime/stage-runtime-assets-fixture-test.py`.

```sh
web/runtime/stage-runtime-assets.py \
  --blender-source "$SOURCE" --sysroot "$CACHE/wasm-sysroot" \
  --output "$CACHE/runtime-assets"
```

Build the host shader generator in the [Dockerfile](../../Dockerfile) stage `bpy-build` with GCC 14.4. Native CPython uses GCC 11. Its receipt binds producer, revision
and executable (`host-shader-tool-receipt-fixture-test.py`). Bridge builds use private Cargo home/target
and locked dependencies. Use a new `--build-id` after Rust changes. Resume only the same owned
incomplete build.

The bridge replaces inherited Rust flags, supports paths with spaces, maps roots to stable prefixes
and receipts its source closure. Source fixtures cover path/flag regressions. Runtime checks compare
raw and decompressed bytes.

```sh
web/runtime/build-host-shader-tool.sh --source-dir "$SOURCE" --output "$CACHE/shader-tool"
EM_CACHE="$EM_CACHE" web/runtime/build-bridge-staticlib.sh \
  --cache-root "$CACHE" --emsdk "$EMSDK" --rust-root "$RUST" \
  --sysroot "$SYSROOT" --jobs 4 --build-id frozen
```

`verify-dependencies.sh` checks source, toolchains, CPython, sysroot, assets, bridge and shader receipts;
configure/build repeat those checks. The preset and `web/tests/runtime-module-api.test.mjs` enforce
the frame's `-sINCOMING_MODULE_JS_API` contract.

`--reconfigure` requires the same source and SDK because CMake retains compiler paths. A moved SDK
needs a new build tree. Reconfigure refreshes inputs, and sysroot changes evict old-root entries with
`reconfigure-sysroot-cache.py`. GUI `--reuse-build-dir` follows the same rule.

Pass isolated `EM_CACHE` with `--em-cache` or the environment. Configure/build select the SDK's
`.emscripten` and verify `em-config CACHE`; the verifier isolates its `emcc --version` probe.

```sh
web/runtime/configure-blender.sh \
  --source-dir "$SOURCE" --build-dir "$BUILD" --cache-root "$CACHE" \
  --emsdk "$EMSDK" --em-cache "$EM_CACHE" --sysroot "$SYSROOT" \
  --python-native "$PYTHON_NATIVE" \
  --python-native-receipt "$CACHE/python-native-receipt.json" \
  --rust-root "$RUST" --rust-staticlib "$BRIDGE_ARCHIVE" \
  --bridge-receipt "$BRIDGE_RECEIPT" --runtime-assets "$ASSET_ROOT" \
  --host-shader-tool "$HOST_SHADER_TOOL"
```

Build at most four jobs into a new external output directory. The builder verifies inputs again, selects the pinned Node and isolated Emscripten cache, then emits nonempty `blender.js`, `blender.wasm` and deterministic `blender.wasm.gz` (Node v24.19.0, zlib level 9, `mtime=0`, compressed twice for byte equality). `runtime-input.json` records sizes, hashes and compression attestation; its sibling build receipt binds outputs, Blender revision/patch, bridge, cache and pre-build verification receipt. Configure also records a SHA-256 fingerprint of the headless recipe in the CMake cache. Build checks it before compilation and includes it in the receipt; `recipe_identity.py` covers the configure/build scripts, preset, pins and verification code.

```sh
web/runtime/build-blender.sh \
  --build-dir "$BUILD" --output-dir "$RUNTIME_INPUT" \
  --emsdk "$EMSDK" --jobs 4
```

Pass `$RUNTIME_INPUT` to `web/build/assemble.mjs` as `--runtime-input`. Assembly checks the pinned
compression attestation, verifies gzip expands to the exact raw Wasm bytes and copies the supplied gzip
without recompressing it.

## Qualification boundary

The headless Blender 5.3.0 build linked the Rust bridge and verified 808 runtime assets and 29 Wasm archives. A local headless Chrome 153 consumer loaded the build with CPython 3.13.18, returned one cube with 8 vertices and 12 triangles, and exited cleanly. The consumer used a copy of the runtime frame with its Blender identity and asset paths set to 5.3. The deployed frame and GUI retain their recorded Blender 5.2.2 artifacts.
