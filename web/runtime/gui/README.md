# Blender browser GUI runtime build

This directory contains the build recipes and session driver for the long-lived WebGPU editor
runtime consumed by `web/site/gui-frame.js`. It does not include a Blender GUI source patch,
compiled Blender runtime, or frozen GUI source package. The headless recipe in `web/runtime/README.md`
provides the separate geometry fallback.

## Inputs and qualification

GUI builds need a Blender source tree, a reviewed GUI patch, an allowlist and additions manifest,
hydrated Blender LFS assets, the headless bridge, the pinned Emscripten/Rust/CPython toolchains,
and shader dependencies. The source tree and patch are user-provided build inputs. The checked-in
`pins.json` records the WebGPU port package and the dependency recipe, but intentionally does not
pin a Blender GUI patch or source freeze. Generate fresh source, acquisition, hydration, bridge,
dependency, configure and build receipts for the supplied inputs; do not reuse receipts from another
checkout or source package.

The build recipe checks identities and path remapping. It does not establish that an input patch is
redistributable, that a resulting artifact is complete Blender source, or that GUI linking,
rendering, editing or export works in a browser. Review the source and applicable notices before
redistributing an artifact. The browser consumers continue to accept the four-file GUI output and
manifest through `runtime/gui/`. Assembly requires caller-supplied output and a build receipt when
the assets lock includes GUI pins. The current lock pins exact output and receipt digests, so an
independently built artifact must match those pins; a different build needs corresponding lock
updates before assembly. The binary and receipt are not included in this source tree.

## Build outline

Use new, disjoint absolute paths for source, caches, sysroot, build, receipts and output. Keep the
SDK read-only and give Emscripten a separate writable `EM_CACHE`. The scripts reject existing
outputs and do not remove caller-owned trees.

1. Supply a clean Blender source tree, patch, reviewed source allowlist and additions manifest.
   `prepare-gui-source.py` creates the source package and receipts; `acquire-gui-source.sh` applies
   that package to its exact base. `verify-source-freeze.py` checks the receipt chain.
1. Stage the runtime assets with `stage-gui-assets.py` and hydrate compiled Blender LFS inputs with
   `hydrate-compiled-lfs.py`. Both operations produce receipts required by configure/build.
1. Build and attest the bridge with `build-gui-bridge.sh`, using the pinned Rust and Emscripten
   toolchains and the verified wasm32 sysroot.
1. Acquire and build shader dependencies with the scripts in `dependencies/`. Keep the ordered
   archive list and receipts with that build.
1. Run `configure-gui.sh` and `build-gui.sh` with the source, assets, bridge, dependencies and
   receipts for the same input set. The output contains `blender.js`, `blender.wasm`,
   `blender.wasm.gz` and `runtime-input.json`; assembly consumes the expected JavaScript, compressed
   Wasm and manifest files.

The recipes pin Emscripten 7.0.1, CPython 3.13.18, Rust `nightly-2026-11-24`, Node v24.19.0,
emdawnwebgpu v20261105.214757, shaderc v2026.4 and Dawn/Tint commit
`01940842b667a7812d0e4ca0ef4367fbec294241`. Shader source pins and archive ordering are in
`dependencies/pins.json`. These inputs do not pin or supply the Blender GUI patch.

## Session behavior

`session_driver.py` handles `create`, `run_python`, `snapshot` and `reset` on Blender's owner
thread. The browser controller uses a FIFO of at most eight JSON requests, with one request in
flight. Create/Python inputs are limited to 256 KiB; scene results are limited to 32 MiB plus an
envelope. Python executes trusted `bpy` code without a sandbox.

Loading a document invalidates the Rust lease. The driver resumes only after `load_post`, timer
registration and identity checks. Stale results are discarded. Registration, identity, lease or
result-validation failures are fatal. Cancellation removes a request only before dispatch; after
dispatch, work finishes on Blender's owner thread and drains by a finite deadline. Uncertain
cleanup and invalid results are fatal, and the frame keeps the last validated scene as a stale GLB
until close.

## Notices

Blender is GPL-2.0-or-later. GUI dependencies retain their upstream licenses and notices; the
available copies are linked from [`web/notices/runtime-notices.html`](../../notices/runtime-notices.html)
and [`web/notices/runtime-licenses/gui/index.html`](../../notices/runtime-licenses/gui/index.html).
Those notice files describe the recorded dependency inputs and do not by themselves establish
license compliance for a supplied patch or combined artifact.
