# Private browser GUI build recipe

This draft builds the long-lived browser editor. The maintained headless recipe in `web/runtime/`
provides its geometry fallback.

## Current candidate inputs

The current runtime pins Blender 5.3.0 `02f0899d78e374b63e7181d9061e1f7ab03419cc`, CPython 3.13.18,
Emscripten 7.0.1, Rust `nightly-2026-11-24` and Node v24.19.0. The emdawnwebgpu port is
`v20261105.214757`. Shader candidates are shaderc v2026.4 and Dawn/Tint
`01940842b667a7812d0e4ca0ef4367fbec294241`. Toolchain and port/compression pins are in `../pins.json`,
shader pins in `dependencies/pins.json`. The 63-archive shader closure and Node smoke passed. Blender
GUI linking is unverified.

No GUI source freeze exists for Blender 5.3.0. The 5.2.2 freeze/bridge is incompatible with current `blr`,
which requires 5.3.0. SDK and shader checks do not verify GUI build or browser behavior.

## Last verified source and build inputs

The last frozen GUI build used Blender 5.2.2 `d13f752e3b9c4f8c261cda552b1021f8bcc0382c`, CPython 3.13.17,
Emscripten 6.0.13 (emsdk source `35659964bc2762fffec0d257997fb61475f765b7`, resolved SDK
`eb132757325583b787fe9414b09afea9442b72ad`), Rust `nightly-2026-10-21` and Node v24.19.0. These
pins accept Blender 5.2.2. Shaders were shaderc v2024.4 and Dawn/Tint
`31e25af254ab572c77054edec4946d2244e184dd`. Frozen IDs
`a589741852f6db9303b210c5c904f34d937123b3cd277579b628a347c0c89a06` and
`6bb1d5ab99dbde2d33f2cfa858bf1f709d526bc64b9ec4edf89c8a1e8a65405a` have GUI receipts bound to
those source bytes and versions.

Verify the old package identity (this does not rebuild tools, dependencies, caches or outputs, or test
the browser):

```sh
git worktree add --detach /tmp/blr-gui-522 120acba161db930be55f2a7f31a02cda787c9f2e
cd /tmp/blr-gui-522
PACKAGE="$PWD/web/runtime/gui/private-source/a589741852f6db9303b210c5c904f34d937123b3cd277579b628a347c0c89a06"
python3 web/runtime/gui/verify-source-freeze.py \
  --draft-receipt "$PACKAGE/source-draft-receipt.json" \
  --freeze-receipt "$PACKAGE/source-freeze-receipt.json" \
  --patch "$PACKAGE/blender-gui-draft.patch" \
  --runtime-manifest "$PACKAGE/MANIFEST.gui.json"
```

This checks identity only. New work needs pins and a freeze for the same Blender revision.

Historical freeze `private-source/af3d7898266872584359b7f9a7c9f29377830fa7fce8e8ee01f0e9369f06dca7/` passed a cold build. `private-source/c59cde7cd70acd15a6071434a55d406c4e822771babda286456303b2c2a4b74d/` failed. They apply only to recorded inputs. Bridge, assets and GUI source have changed. Regenerate current receipts before use.

`prepare-gui-source.py` packages an exact-base candidate as a binary patch, changed-source inventory
and draft receipt. Provide reviewed `blr-blender-gui-source-allowlist-v1` JSON (`paths` byte-sorted)
and the GUI additions manifest. It includes tracked and deterministic no-index new-file patches,
rejects unlisted untracked paths and records LFS OIDs/sizes, not payloads. The patch includes the
headless patch. Apply once to a clean base. `acquire-gui-source.sh` fetches that base, applies the delta
and records provenance. Keep candidate, acquired and failed-build trees for review.

This alone creates `blr-runtime-gui-source-freeze-v1`, binding base revision, patch size/hash, allowlist, asset manifest, inventory and draft-receipt hashes. Acquisition/configure verify each binding. Changed inputs need a new package and freeze. The fixed status is `source frozen for build verification; browser qualification separate`. It confirms the source freeze, not the build, browser pixels, editing or export. Keep the draft receipt.

Retain patch, inventory, allowlist, additions manifest and receipts under
`private-source/<freeze-id>/`, named by the lowercase SHA-256 of `source-freeze-receipt.json`. Keep
hydrated LFS payloads out. Receipts retain verified OIDs, sizes and hashes. These private records are
not a complete Blender source distribution.

Keep inputs and outputs in disjoint external paths. Acquisition uses `.blr-gui-cache-v1`. `EM_CACHE`
is a separate writable SDK cache. Configure/build select `.emscripten` and verify `em-config CACHE`.
Keep the SDK read-only. Both CMake Node entries must resolve to the verified SDK Node first on `PATH`.
Reconfigure only with an ownership receipt. Scripts do not clean.

Build in this order:

1. `stage-gui-assets.py` verifies Git/LFS identity and headless-manifest overlap, copies
   `session_driver.py` and records five pinned keyconfig presets/modules. Configure/build verify both
   asset trees under `/assets`.

1. Generate a draft patch/receipt from the candidate, reviewed source allowlist and additions manifest.
   The inventory records LFS OIDs/sizes, not payloads.

1. Acquire a clean exact-base checkout with the full candidate delta in a new private source tree.

1. `hydrate-compiled-lfs.py` hydrates 195 data-compiler LFS paths and records OID, size and hash.
   Configure requires its receipt.

1. Build the bridge with pinned SDK/Rust, CPython-native receipt and wasm32 sysroot. Its receipt binds
   archive, script and source. The GUI attestation binds receipt, SDK, Rust and cache adapter. Use a
   separate private bridge cache. Headless shares its archive/receipt.

   ```sh
   web/runtime/gui/build-gui-bridge.sh --cache-root "$CACHE" --emsdk "$EMSDK" \
     --rust-root "$RUST" --sysroot "$CACHE/wasm-sysroot" \
     --bridge-em-cache /absolute/path/to/new-bridge-em-cache --build-id "$ID"
   ```

1. Supply dependency root, shaderc/Tint receipts and 63 archives. The verifier checks four uncombined
   shaderc/glslang, 48 Tint, nine Abseil and two matching SPIRV-Tools archives. It rejects
   `shaderc_combined`. See the [shader recipe](dependencies/README.md) for acquisition/order. Shader
   Wasm smoke does not verify the GUI.

1. Run `configure-gui.sh`. `build-gui.sh` rechecks receipts, preset cache and creator link flags. Set `--jobs`. `--reuse-build-dir` requires the same source. Changed sysroots evict old-root cache
   entries.

Configure passes shader `-ffile-prefix-map` as `BLR_SHADER_PATH_REMAP_FLAG`. Configure/build verify one
occurrence in effective flags and the generated header. Fixtures: `python3 buildinfo-path-remap-fixture-test.py <candidate-source>`
and `python3 dependencies/path-remap-fixture-test.py --guard-only`.

The preset enables `WITH_GHOST_WEB` and `WITH_WEBGPU_BACKEND`. Headless, SDL, X11, Wayland, OpenGL
and Vulkan are disabled. Link settings keep pthreads, `PROXY_TO_PTHREAD`, 16 MiB main/4 MiB worker
stacks, `EXIT_RUNTIME=0`, OffscreenCanvas transfer to `#canvas`, strict undefined symbols and legacy
MEMFS. Exports remain `FS`, `ccall`, `cwrap` and `ENV`. Configure passes `-sDEFAULT_TO_CXX` because
Emscripten 6.0.13's emdawnwebgpu port rejects `emcc`-driven links, including CMake `check_symbol_exists` probes such as Blender's Freetype Brotli check. It also passes
`-sINCOMING_MODULE_JS_API` with exactly the `Module` keys in `gui-frame.js`. Emscripten 6.0.13 no longer reads `wasmBinary` by default.
`web/tests/runtime-module-api.test.mjs` checks the frame and both recipes. Startup selects WebGPU and
staged system datafiles, scripts and the GUI session driver.

The output contains exactly `blender.js`, `blender.wasm`, `blender.wasm.gz` and
`runtime-input.json`. The `blr-runtime-input-v1` record raw-Wasm size/SHA-256 and a pinned SDK Node/zlib gzip attestation.
Gzip uses level 9 and `mtime=0`, is recomputed twice for byte equality and stays under 100 MiB for the
artifact branch. `<output-dir>.build-receipt.json` binds draft/acquisition receipts, source inventory,
bridge/attestation, staged assets, ordered archive hashes, configure receipt, build log, script and
outputs. Assembly publishes JavaScript and compressed Wasm, checking gzip against raw-Wasm metadata.

Keep source, SDK, sysroot, bridge, dependency, asset and receipt inputs fixed and exclusively owned
throughout configure/build. Hash checks can miss an edit reverted between checkpoints. The runtime is
outside the service-worker cache for its first release. A successful receipt records bytes/provenance,
not browser pixels, editing or export. Those require visible interactive browser evidence. Do not call
the private patch/artifact a complete Blender source distribution.

## GUI document lifecycle

The session driver keeps lifecycle handlers across file loads. On Blender's owner thread, `load_pre`
invalidates the Rust lease. `load_post` resumes only after timer registration and Blender/runtime
identity checks succeed. `load_post_fail` is fatal: the lease is invalid and the failed replacement
leaves document state untrusted. Registration is idempotent and preserves callback identities across
successful and failed loads.

Browser startup sets `bpy.context.preferences.filepaths.file_preview_type` to `NONE` before the driver
runs. Saved `.blend` files omit generated thumbnails but retain scene contents. The setting persists
across loads to avoid the unsupported preview path.

## Private attribution and license provenance

Blender is GPL-2.0-or-later. The GUI backport uses HeyPuter fork commit
`6b031d3d41c392883e3c495aa72343e10d15b43d` and wrapper commit
`f8f811929f8a5bc218e04944cf2dff25eeeccbf3`. Redistribution needs attribution and applicable notices.
Emscripten supplies pinned `emdawnwebgpu`. Shaderc, glslang, Tint/Dawn, SPIRV-Headers, SPIRV-Tools
and Abseil retain upstream licenses/notices. Keep their receipts and notice set with private build
records. This recipe does not establish release licensing or source completeness.
