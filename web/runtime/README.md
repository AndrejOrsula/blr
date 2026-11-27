# Blender WebAssembly runtime build

This is the source-build recipe for the headless Blender WebAssembly runtime used by
`web/bridge`. It pins Blender 5.3.0 `02f0899d78e374b63e7181d9061e1f7ab03419cc`, Emscripten 7.0.1,
CPython 3.13.18, Rust `nightly-2026-11-24`, and Node v24.19.0. `pins.json` alone names the Blender
revision, patch file and CPython version. Headless and GUI scripts read them there. Configure checks
dependency archive hashes and the staged runtime asset lock.

## GUI request transport

The GUI keeps a long-lived session. Headless v1 remains transient. The browser controller holds at
most eight plain JSON requests in a FIFO, with one in flight. It atomically publishes request files
in legacy MEMFS. Create JSON and Python source use separate sidecars. A `bpy.app.timers` callback in
`web/runtime/gui/session_driver.py` consumes one request at a time on Blender's Python owner thread,
dispatching Rust creation, `bpy` execution, snapshot or reset. Results use temp-file rename. Python and
Rust objects never cross threads.

On document replacement, `load_pre` invalidates the Rust lease, marks the document unavailable and
emits `document-invalidated`. The driver drops pending requests and returns correlated stale results.
It dispatches nothing until `load_post` registers the timer, rechecks Blender/Rust/WebGPU identity and
confirms the lease is clear, then emits `document-ready`. The browser rejects queued old-document
requests and drains dispatched stale results without applying them. It keeps `ready` false until `document-ready`, then resumes the same frame without a lease. Registration or identity failures are
fatal and never emit recovery. Failure after `load_pre` or a failed lease invalidation inside `load_pre` is fatal. `load_post_fail`
emits `fatal`. The old lease stays invalid, the driver stops and recovery requires a new runtime.

Requests have strictly increasing integer IDs and four operations: `create`, `run_python`, `snapshot` and
`reset`. Create and `run_python` accept at most 256 KiB of scene JSON or Python source. Sidecars are
atomically published. Python uses Blender's current `bpy` session and the bridge's replacement lease.
Source limits do not sandbox side effects. Results allow 32 MiB of scene JSON plus a small envelope.
The driver and controller reject duplicate keys, unsupported fields/operations, malformed envelopes
and stale or repeated IDs. The bridge validates scenes and protects identity.
`GuiRuntimeUncertainError` marks poisoned cleanup, distinct from safe preflight errors such as Edit
Mode reset refusal. Invalid results after a successful bridge call are fatal because lease ownership
and cleanup cannot be proven. Fatal responses stop dispatch, clear the lease, keep the editor mounted
until close and expose only the last validated scene as stale GLB. Deadlines are finite. Cancellation
before dispatch removes the queued request. After dispatch it reports cancellation while the owner
thread finishes and its result drains by a finite deadline. Reset remains an explicit owner-thread operation. UI mode changes
keep the frame and edits. Explicit exit or unrecoverable corruption disposes the runtime.

A minimal Chrome probe on Emscripten 6.0.1 (current pin 7.0.1) checked shared filesystem access: a
browser-thread `Module.FS.writeFile` and rename were read by a `PROXY_TO_PTHREAD` C thread, whose
own write and rename were read back on the browser thread. It used `-pthread`,
`-sPROXY_TO_PTHREAD=1`, `-sFORCE_FILESYSTEM=1` and isolated `EM_CACHE`. This does not test the
Blender GUI. Keep `FS`, `ccall` and `cwrap` exported with the GUI filesystem settings. The loader and
driver live in `web/site/gui-frame.js` and `web/runtime/gui/session_driver.py`.

The GUI loader checks `navigator.gpu` before loading. Startup requests the adapter/device in
Blender's proxied owner pthread, assigns that realm's `Module.preinitializedWebGPUDevice` and resumes
initialization. In Emscripten 6.0.1, `emscripten_webgpu_get_device()` imports this property rather than
requesting a device. Pthread structured cloning cannot pass a parent-realm `GPUDevice`. This avoids
creating devices for unused pool workers. Acquisition failure and device loss must trigger the runtime
fatal callback. The frame stays mounted until close.

Use external source, cache, sysroot, build, receipt and output roots. Build/output paths must be absent.
Entrypoints set `umask 077`, mark owned caches and never install global tools or remove existing trees.
Keep pinned tools read-only and `$CACHE/wasm-sysroot` inside its marked cache. CPython and bridge
enforce this. Verified sysroots may be read-only.

## Build order

Use absolute, disjoint external roots for `SOURCE`, `CACHE`, `RUST`, SDK, assets and writable `EM_CACHE`.
Compiler entrypoints reselect the cache after SDK activation and verify `em-config CACHE`.
`--native-only` CPython needs no cache. Keep SDK and accepted hashes read-only. Install the pinned Rust
toolchain with `rustup toolchain install nightly-2026-11-24 --profile minimal --component rust-src --component llvm-tools`. Set `RUST` to `$RUSTUP_HOME/toolchains/nightly-2026-11-24-x86_64-unknown-linux-gnu`. Tree pins ignore
rustup records and hash modes independently of umask, so extra executable-only components do not
affect them.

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

Build a new external sysroot and CPython with system Expat (up to four jobs), or reuse a fully verified
sysroot. The [dependency recipes](dependencies/README.md) using `em_cmake` remap cache paths.
Brotli, Pystring and zlib do not. The [CPython recipe](python/README.md) installs at `/assets` through private staging and normalizes
generated paths. Fixtures check these recipes. Rebuilt inputs still need archive, prefix,
import and Blender-startup checks. The [shader dependency recipe](gui/dependencies/README.md)
describes GUI remaps.

```sh
EM_CACHE="$EM_CACHE" web/runtime/build-dependencies.sh \
  --cache-root "$CACHE" --emsdk "$EMSDK" \
  --sysroot "$CACHE/wasm-sysroot" --jobs 4
EM_CACHE="$EM_CACHE" web/runtime/python/build-cpython.sh \
  --cache-root "$CACHE" --emsdk "$EMSDK" \
  --sysroot "$CACHE/wasm-sysroot" --jobs 4
```

Cold builds matched pinned archive, header and sysroot hashes across caches. `build_jpeg.sh` fixes
libjpeg's build date. The [CPython guide](python/README.md) covers `/assets` path normalization and relocation failures.

After source/sysroot acquisition, the stager hash-checks and publishes locked Blender 5.3 scripts,
datafiles, license and Python assets. It rejects existing output and pin/manifest mismatches. Use
`$ASSET_ROOT` for `root/`. Remaining LFS pointers fail. Fixture: `web/runtime/stage-runtime-assets-fixture-test.py`.

```sh
web/runtime/stage-runtime-assets.py \
  --blender-source "$SOURCE" --sysroot "$CACHE/wasm-sysroot" \
  --output "$CACHE/runtime-assets"
```

Build the host shader generator in the pinned GCC 14.4 Dockerfile `bpy-build` stage
([Dockerfile](../../Dockerfile#L28)). Native CPython uses GCC 11. Its receipt binds producer, revision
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

`verify-dependencies.sh` checks source, toolchains, CPython, sysroot, assets, bridge and shader receipts.
Configure/build repeat these checks. The preset and `web/tests/runtime-module-api.test.mjs` enforce
the frame's `-sINCOMING_MODULE_JS_API` contract.

`--reconfigure` requires the same source and SDK because CMake retains compiler paths. A moved SDK
needs a new build tree. Reconfigure refreshes inputs, and sysroot changes evict old-root entries with
`reconfigure-sysroot-cache.py`. GUI `--reuse-build-dir` follows the same rule.

Pass isolated `EM_CACHE` with `--em-cache` or the environment. Configure/build select the SDK's
`.emscripten` and verify `em-config CACHE`. The verifier isolates its `emcc --version` probe.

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
