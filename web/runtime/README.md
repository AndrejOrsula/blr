# Exact-pin Blender WebAssembly runtime build

This directory contains the source-build recipe for the headless Blender WebAssembly
runtime used by `web/bridge`. It targets Blender 5.3.0 at
`02f0899d78e374b63e7181d9061e1f7ab03419cc`, Emscripten 7.0.1, CPython 3.13.18, Rust
`nightly-2026-11-24`, and Node v24.19.0. The reviewed Blender patch and source/toolchain
identities live in `pins.json`, the only place that names the Blender revision, the patch file
and the CPython version: the headless and GUI scripts read them from it. The dependency archive
hashes and staged runtime asset lock are checked before configure.

## GUI request transport

The GUI runtime is a separate long-lived consumer. Keep the headless v1 runner and its transient
scene cleanup unchanged. The browser controller owns a bounded FIFO of at most eight plain JSON
requests, with one request in flight. It publishes a request to legacy MEMFS by writing a bounded
temporary file and renaming it into the request directory. Create command JSON and Python source use
their own bounded, atomically published sidecars so request envelopes stay small. A `bpy.app.timers`
callback in `web/runtime/gui/session_driver.py` polls and consumes one request at a time on
Blender's Python owner thread; it dispatches Rust scene creation, real `bpy` Python execution,
snapshot, or reset through the built-ins. Results are written through a temporary file and rename,
then read by the browser controller. No Python or Rust object crosses a thread boundary.

Document replacement is a recoverable transport lifecycle. `load_pre` invalidates the Rust lease,
marks the document unavailable, and emits `document-invalidated`. The driver must not dispatch any
request while the document is unavailable; it discards a request left pending across the load and
publishes its correlated stale result. `load_post` emits `document-ready` only after timer
registration succeeds, Blender/Rust/WebGPU identity is reverified, and the lease is confirmed
clear. The browser rejects queued requests from the old document, drains any dispatched stale
result without applying it, keeps `ready` false until `document-ready`, then resumes the same frame
with no active lease. A failed registration or identity check is fatal and never emits recovery. A
failure after `load_pre` is fatal too, as is a failed lease invalidation inside `load_pre`.
Blender's `load_post_fail` emits `fatal` and leaves the document unavailable. The old lease is not
restored, the driver stops, and recovery needs a new runtime.

Requests have strictly increasing integer IDs and four operations: `create`, `run_python`,
`snapshot`, and `reset`. Create accepts at most 256 KiB of scene JSON; `run_python` accepts at most
256 KiB of Python source. Both sidecars are atomically published and consumed by the owner-thread
driver. Python execution uses Blender's current `bpy` session and the same bridge-owned replacement
lease as Rust scene creation; source bounds do not sandbox arbitrary Python side effects. A result
may contain at most 32 MiB of scene JSON plus its small envelope. The driver and controller reject
duplicate JSON keys, unsupported fields, malformed envelopes, stale or duplicate IDs, and
unsupported operations. The bridge owns scene validation and identity safety. Its
`GuiRuntimeUncertainError` distinguishes poisoned or
uncertain cleanup from safe preflight errors such as refusing a reset in Edit Mode. A successful
bridge call with an invalid result is fatal because the transport cannot prove lease ownership or
cleanup. Fatal responses stop owner-thread dispatch, clear the browser lease, and leave the editor
mounted until explicit close; the last validated scene is exposed only as a stale GLB fallback.
Caller deadlines are finite. Aborting a queued request removes
it before publication; aborting after dispatch reports cancellation to the caller while the owner
thread finishes the synchronous request and its correlated result is drained under a finite drain
deadline. A later reset remains
an explicit owner-thread operation. Ordinary UI mode changes retain the GUI frame and edits; only
explicit exit or unrecoverable corruption disposes the runtime.

The Emscripten threading premise passed a minimal actual-Chrome probe recorded on 6.0.1 (the
current pin is 7.0.1):
browser-main-thread `Module.FS.writeFile` plus rename was observed by a `PROXY_TO_PTHREAD` C thread,
and its file write plus rename was read back on the browser main thread. The probe used `-pthread`,
`-sPROXY_TO_PTHREAD=1`, and `-sFORCE_FILESYSTEM=1`, with an isolated `EM_CACHE`; it does not
qualify the Blender GUI runtime. Preserve `FS`, `ccall`, and `cwrap` exports and the GUI build's
filesystem settings. The browser GUI loader and owner-thread driver are maintained separately at
`web/site/gui-frame.js` and `web/runtime/gui/session_driver.py`.

The GUI loader checks that `navigator.gpu` is available before loading the runtime. Native startup
requests the adapter and device in Blender's proxied owner pthread, assigns that realm's
`Module.preinitializedWebGPUDevice`, then resumes Blender initialization. In the 6.0.1 build,
Emdawn's `emscripten_webgpu_get_device()` imports this local property; it does not request a device,
and a
parent-realm `GPUDevice` cannot be passed through pthread structured cloning. This gate avoids
creating devices for unused pool workers and must report acquisition failure and later device loss
through the runtime's fatal callback. The browser frame keeps the editor mounted after that error
until explicit close.

All source, cache, sysroot, build, receipt, and output roots are explicit. Keep them outside the repository and use new absent build/output paths. The dependency verifier, the GUI entrypoints and every script that sources `path_guard.sh` (which includes the headless recipes `acquire-blender-source.sh`, `python/build-cpython.sh`, `build-host-shader-tool.sh`, `configure-blender.sh` and `build-blender.sh`) set `umask 077` before creating source, cache, build, and receipt files, so private source and local outputs are owner-readable. Pinned global toolchains and already-built sysroots remain read-only inputs. The cache root is marked by the acquisition script. The scripts do not install toolchains globally or remove existing build trees. The dependency sysroot is shared at `$CACHE/wasm-sysroot`: dependency recipes populate it, CPython adds its pinned system-Expat build, and the bridge consumes it. Keep this sysroot inside the marked cache root; CPython and bridge path checks enforce that ownership. Verification, bridge, and Blender builds can consume an already-built sysroot read-only after its exact receipt passes verification.

## Build order

Set absolute roots for the source checkout, private cache, emsdk checkout, Rust toolchain, staged
asset root, and isolated Emscripten cache. `SOURCE`, `CACHE`, `RUST`, `EM_CACHE`, and the pinned
SDK must resolve to disjoint external paths. `EM_CACHE` must already be an existing writable
directory. The dependency, full CPython, bridge, configure, and Blender build entrypoints use that
same `EM_CACHE` environment value; SDK activation may rewrite `EM_CACHE`, so each compiler entry
reselects it and verifies `em-config CACHE` before compiler work. CPython `--native-only` does not
invoke Emscripten or require this cache. The SDK and its accepted content hashes remain read-only.
The pinned emsdk and Rust toolchain must already be available at their exact recorded revisions.
Install the Rust toolchain with `rustup toolchain install nightly-2026-11-24 --profile minimal --component rust-src --component llvm-tools` and set `RUST` to its toolchain directory
(`$RUSTUP_HOME/toolchains/nightly-2026-11-24-x86_64-unknown-linux-gnu`); adding components that
install only executables, such as `clippy`, `rustfmt` or `miri`, keeps the pins. The `lib/` and
`lib/rustlib/` tree pins exclude rustup's installation records (`components`, `manifest-*`,
`multirust-channel-manifest.toml`, `multirust-config.toml`, `rust-installer-version`), which list
the installed components in install order and are read by no build, and they hash modes
independently of the installing umask. A fresh install with that command reproduces both pins.

The upstream emsdk procedure reproduces the pinned SDK in a new external directory: its release
identity, tool hashes and activation file match `pins.json`. The `upstream/` and `node/` tree pins
use the distribution hash of `tree_sha256(..., distribution=True)` in `verify-dependencies.py`: it
skips `__pycache__` directories, because every `emcc` run writes Python bytecode into the SDK, and
records each entry as mode 755 or 644 from its owner-execute bit, so the installer's umask does not
change the hash. A world-writable SDK entry is rejected. A skipped `__pycache__` must be a real
directory of regular files; a symlinked cache, or a link or subdirectory inside one, could load
bytecode from outside the hashed tree and is rejected. Regular bytecode files are still outside
the pin, so the SDK must stay in the owner-private cache. The `upstream/` pin also excludes
`emscripten/cache/sanity.txt`, the marker an `emcc` run without an isolated `EM_CACHE` writes into
the SDK's own cache naming the SDK's absolute path; the recipes never read that cache, and any
other entry in it still counts. On 2026-10-19 installs made under umask 077, 022 and 002 gave the
pinned hashes, including one that had already run builds. The `upstream/` pin was re-recorded on
2026-10-29 after it had been taken from an SDK carrying such a marker: a fresh install and that SDK
now hash the same. Keep `EM_CACHE` on the isolated cache so installation and activation leave the
SDK's own cache untouched; the dependency verifier remains the acceptance check.

```sh
git clone https://github.com/emscripten-core/emsdk.git "$EMSDK"
git -C "$EMSDK" checkout a7c808831a666cc903fedb906c171a718cd97341
EM_CACHE="$EM_CACHE" "$EMSDK/emsdk" install 7.0.1
EM_CACHE="$EM_CACHE" "$EMSDK/emsdk" activate 7.0.1
```

Acquire and patch a clean Blender checkout. The acquisition script checks the commit, patch bytes, exact tracked diff hash, exact changed-path set, and reverse applicability. The tracked-diff digest is computed from `git diff --binary --full-index HEAD`, so object-name abbreviation settings and the checkout's object inventory cannot change the digest. It hydrates only `release/datafiles/startup.blend`, which Blender CMake requires, and the Git LFS files below `release/datafiles/colormanagement/`, whose four ICC profiles are runtime assets, into the private cache, checks each payload against its pointer and lists them in the receipt; unrelated test LFS objects are not needed.
Both local and remote mirrors supply a depth-one checkout so Blender can read the pinned commit
when it generates build information. Before creating cache output or contacting Git, the script
validates that the optional receipt is an
absolute, absent path resolving outside both the checkout and the requested source directory.
Receipt files inside the permitted external cache remain supported. The local boundary fixture
can be run with `bash web/runtime/acquire-blender-source-receipt-fixture-test.sh`.

```sh
web/runtime/acquire-blender-source.sh \
  --source-dir "$SOURCE" \
  --cache-root "$CACHE" \
  --receipt "$CACHE/blender-source-receipt.json"
```

Create a new external sysroot and build its pinned archives, then build CPython with system Expat. Both use at most four jobs. Existing validated sysroots can be supplied instead of rebuilt, but must pass the full verifier.

The [dependency recipes](dependencies/README.md) built through `em_cmake` remap compiler-visible
cache paths; Brotli, Pystring and zlib use plain flags and are not remapped. The
[CPython recipe](python/README.md) uses `/assets` as its runtime prefix, installs through a private
staging directory and normalizes generated configuration paths before copying into the sysroot.
Its fast fixtures run in the source gate; actual Wasm archive, prefix, import and Blender startup
checks remain required when qualifying rebuilt inputs. GUI shader producer and consumer remaps
are described in the separate [shader dependency recipe](gui/dependencies/README.md).

```sh
EM_CACHE="$EM_CACHE" web/runtime/build-dependencies.sh \
  --cache-root "$CACHE" --emsdk "$EMSDK" \
  --sysroot "$CACHE/wasm-sysroot" --jobs 4
EM_CACHE="$EM_CACHE" web/runtime/python/build-cpython.sh \
  --cache-root "$CACHE" --emsdk "$EMSDK" \
  --sysroot "$CACHE/wasm-sysroot" --jobs 4
```

A cold dependency and CPython build reproduces the pinned `libpython3.13.a`, `libexpat.a`,
`pyconfig.h` and sysroot tree. On 2026-10-19 two fresh builds under different cache roots produced
identical bytes for all three and the same `sysroot_tree_sha256`. libjpeg-turbo embeds a `BUILD`
date in `lib/libjpeg.a` and defaults it to the configure date, so `build_jpeg.sh` fixes it to the
pinned sysroot's value; on 2026-10-29 a cold build in a new cache root reproduced the pinned
`sysroot_tree_sha256`. The sysroot pin hashes the tree with its physical path replaced by
`/assets`, because the dependency pkg-config and CMake files name that path (see the
[CPython recipe](python/README.md)). Only the sysroot's own current path is neutralized, so a
sysroot copied to another path still names its original one and fails the pin: build a new one, or
consume an existing one in place. Tree hashing visits sibling directories in
lexical order before descending, so identical trees hash the same regardless of filesystem
enumeration order. The digest still verifies every entry's path, type, mode, size, contents or link
text.

Stage the headless asset root once the patched Blender 5.3.0 checkout and CPython 3.13 sysroot exist.
`stage-runtime-assets.py` copies exactly the rows of `runtime-assets.lock.tsv`: `5.3/scripts/`,
`5.3/datafiles/` and `5.3/COPYING` from the checkout's `scripts/`, `release/datafiles/` and
`COPYING`, and `lib/python3.13/` from the sysroot. The reviewed whitelist retains the selected
Blender scripts and datafiles, follows the current OCIO ICC profile references (including
`srgb_rec709_display.icc`), and excludes the removed `_animsys_refactor.py` and unreferenced
`g26_xyzd65_display.icc`. It checks each source file's size and SHA-256 against the lock and writes
the canonical `MANIFEST.json` beside `root/`. It refuses an existing output, a lock whose hash
differs from `pins.json` and a manifest whose hash differs from the pin, runs the dependency
verifier's asset check on the staged tree and publishes it with one no-replace rename. `$ASSET_ROOT`
is the published `root/`, which the headless build reads; GUI asset staging reads the output
directory with its `MANIFEST.json`. A lock row whose checkout file is still a Git LFS pointer fails
with a message naming the acquisition script. The source gate runs
`web/runtime/stage-runtime-assets-fixture-test.py`.

```sh
web/runtime/stage-runtime-assets.py \
  --blender-source "$SOURCE" --sysroot "$CACHE/wasm-sysroot" \
  --output "$CACHE/runtime-assets"
```

Build the native shader generator in the pinned GCC 14.4 environment from the [`bpy-build` stage](../../Dockerfile#L28) of the root Dockerfile. That stage sets `CXX=g++-14`; the producer resolves that command through `PATH` and verifies its canonical path, version and digest. Blender 5.3's shader tool uses C++20 ranges support unavailable in GCC 11, which remains pinned for the native CPython producer. Its receipt also binds the source revision, producer script and pinned executable digest; the consumer checks those fields without requiring GCC 14 to be installed. `web/runtime/host-shader-tool-receipt-fixture-test.py` checks rejection of altered identities and artifact bytes. The bridge build fetches both the locked bridge crates and the locked Rust `library/Cargo.lock` dependencies required by `-Z build-std=std,panic_abort`. It uses a private `CARGO_HOME` and target directory. Use a new `--build-id` after changing production Rust inputs; use `--resume` only for the same explicitly owned incomplete private build.

The bridge recipe supplies its own encoded Rust flags, preserving paths with spaces and replacing
inherited plain or encoded flags. It remaps workspace, cache and Rust toolchain paths to `/blr`,
`/build` and `/rust`, respectively, so diagnostics in the archive do not retain private build roots.
The build-script digest in the receipt binds this configuration. The production source closure also
includes `web/bridge/build.rs`: Cargo reads it while building the bridge even when the recipe unsets
`BLR_SYS_EMBED_NOPIE`, so its bytes must invalidate the bridge receipt. The source gate exercises
the space-path and inherited-flag regression; artifact qualification must additionally inspect the
actual raw and decompressed runtime bytes before publication.

```sh
web/runtime/build-host-shader-tool.sh --source-dir "$SOURCE" --output "$CACHE/shader-tool"
EM_CACHE="$EM_CACHE" web/runtime/build-bridge-staticlib.sh \
  --cache-root "$CACHE" --emsdk "$EMSDK" --rust-root "$RUST" \
  --sysroot "$SYSROOT" --jobs 4 --build-id frozen
```

`verify-dependencies.sh` verifies the exact Blender patch state, emsdk and LLVM trees, Rust toolchain and rustlib tree (rustup's installation records excluded), CPython build receipt, wasm32 sysroot archives, staged asset bytes and full enumeration, bridge archive and source receipt, and host shader tool receipt. Configure runs this verifier before generating a CMake build tree. The headless preset forces every preset-owned cache option on both new configure and reconfigure; the build gate checks those cached values again before compilation.

Configure's linker flags pass `-sINCOMING_MODULE_JS_API` with exactly the `Module` keys `web/site/runtime-frame.js` supplies, including `wasmBinary`; `build-blender.sh` checks the cached value and `web/tests/runtime-module-api.test.mjs` keeps the frame and the recipe in step.

Use `--reconfigure` to refresh a private CMake tree at the same Blender source and SDK paths. CMake retains its original C and C++ compiler paths even when its toolchain file changes. Start a new build tree when moving the SDK. Reconfiguration first verifies the inputs and the source path. It also replaces stale CMake Node emulator entries with the exact verified SDK Node. When the requested sysroot differs from the root the cache records in `CMAKE_PREFIX_PATH` and `CMAKE_FIND_ROOT_PATH`, `reconfigure-sysroot-cache.py` then removes every cache entry whose value names a path under the old root, such as found package directories, archives and compiler or linker flags, so CMake finds them again under the new root; a cache that records no root is rejected. The GUI recipe's `configure-gui.sh --reuse-build-dir` runs the same eviction on its reused build tree before reconfiguring.

Pass an existing writable isolated Emscripten cache with `--em-cache` or set `EM_CACHE`. One must be present before configure activates the SDK; there is no SDK-default fallback. The recipe rejects a missing cache or one that overlaps the SDK cache before SDK activation, avoiding writes to the pinned SDK cache. Configure activates the exact SDK, explicitly selects that SDK's `.emscripten` through `EM_CONFIG`, restores the selected cache, and requires `em-config CACHE` to resolve to it before invoking a compiler or CMake. The strict dependency verifier's compiler probe uses the same selected configuration. Its `emcc --version` probe uses a fresh temporary `EM_CACHE`, leaves Emscripten sanity checks enabled, and removes the temporary cache after success or failure; it leaves the caller environment and pinned SDK cache unchanged. If the system temporary directory is inside the pinned SDK, the verifier stops before running the probe. The selected cache is recorded in CMake metadata and reused by `build-blender.sh`, which reactivates the exact SDK, reselects its `.emscripten`, and repeats the cache assertion. Keep the private cache separate from the SDK's own cache and every other build input; the pinned SDK remains read-only.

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

Build at most four jobs. The output directory must be absent and external. The builder checks that
both cached Node executable entries resolve to the exact verified SDK Node and puts that Node first
on `PATH` while compiling; generated `#!/usr/bin/env node` recipes therefore use the pinned
runtime even when the host has an older Node. The builder reads the
selected Emscripten cache from CMake metadata, activates the pinned SDK, restores and verifies
that cache before compiler work, then reruns the strict dependency verifier against the source,
CMake roots, bridge archive and receipt, host shader tool, native Python receipt, runtime assets,
emsdk, Rust toolchain, sysroot, and selected cache. The builder checks for nonempty JavaScript
and Wasm outputs, compresses the Wasm with pinned emsdk Node v24.19.0 and zlib (level 9,
`mtime=0`), and compresses twice to assert byte identity. `runtime-input.json` records exact byte
counts and SHA-256 values for all three runtime files plus the Node/zlib versions, options,
command, and raw/compressed Wasm hashes. A sibling `$RUNTIME_INPUT.build-receipt.json` binds
those outputs, the builder script hash, Blender revision, patch diff, bridge archive, selected
Emscripten cache path, and pre-build verification receipt.

```sh
web/runtime/build-blender.sh \
  --build-dir "$BUILD" --output-dir "$RUNTIME_INPUT" \
  --emsdk "$EMSDK" --jobs 4
```

Pass `$RUNTIME_INPUT` to `web/build/assemble.mjs` as `--runtime-input`. Assembly checks the pinned compression attestation, verifies that gzip expands to the exact raw Wasm bytes, and copies the supplied gzip bytes; it does not recompress Wasm.

## Qualification boundary

The headless Blender 5.3.0 build linked the Rust bridge and verified 808 runtime assets and 29 Wasm archives. A local headless Chrome 153 consumer loaded the build with CPython 3.13.18, returned one cube with 8 vertices and 12 triangles, and exited cleanly. The consumer used a copy of the runtime frame with its Blender identity and asset paths set to 5.3. The deployed frame and GUI retain their recorded Blender 5.2.2 artifacts.
