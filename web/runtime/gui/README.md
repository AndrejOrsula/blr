# Private browser GUI build recipe

This recipe builds the long-lived browser editor. The [headless recipe](../README.md) supplies its geometry fallback.

## Current candidate inputs

Current pins: Blender 5.3.0 `02f0899d78e374b63e7181d9061e1f7ab03419cc`, CPython 3.13.18, Emscripten 7.0.1, Rust `nightly-2026-11-24`, Node v24.19.0, emdawnwebgpu `v20261105.214757`, shaderc v2026.4 and Dawn/Tint `01940842b667a7812d0e4ca0ef4367fbec294241`. Toolchain and port/compression pins are in `../pins.json`; shader pins are in `dependencies/pins.json`. Checks cover 63 shader archives and Node. Blender GUI linking is unverified.

There is no Blender 5.3.0 GUI source freeze. The frozen Blender 5.2.2 source/bridge does not match current `blr`, which requires 5.3.0. SDK and shader checks do not qualify GUI linking or browser behavior.
New work needs pins and a source freeze for the same Blender revision.

## Last verified source and build inputs

The last frozen build used Blender 5.2.2 `d13f752e3b9c4f8c261cda552b1021f8bcc0382c`, CPython 3.13.17, Emscripten 6.0.13 (emsdk source `35659964bc2762fffec0d257997fb61475f765b7`, resolved SDK `eb132757325583b787fe9414b09afea9442b72ad`), Rust `nightly-2026-10-21`, Node v24.19.0, shaderc v2024.4 and Dawn/Tint `31e25af254ab572c77054edec4946d2244e184dd`. Receipts for `a589741852f6db9303b210c5c904f34d937123b3cd277579b628a347c0c89a06` and `6bb1d5ab99dbde2d33f2cfa858bf1f709d526bc64b9ec4edf89c8a1e8a65405a` bind their exact source bytes and versions.

Verify that package's identity only; this does not rebuild inputs or test the browser:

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

The historical `af3d7898266872584359b7f9a7c9f29377830fa7fce8e8ee01f0e9369f06dca7` freeze passed a cold build; `c59cde7cd70acd15a6071434a55d406c4e822771babda286456303b2c2a4b74d` failed. Both apply only to their recorded inputs; bridge, assets and GUI source have changed. Regenerate receipts before use.

`prepare-gui-source.py` packages an exact-base candidate as a binary patch, changed-source inventory and draft receipt. Supply reviewed `blr-blender-gui-source-allowlist-v1` JSON (`paths` byte-sorted) and the GUI additions manifest. The package includes the headless patch plus tracked and deterministic no-index new-file patches; it rejects unlisted untracked paths and records LFS OIDs/sizes, not payloads. Apply it once to a clean base. `acquire-gui-source.sh` fetches that base, applies the delta and records provenance. Keep candidate, acquired and failed-build trees for review.

This creates `blr-runtime-gui-source-freeze-v1`, binding base revision, patch size/hash, allowlist, asset manifest, inventory and draft-receipt hashes. Acquisition/configure check each binding. Changed inputs need a new package and freeze. The status is `source frozen for build verification; browser qualification separate`. Keep the draft receipt. Building, rendering, editing and export need separate verification. Store patch, inventory, allowlist, additions manifest and receipts under `private-source/<freeze-id>/`, where `<freeze-id>` is the lowercase SHA-256 of `source-freeze-receipt.json`. Exclude hydrated LFS payloads; receipts retain verified OIDs, sizes and hashes. These records are not a complete Blender source distribution.

## Build

Use disjoint external paths for inputs and outputs. Acquisition uses `.blr-gui-cache-v1`; `EM_CACHE` is a separate writable SDK cache. Configure/build select `.emscripten` and verify `em-config CACHE`. Keep the SDK read-only. Both CMake Node entries must resolve to the verified SDK Node first on `PATH`. Reconfigure only with an ownership receipt. Scripts do not clean existing trees.

Build in order:

1. `stage-gui-assets.py` checks Git/LFS identity and headless-manifest overlap, copies `session_driver.py`, and records five pinned keyconfig presets/modules. Configure/build check both asset trees under `/assets`.

1. Generate the draft patch/receipt from the candidate, reviewed allowlist and additions manifest.

1. Acquire a clean exact-base checkout with the full candidate delta.

1. `hydrate-compiled-lfs.py` hydrates 195 data-compiler LFS paths and records OID, size and hash. Configure requires its receipt.

1. Build the bridge with pinned SDK/Rust, CPython-native receipt and wasm32 sysroot. Its receipt binds archive, script and source; the GUI attestation binds receipt, SDK, Rust and cache adapter. Use a separate private bridge cache. Headless shares its archive/receipt.

   ```sh
   web/runtime/gui/build-gui-bridge.sh --cache-root "$CACHE" --emsdk "$EMSDK" \
     --rust-root "$RUST" --sysroot "$CACHE/wasm-sysroot" \
     --bridge-em-cache /absolute/path/to/new-bridge-em-cache --build-id "$ID"
   ```

1. Build shader dependencies and receipts. Supply the dependency root and 63 ordered archives. Verification checks four separate shaderc/glslang, 48 Tint, nine Abseil and two matching SPIRV-Tools archives; it rejects `shaderc_combined`. Follow the [shader recipe](dependencies/README.md) for acquisition and ordering. Its Wasm probe does not qualify the GUI.

1. Run `configure-gui.sh` with explicit inputs; `build-gui.sh` rechecks receipts, preset cache and creator link flags. Set `--jobs`. `--reuse-build-dir` requires the same source; changed sysroots evict old-root cache entries.

Configure passes the selected shader `-ffile-prefix-map` as `BLR_SHADER_PATH_REMAP_FLAG`. Configure/build require it once in effective flags and the generated header. Fixtures:

```sh
python3 buildinfo-path-remap-fixture-test.py <candidate-source>
python3 dependencies/path-remap-fixture-test.py --guard-only
```

The preset enables `WITH_GHOST_WEB` and `WITH_WEBGPU_BACKEND`; disables headless, SDL, X11, Wayland, OpenGL and Vulkan. Link settings retain pthreads, `PROXY_TO_PTHREAD`, 16 MiB main and 4 MiB worker stacks, `EXIT_RUNTIME=0`, OffscreenCanvas transfer to `#canvas`, strict undefined symbols and legacy MEMFS. Export `FS`, `ccall`, `cwrap` and `ENV`.

Configure-level linker flags include `-sDEFAULT_TO_CXX`: emdawnwebgpu from Emscripten 6.0.13 rejects links driven by `emcc`, including CMake C `check_symbol_exists` probes such as Blender's Freetype Brotli check. They also pass `-sINCOMING_MODULE_JS_API` with exactly the `Module` keys supplied by `gui-frame.js`; Emscripten 6.0.13 no longer reads `wasmBinary` by default. `web/tests/runtime-module-api.test.mjs` checks the frame and both recipes. Startup selects WebGPU and staged system datafiles, scripts and GUI session driver.

The external output has exactly `blender.js`, `blender.wasm`, `blender.wasm.gz` and `runtime-input.json`. It keeps `blr-runtime-input-v1`, raw Wasm size/SHA-256 and pinned SDK Node/zlib gzip attestation. Gzip uses level 9 and `mtime=0`, is recomputed twice for byte equality, and must be below 100 MiB for the artifact branch. Sibling `<output-dir>.build-receipt.json` binds source draft/acquisition receipts, source inventory, bridge/attestation, staged assets, ordered archive hashes, configure receipt, build log, build script and outputs.

Configure fingerprints the GUI profile in `../recipe_identity.py`, including preset, pins and verification code. Build checks it before compilation and stores it in new `blr-blender-gui-build-v2` receipts. Assembly requires the fingerprint for v2 and still accepts the locked deployed artifact's original v1 fields; it publishes JavaScript and compressed Wasm, then checks gzip against raw Wasm metadata.

Keep every source, SDK, sysroot, bridge, dependency, asset and receipt input frozen and exclusively owned during configure/build. Checkpoint hashes cannot prevent a concurrent edit-and-restore race. The runtime is outside the service-worker cache for its first release. A successful receipt proves bytes and provenance, not browser pixels, editing or export; those need visible, interactive browser evidence. Do not describe the private patch or artifact as complete Blender source.

## GUI document lifecycle

Lifecycle handlers persist across file loads. On Blender's owner thread, `load_pre` invalidates the Rust lease; `load_post` resumes only after timer registration and Blender/runtime identity checks. `load_post_fail` is fatal: the lease stays invalid and replacement-document state is untrusted. Registration is idempotent and preserves callback identities across successful or failed loads.

Browser startup sets `bpy.context.preferences.filepaths.file_preview_type` to `NONE` before the driver runs. Saved `.blend` files omit generated thumbnails but retain scene contents. The setting persists across loads to avoid the unsupported preview path.

## Private attribution and license provenance

Blender is GPL-2.0-or-later. The GUI backport uses HeyPuter fork commit `6b031d3d41c392883e3c495aa72343e10d15b43d` and wrapper commit `f8f811929f8a5bc218e04944cf2dff25eeeccbf3`; redistribution needs attribution and applicable notices. Emscripten supplies pinned `emdawnwebgpu`. Shaderc, glslang, Tint/Dawn, SPIRV-Headers, SPIRV-Tools and Abseil retain upstream licenses/notices. Keep receipts and notices with private build records. This recipe does not establish release licensing or source completeness.
