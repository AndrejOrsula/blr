# Private browser GUI build recipe

This is a separate, draft recipe for the long-lived browser editor. The maintained headless
recipe in `web/runtime/` remains the source of the geometry fallback.

## Current candidate inputs

The current shared runtime pins target Blender 5.3.0 at
`02f0899d78e374b63e7181d9061e1f7ab03419cc`, CPython 3.13.18, Emscripten 7.0.1, Rust
`nightly-2026-11-24`, and Node v24.19.0. The emdawnwebgpu port is `v20261105.214757`; candidate
shader inputs are shaderc v2026.4 and Dawn/Tint `01940842b667a7812d0e4ca0ef4367fbec294241`.
The exact toolchain pins come from `../pins.json`; GUI port and compression details are in
`pins.json`, and shader source identities are in `dependencies/pins.json`. The 63-archive CPU
shaderc-to-Tint closure and Node semantic smoke passed; this does not establish Blender GUI linking.

There is no GUI source freeze for the Blender 5.3.0 pin. The tracked Blender 5.2.2 freeze does not
apply to 5.3.0, and the current `blr` bridge enforces exactly Blender 5.3.0. Do not pass the 5.2.2
freeze or its bridge to the current 5.3.0 recipe. Current SDK and shader evidence covers the tools
and dependency pipeline only; it does not establish a Blender GUI build or browser qualification.

## Last verified source and build inputs

The last frozen GUI source and recorded build receipts use Blender 5.2.2 at
`d13f752e3b9c4f8c261cda552b1021f8bcc0382c`, CPython 3.13.17, Emscripten 6.0.13 (emsdk source
`35659964bc2762fffec0d257997fb61475f765b7`, resolved SDK
`eb132757325583b787fe9414b09afea9442b72ad`), Rust `nightly-2026-10-21`, and Node v24.19.0.
Those source and bridge pins accept Blender 5.2.2. Their shader closure used shaderc v2024.4 and
Dawn/Tint `31e25af254ab572c77054edec4946d2244e184dd`. Frozen package IDs
`a589741852f6db9303b210c5c904f34d937123b3cd277579b628a347c0c89a06` and
`6bb1d5ab99dbde2d33f2cfa858bf1f709d526bc64b9ec4edf89c8a1e8a65405a` each have a recorded GUI
build receipt. These are historical source/build inputs; their patches and receipts remain bound
to those bytes and versions.

To inspect that earlier recipe and validate the frozen source using tracked files:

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

The worktree commit keeps the old Blender 5.2.2 runtime guard, bridge, GUI pins, recipe scripts
and receipt-bound package together. This command verifies source-package identity; it does not
recreate the historical external toolchain, dependencies, caches or build outputs, and it does not
establish browser qualification. The procedure below describes the recipe mechanics. For a new
source/build, use only pins and a source freeze made for the same Blender revision.

Historical build record: the earlier freeze `private-source/af3d7898266872584359b7f9a7c9f29377830fa7fce8e8ee01f0e9369f06dca7/` passed its maintained cold build with `[100%] Built target blender`; its source inventory, output, receipt and 63 ordered WebGPU archives remain evidence for those exact inputs only. The previous freeze `private-source/c59cde7cd70acd15a6071434a55d406c4e822771babda286456303b2c2a4b74d/` is preserved as failed build history. The current browser revision changes the bridge, runtime assets and GUI source, so neither earlier freeze nor output represents its build inputs. The recipe below documents the repeatable process; regenerate its source, bridge, asset and build receipts for the current revision before use. `prepare-gui-source.py` takes a candidate Blender checkout at the exact base revision and writes a private binary patch, deterministic changed-source inventory, and draft receipt into a new external directory. Pass an external `blr-blender-gui-source-allowlist-v1` JSON file with byte-sorted `paths` for reviewed untracked source files, plus the staged GUI asset manifest. The packager combines tracked changes with deterministic no-index new-file patches, excludes hydrated LFS payload bytes, verifies their OIDs and sizes from the asset manifest, and rejects every unlisted untracked path. The receipt binds the allowlist, asset manifest, and stable source inventory, and explicitly says source freeze and root review are pending. The patch is the complete candidate delta from the pinned Blender `HEAD`, including the maintained headless patch. Apply it once to a clean checkout of that revision; do not apply the headless patch a second time. `acquire-gui-source.sh` fetches that exact base, applies the draft patch, and records acquisition provenance. Preserve both source trees and all failed build trees for review.

This opt-in mode is the sole transition from draft to `blr-runtime-gui-source-freeze-v1`; it uses
the fixed qualification `source frozen for build verification; browser qualification separate`. The
freeze receipt repeats and binds the exact base revision, patch size and SHA-256, allowlist SHA-256,
asset manifest SHA-256, source inventory SHA-256, and draft receipt SHA-256. Acquisition and
configure require this receipt and verify every binding. A changed source, patch, asset selection,
inventory, allowlist, or draft therefore requires a new package and freeze receipt. A frozen receipt
means only that those source bytes are fixed for build verification. It does not qualify a build,
browser pixels, editing, or export. Keep the draft receipt as provenance.

Do not copy hydrated Git LFS payloads into that directory; their verified object IDs, sizes, and
content hashes remain in the manifests and hydration receipts. Set `<freeze-id>` to the lowercase
SHA-256 of `source-freeze-receipt.json`, so the retained package path names the exact receipt bytes.
These private records are not part of the public runtime artifact or a claim that the artifact
provides the complete corresponding Blender source.

Use an explicit private root for all source, build, cache, receipt, log, and output paths. Keep
`SOURCE`, `BUILD`, `OUTPUT`, `CACHE`, and `EM_CACHE` disjoint and outside the repository. Build
output and log paths must also be disjoint from every source, toolchain, cache, dependency, asset,
and receipt input. The
source acquisition cache uses `.blr-gui-cache-v1`; the Emscripten cache must be a separate writable
copy of the pinned SDK cache. Do not point `EM_CACHE` at the shared SDK cache. Both configure and
build source `emsdk_env.sh` first, then explicitly select that SDK's `.emscripten` through
`EM_CONFIG` and set `EM_CACHE` to the private cache. They assert that `em-config CACHE` resolves to
that cache before compiler work. The pinned SDK remains read-only. Reconfigure in place only when
the prior GUI configure receipt proves this recipe owns that same build and source path. The recipe
pins both cached CMake Node executable entries to the exact verified SDK Node on initial configure
and reconfigure. The build checks those entries and puts the pinned Node first on `PATH` while
compiling generated `#!/usr/bin/env node` recipes. The recipe does not clean or remove any directory.

The input sequence is:

1. Fetch the selected Blender Git LFS assets from the candidate into a new isolated cache.
   `stage-gui-assets.py`
   checks each source Git blob or LFS OID and size, validates the existing headless asset manifest,
   checks byte-identical overlaps, copies the current `session_driver.py`, and writes a complete
   GUI additions manifest. GUI data includes the five pinned keyconfig presets and keymap modules
   under `scripts/presets/keyconfig`; configure and build run `verify-gui-assets.py` to reject
   older stages or changed/missing files. The verifier also rebuilds the headless manifest from
   the pinned `web/runtime/runtime-assets.lock.tsv` (`--pins` and `--lock` override the repository
   files) and checks the size and SHA-256 of every copied headless file, rejecting any missing,
   extra or changed file and any symlink. The staged runtime embeds the verified headless tree and
   all selected GUI data under `/assets`.

1. Generate the pending draft patch and receipt from the current GUI candidate, the explicit
   reviewed new-source allowlist, and that GUI additions manifest. Source inventory records stable
   LFS OIDs and sizes rather than embedding or pinning hydrated payload bytes.

1. Acquire a clean exact-base checkout plus that complete candidate delta into a new private source
   path.

1. `hydrate-compiled-lfs.py` uses the staged manifest and same private LFS cache to hydrate only
   the 195 selected source paths consumed by Blender's data compiler; it checks every pointer OID,
   size, and content hash and writes a source-side receipt. Configure rejects a missing or changed
   hydration receipt.

1. Supply the exact Emscripten SDK, Rust toolchain, CPython-native receipt, wasm32 sysroot, current
   Rust GUI bridge archive, standard bridge build receipt and GUI bridge attestation. The bridge
   receipt must match the archive, build script, bridge crate and lockfile, Rust library lockfile,
   and the complete locked production source closure. Its toolchain fields must match maintained
   Rust/Emscripten pins. The attestation must bind that receipt, archive, SDK tree, Rust revision,
   and private-cache environment adapter. The bridge adapter's cache is separate from the GUI
   build's private `EM_CACHE`; both must remain outside the SDK cache. `build-gui-bridge.sh`
   produces all three: it checks the exact SDK, copies the SDK cache into a new bridge cache
   outside the cache root, writes the adapter that sources the SDK and then exports that cache,
   runs the standard `build-bridge-staticlib.sh` through it, and writes
   `gui-bridge-attestation[-ID].json` with `write-bridge-attestation.py`. The headless build uses
   the same archive and receipt.

   ```sh
   web/runtime/gui/build-gui-bridge.sh --cache-root "$CACHE" --emsdk "$EMSDK" \
     --rust-root "$RUST" --sysroot "$CACHE/wasm-sysroot" \
     --bridge-em-cache /absolute/path/to/new-bridge-em-cache --build-id "$ID"
   ```

1. Supply the external dependencies root (containing `shaderc-unified/` and `tint/`), the shaderc
   unified receipt and Tint receipt, and explicit absolute archive paths in receipt order.
   Receipts store portable `path_base` + relative `path` records. `verify-archive-inputs.py`
   resolves those under the supplied dependencies root and validates all 63 archive files and hashes: four uncombined
   shaderc/glslang archives, 48 Tint archives, nine Abseil archives, then two matching SPIRV-Tools
   archives. The four groups are linked in one rescan group. The legacy combined shaderc archive
   is rejected. The receipts include a successful shaderc-to-Tint Wasm smoke; this is shader
   pipeline evidence only.

1. Run `configure-gui.sh` with every source, cache, tool, archive, bridge, receipt, and asset path
   explicit. It selects the GUI CMake preset and rechecks source, bridge, toolchain, shader
   receipts, and asset manifest. The preset-owned cache is checked entry by entry. Before compiling,
   `build-gui.sh` repeats that check and verifies the generated creator link command has the exact C,
   C++, link, thread, stack, WebGPU, OffscreenCanvas, export, and legacy MEMFS settings. It also
   requires an allocated `--jobs` and rechecks configured source and input receipts/archive bytes.
   `--reuse-build-dir` reconfigures an existing tree of the same source checkout in place. When
   the requested sysroot differs from the root the cache records, `../reconfigure-sysroot-cache.py`
   first removes the cache entries that name paths under the old root, as the headless
   `--reconfigure` does.

The GUI configure recipe passes the exact selected shader `-ffile-prefix-map` as
`BLR_SHADER_PATH_REMAP_FLAG` in the CMake cache. The Blender creator build-info producer checks that
value against both effective compiler flag strings and removes only that exact map from its
diagnostic `BUILD_CFLAGS` and `BUILD_CXXFLAGS` values. Compiler arguments and private build receipts
retain the remap. Configure and build verification reject a missing, mismatched, duplicate, or
additional compiler flag, and configure inspects the generated build-info header before recording
its receipt. Run `python3 buildinfo-path-remap-fixture-test.py <candidate-source>` to exercise the
actual Blender producer with a shader root containing spaces and quotes plus missing-map and
mismatch negatives. The maintained offline source gate exercises the configure/build guards through
`python3 dependencies/path-remap-fixture-test.py --guard-only`; run the producer fixture after a
fresh source candidate is prepared.

The preset enables `WITH_GHOST_WEB` and `WITH_WEBGPU_BACKEND`; headless, SDL, X11, Wayland,
OpenGL, and Vulkan are disabled. The GUI source link settings keep pthreads, `PROXY_TO_PTHREAD`,
16 MiB main and 4 MiB worker stacks, `EXIT_RUNTIME=0`, OffscreenCanvas transfer to `#canvas`,
strict undefined symbols, and legacy MEMFS. `FS`, `ccall`, `cwrap`, and `ENV` remain exported.
The configure-level linker flags also pass `-sDEFAULT_TO_CXX`: from Emscripten 6.0.13 the
emdawnwebgpu port rejects a link driven by `emcc`, and CMake's C `check_symbol_exists` probes
(Blender's Freetype Brotli check among them) link that way with the configure-level port flag.
They also pass `-sINCOMING_MODULE_JS_API` with exactly the `Module` keys `gui-frame.js` supplies;
Emscripten 6.0.13 no longer reads `wasmBinary` by default, and
`web/tests/runtime-module-api.test.mjs` keeps the frame and both recipe checks in step.
Startup selects WebGPU and the staged system datafiles, scripts, and GUI session driver.

The external output directory contains exactly `blender.js`, `blender.wasm`, `blender.wasm.gz`,
and `runtime-input.json`. The runtime input keeps the established `blr-runtime-input-v1` shape,
including size and SHA-256 for raw Wasm and a pinned SDK Node/zlib gzip attestation. Gzip uses
level 9 and `mtime=0`, is recomputed twice for byte equality, and must stay below 100 MiB for the
artifact branch. The sibling `<output-dir>.build-receipt.json` binds the source draft and
acquisition receipts, source inventory, current bridge and attestation, staged assets, all ordered
archive hashes, configure receipt, build log, script, and each output. Assembly publishes only the
JavaScript and compressed Wasm; it uses raw Wasm metadata to verify the gzip expansion.

Keep every source, SDK, sysroot, bridge, dependency, asset, and receipt input frozen and exclusively
owned for the entire configure/build run. The recipe hashes inputs at multiple checkpoints, but a
concurrent edit followed by restoration can race those checks; it does not make mutable inputs
immutable. The runtime is outside the service-worker cache for its first release. A successful
build receipt records bytes and provenance only; it does not qualify browser pixels, editing, or
export. Those still require visible, interactive browser proof. Do not describe the private patch or
artifact as a complete Blender source distribution.

## GUI document lifecycle

The session driver keeps its document lifecycle handlers persistent across Blender file loads.
`load_pre` invalidates the current Rust scene lease on Blender's owner thread; `load_post` resumes
requests only after timer registration and Blender/runtime identity checks succeed. Blender invokes
`load_post_fail` after a failed file load. That path is fatal: the prior scene lease has already
been invalidated, and the failed replacement leaves document state untrusted, so the driver does
not claim that the old document can resume. Lifecycle callback registration is idempotent and
preserves the same callback identities across repeated successful loads and failed loads.

Browser startup sets `bpy.context.preferences.filepaths.file_preview_type` to `NONE` before the
session driver runs. Saved `.blend` files therefore omit generated file-preview thumbnails, while
the document's scene contents remain serialized. The preference remains in effect across document
loads so browser saves avoid the unsupported preview path.

## Private attribution and license provenance

The upstream Blender source is GPL-2.0-or-later. The selected GUI backport basis is the
HeyPuter Blender fork commit `6b031d3d41c392883e3c495aa72343e10d15b43d` and its wrapper commit
`f8f811929f8a5bc218e04944cf2dff25eeeccbf3`; attribution and applicable notices must accompany
any future redistribution. The WebGPU port is Emscripten's pinned `emdawnwebgpu` port. Shaderc,
glslang, Tint/Dawn, SPIRV-Headers, SPIRV-Tools, and Abseil each carry their upstream license and
notice files; retain the exact dependency receipts and notice set with private build records.
This build recipe does not establish that a GUI runtime is licensed or complete as a source
distribution for public release.
