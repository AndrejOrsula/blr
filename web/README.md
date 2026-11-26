# Private browser consumer

`web/` is a private, experimental `blr` consumer. Rust examples use its checked domain API. Browser
commands use a bounded protocol and private bridge. It adds no `blr` backend or public wire API.

## Source map

- [`site/`](site/): browser UI, compiler and guest workers, runtime frame, preview and asset loading.
- [`guest/`](guest/): editable Rust/Python examples, private adapter/build tooling and compiled
  `libblr.rlib`, built from native `blr`'s PyO3-free domain files. The artifact includes only the
  rlib and examples. `blr_demo.rs` supports saved drafts. The browser compiler targets
  `wasm32-wasip1`.
- [`bridge/`](bridge/): private PyO3 companion to workspace `blr` APIs. Native development uses Rust
  1.92. Emscripten statically links it into the browser runtime. See the [bridge guide](bridge/README.md)
  and [runtime recipe](runtime/README.md).
- [`protocol/`](protocol/): consumer-local v1 command contract and shared JSON fixtures. The browser
  validator, guest helper and native bridge share fields, defaults, bounds and errors. `spec.json` is
  authoritative. `node web/build/protocol-limits.mjs --write` updates generated regions and
  `--check` detects drift. Rebuild the authoring library after generated `blr_demo.rs` inputs change.
  The native bridge validates before Blender mutation. Duplicate keys, including escaped spellings,
  and unknown or inapplicable fields fail.
- [`build/`](build/): pin checks, compiler-input acquisition and assembly. [`runtime/`](runtime/)
  contains pinned headless Blender, CPython, Emscripten and bridge recipes.
  [`runtime/gui/README.md`](runtime/gui/README.md) covers the editor build.
- [`tests/`](tests/): source, policy, assembly, guest and browser checks. [`notices/`](notices/)
  contains selected runtime/compiler/vendor notices.

## Scene and runtime boundary

Public browser artifacts use Blender 5.2.2. Native bridge development and parity checks use Blender
5.3.0 with Rust 1.92. The pinned browser WASI compiler reports Rust 1.83.0-dev, which guest code
must support. The guest cannot link the full native crate or arbitrary Cargo dependencies.

Threaded startup needs cross-origin isolation. On a secure origin, `site/isolation.js` installs the
`/blr/` service worker and permits one marked navigation after activation. The next document removes
`__blr_coi_setup=1`. If isolation is unavailable, setup reports an error and a reload retries. Known
nonisolated top-level ancestors are rejected. Opaque cross-origin ancestors get one attempt.

The page starts on GLB while a disposable worker checks for a WebGPU adapter and device. Failure
keeps GLB and skips GUI loading. Success selects Blender unless the user chose GLB meanwhile. Before
submission, failed editor startup can fall back to the same Rust commands or Python source headlessly.
Submitted GUI work is never retried headlessly. Fatal GUI failure switches to GLB, marks the last
validated snapshot stale and leaves the editor open. It cannot confirm that in-flight work stopped.

Rust examples use `blr::domain` recipes with `pub fn scene() -> Result<SceneRecipe, RecipeError>`. Native
startup instantiates them through `access`. The browser adapter emits bounded scene commands. The
entrypoint may instead select a full `main` program. Legacy `blr::Scene`/`blr::Object` builders and
`mod blr_demo;` let saved full-program drafts build recipes without Blender handles. Browser recipes allow 64 objects
of six kinds: cube, UV sphere, cylinder, cone, torus and plane. Native types support more. The adapter
rejects unsupported kinds and options, and browser bounds do not limit native recipes. Fixtures define
parity after defaults expand. Color is preview tint metadata, not a Blender material.

Headless runs snapshot geometry, remove their exact new identities and check baseline inventories.
Uncertain cleanup poisons later scene calls. Cancel discards the active guest or runtime frame before
retry. The editor leases generated meshes: successful runs stage replacements before retiring old
leases, while failed validation, compilation or bounded creation keeps the old lease. Cleanup removes
only owned identities. Shared leased data still in use is preserved and counted as `relinquished`.
Uncertain cleanup is fatal. Stop cannot interrupt dispatched Python safely: closing the runtime
discards it and unsaved edits, while declining confirmation leaves the run busy. Loading another
document invalidates the lease. Snapshots and GLB exports include leased meshes only. Trusted `bpy`
source runs on Blender's owner thread without a sandbox and can alter existing state or cause
filesystem/process side effects. The [bridge guide](bridge/README.md) describes result envelopes and
cleanup.

Startup checks the examples manifest, library/helper SHA-256, byte count and compiler/sysroot
identities. A digest mismatch gets one cache-bypassing refresh within the original deadline. Network,
HTTP, size, UTF-8 and cancellation failures do not retry. Only verified inputs are cached. Supplied
library bytes are copied and rechecked. Drafts remain intact. Rust drafts pair source with entrypoint.
Older raw drafts migrate as full programs without parsing.

The assembler derives a deterministic `blr_app` revision from verified source hashes for supported scripts, modules, workers, runtime frames and stylesheets. Unsupported loading edges fail. The isolation bootstrap stays byte-pinned and opaque, while runtime/compiler payloads retain separate integrity checks. New documents load the current revision. Open documents keep theirs until navigation. Drafts persist.

Diagnostics retain the newest 48 Ki UTF-16 code units, folding only known startup notices and the
`wasm-ld` command. Monotonic timings freeze at completion, failure or cancellation. Progress tracks
download, verification, decoding, unpacking, initialization, compilation and execution. Unmeasured
phases remain indeterminate. Draft exports use `blr-playground-draft-v1` JSON. Imports validate the
whole record and 256 KiB UTF-8 source limit before opening, require confirmation before overwriting an
edited draft, and never run imported code. JSON escaping counts toward the limit.

The workflows do not cover EEVEE, Cycles, F12 rendering, general `.blend` round trips, the full native API, other browsers or mobile. Canvas wheel handling remains under review.

## Source checks

Use Node 26.13.1, Rust 1.92.0 and Python from the private [web workflow](../.github/workflows/web.yml).
Set `PYO3_PYTHON` to that Python and `RUSTUP_TOOLCHAIN=1.92.0` for bridge checks. Run at the repo
root:

```bash
npm ci --prefix web/build --ignore-scripts --no-audit --no-fund
RUSTUP_TOOLCHAIN=1.92.0 node web/check.mjs
```

The source gate checks JavaScript, protocol limits, asset locks, examples/fixtures, adapter tests, the
authoring receipt, offline runtime fixtures, bridge fmt/check/test/strict Clippy and dependency-deny.
It excludes Emscripten Blender builds and browser execution.

Build the private authoring library with an acquired compiler cache and installed Playwright:

```bash
node web/guest/tools/build_authoring_library.mjs --compiler-cache /absolute/compiler-cache --node-modules /absolute/node_modules
node web/guest/tools/build_authoring_library.mjs --check
python3 web/guest/tools/build_examples_manifest.py
```

The builder runs the pinned WASI compiler and guest link/run probe. `--check` verifies recorded source
and asset pins without compiling. After rebuilding, regenerate `examples.json`. Refresh lock pins only
when public bytes change, rebuild, and confirm identical rlib bytes. CI rebuilds in fresh scratch and
requires byte-identical library/receipt outputs without writing `web/guest/`:

```bash
node web/build/verify-authoring-library.mjs --compiler-cache /absolute/compiler-cache --node-modules /absolute/node_modules --chrome-executable /usr/bin/google-chrome
```

### Verify artifact pins

Verify maintained files against the asset lock:

```bash
node web/build/verify-lock.mjs \
  --lock web/assets.lock.json \
  --site-root web/site \
  --guest-root web/guest \
  --protocol-root web/protocol \
  --notices-root web/notices
```

The lock includes the demo kit manifest. `--fetch` reports differences from its published copy:

```bash
node web/build/demo-kit-manifest.mjs --lock web/assets.lock.json --fetch
```

Acquire inputs into an explicit cache. Size and SHA-256 pin every file:

```bash
node web/build/acquire.mjs --lock web/assets.lock.json --cache-root /absolute/path/to/compiler-cache
```

Follow the [runtime guide](runtime/README.md). Use its pinned Blender, Cargo and Emscripten inputs.
For the GUI editor, pass its four-file output and receipt from the [GUI recipe](runtime/gui/README.md)
with `--gui-runtime-input` and `--gui-build-receipt`. `--runtime-input` remains the headless runtime.

## Assemble and accept an artifact

Assembly takes explicit site, guest, protocol, notices, verified compiler-cache and runtime roots. It
checks inventories, hashes, receipt, raw/gzip agreement and public paths. The runtime root must contain
exactly `blender.js`, `blender.wasm`, `blender.wasm.gz` and `runtime-input.json`. Output must be new.
Assembly stages beside it and publishes only complete artifacts. It removes stale staging only when the
owner record confirms the process stopped and the empty output still matches its claim. Ambiguous paths
remain for manual removal.

```bash
node web/build/assemble.mjs \
  --lock web/assets.lock.json \
  --site-root "$PWD/web/site" \
  --guest-root "$PWD/web/guest" \
  --protocol-root "$PWD/web/protocol" \
  --notices-root "$PWD/web/notices" \
  --compiler-input /absolute/path/to/compiler-cache \
  --runtime-input /absolute/path/to/runtime-output \
  --out /absolute/path/to/new-web-artifact
```

Artifacts include readable frontend/helper sources and notices, but omit the private native crate,
Cargo/build files, repository metadata and source maps. This is not a reverse-engineering guarantee.
GLB preview uses the pinned local model-viewer module.

Run acceptance with installed Playwright and the pinned headless Chromium image. The runner isolates
network access and verifies cleanup of its container:

```bash
node web/tests/browser/run.mjs \
  --artifact /absolute/path/to/new-web-artifact \
  --source "$PWD/web/guest" \
  --node-modules /absolute/path/to/playwright/node_modules \
  --evidence /absolute/path/to/external/browser-evidence
```

Inspect the report and desktop/mobile captures. Results apply only to the tested Chromium configuration and viewport. Assembly/source checks alone are not acceptance.

## Deployed playground

The playground at <https://andrejorsula.github.io/blr/> is an assembled artifact, not the output of
`.github/workflows/pages.yml`. A manual step publishes verified assembly output and its manifest as
a standalone commit on `demo-pages-20261012` in the public `AndrejOrsula/blr` repository. No
repository workflow or script builds, commits or pushes it.

`pages.yml` instead runs `scripts/build_docs.sh` (default `--showcase-only`). Its gallery comes from
`docs/site/showcase.html`. Both experiences use the demo kit in `web/site/demo-kit`.

## Distribution boundary

The deployed runtime statically combines modified GPL Blender with this private bridge. Blender's
corresponding-source obligation remains outstanding. Notices and an artifact allowlist do not
resolve that gap.
