# Browser playground

<a id="private-browser-consumer"></a>

The playground runs Blender examples through the existing `blr` API. Its private bridge accepts a limited set of checked commands.

<a id="source-map"></a>

## Files

- [`site/`](site/): UI, compiler/guest workers, runtime frame, previews and assets.

- [`guest/`](guest/): Rust/Python examples, private tools and `libblr.rlib` built from `blr`'s
  PyO3-free domain. The artifact contains only the library and examples. `blr_demo.rs` supports
  saved drafts. The compiler targets `wasm32-wasip1`.

- [`bridge/`](bridge/): private PyO3 companion to `blr`, developed with Rust 1.92 and statically
  linked into the Emscripten runtime. See the [bridge guide](bridge/README.md) and
  [runtime recipe](runtime/README.md).

- [`protocol/`](protocol/): consumer-local v1 commands and JSON fixtures. `spec.json` is
  authoritative. The browser validator, guest helper and bridge share fields, defaults, bounds and
  errors. `node web/build/protocol-limits.mjs --write` updates generated regions. The `--check`
  option detects drift. Rebuild the authoring library when `blr_demo.rs` inputs change. Before
  Blender mutation, the bridge rejects duplicate keys, including escaped spellings, unknown fields
  and inapplicable fields.

- [`build/`](build/): pin checks, compiler-input acquisition and assembly. [`runtime/`](runtime/)
  has pinned headless Blender, CPython, Emscripten and bridge recipes.
  [`runtime/gui/README.md`](runtime/gui/README.md) describes the editor build.

- [`tests/`](tests/): source, policy, assembly, guest and browser checks. [`notices/`](notices/)
  contains selected runtime/compiler/vendor notices.

<a id="scene-and-runtime-boundary"></a>

## What runs in the browser

Browser artifacts use Blender 5.2.2. Native bridge development and parity use Blender 5.3.0
with Rust 1.92. The browser WASI compiler reports Rust 1.83.0-dev. Guest code must support it and
cannot link the full native crate or arbitrary Cargo dependencies.

Threaded startup requires cross-origin isolation. On a secure origin, `site/isolation.js` activates
the `/blr/` service worker and allows one marked navigation. The next document removes
`__blr_coi_setup=1`. Failure reports an error and reload retries. Known nonisolated top-level
ancestors are rejected. Opaque cross-origin ancestors get one attempt.

The page starts on GLB while a disposable worker checks for a WebGPU adapter and device. Failure
keeps GLB and skips GUI loading. Success selects Blender unless the user chose GLB. If startup fails
before submission, the same Rust commands or Python source can run headlessly. Submitted GUI work is
never retried headlessly. Fatal GUI failure returns to GLB, marks the last validated snapshot stale
and leaves the editor open. The page cannot confirm that in-flight work stopped.

Rust recipes use `blr::domain` and `pub fn scene() -> Result<SceneRecipe, RecipeError>`. Native
startup uses `access`. The browser adapter emits bounded commands. An entrypoint may run full `main`.
Legacy `blr::Scene`/`blr::Object` builders and `mod blr_demo;` let saved programs build recipes
without Blender handles. Browser recipes allow 64 objects of six kinds: cube, UV sphere, cylinder,
cone, torus and plane. Native types support more, and browser limits do not constrain them. The
adapter rejects unsupported kinds/options. Fixtures define parity after defaults expand. Color is
preview tint, not a Blender material.

Headless runs snapshot geometry and baseline inventories, then remove exact new IDs. Uncertain
cleanup poisons later calls. Cancel discards the active guest/runtime frame before retry. The editor
leases generated meshes. Successful runs stage replacements before retiring old leases. Validation,
compilation or bounded-creation failures keep the old lease. Cleanup removes owned IDs only. In-use
shared data is preserved and reported as `relinquished`. Uncertain cleanup is fatal. Dispatched Python
cannot be interrupted safely. Closing the runtime discards the run and unsaved edits. Declining
confirmation leaves it busy. Loading another document invalidates the lease. Snapshots and GLB exports
include leased meshes only. Trusted `bpy` runs on Blender's owner thread without a sandbox and can
change existing state or cause filesystem/process side effects.
Each Python attempt is limited to 4,096 new Blender IDs. Capture includes only new mesh objects, and
failed attempts clean up only their new IDs.
See the [bridge guide](bridge/README.md) for result envelopes and cleanup.

Startup verifies the examples manifest, library/helper SHA-256 and size, and compiler/sysroot identities. One digest mismatch gets a cache-bypassing refresh within the original deadline. Network, HTTP, size, UTF-8 and cancellation failures do not retry. Only verified inputs are cached. Supplied bytes are copied and rechecked. Drafts stay intact. Rust drafts pair source and entrypoint. Old raw drafts migrate as full programs without parsing.

The assembler derives a deterministic `blr_app` revision from verified hashes for supported scripts, modules, workers, runtime frames and stylesheets. Unsupported loading edges fail. The isolation bootstrap is byte-pinned and opaque. Runtime/compiler payloads have separate integrity checks. New documents load the current revision. Open documents keep theirs until navigation. Drafts persist.

Python source is limited to 256 KiB. Stdout, stderr and traceback are limited to 64 KiB UTF-8 each. The editor retains the newest 48 Ki (49,152) UTF-16 units, folding only known startup notices and `wasm-ld`. Errors, warnings, guest-boundary lines and compiler diagnostics stay visible. Monotonic timings stop at completion, failure or cancellation and exclude editor startup from Blender execution. The textarea remains source beneath a syntax overlay. Excess tokens in dense drafts stay unstyled. Size reports guest Wasm, validated command JSON and preview GLB. Progress covers download, verification, decoding, unpacking, initialization, compilation and execution. Unmeasured phases stay indeterminate. Drafts use `blr-playground-draft-v1` JSON. Imports validate the whole record and 256 KiB UTF-8 source before opening, ask before overwriting an edited draft and never run imported code. Escaping counts toward the limit.

These workflows do not qualify EEVEE, Cycles, F12 rendering, general `.blend` round trips, the full
native API, other browsers or mobile. Canvas wheel handling remains a qualification question.

## Source checks

Use Node 26.13.1, Rust 1.92.0 and Python from the private [web workflow](../.github/workflows/web.yml).
Set `PYO3_PYTHON` to that Python and `RUSTUP_TOOLCHAIN=1.92.0` for bridge checks. Run at the repo
root:

```bash
npm ci --prefix web/build --ignore-scripts --no-audit --no-fund
RUSTUP_TOOLCHAIN=1.92.0 node web/check.mjs
```

Checks cover JavaScript, protocol limits, asset locks, examples/fixtures, adapter tests, the
authoring receipt, offline runtime fixtures, bridge formatting/checks/tests/strict Clippy and
dependency-deny. They do not build Blender with Emscripten or run a browser.

Build the private authoring library with an acquired compiler cache and installed Playwright:

```bash
node web/guest/tools/build_authoring_library.mjs --compiler-cache /absolute/compiler-cache --node-modules /absolute/node_modules
node web/guest/tools/build_authoring_library.mjs --check
python3 web/guest/tools/build_examples_manifest.py
```

The builder runs the pinned WASI compiler and guest link/run probe. `--check` validates source and asset pins without compiling. Regenerate `examples.json` after rebuilding. When public bytes change, update lock pins, rebuild and compare rlib bytes. CI rebuilds in fresh scratch and requires byte-identical library/receipt outputs without writing `web/guest/`:

```bash
node web/build/verify-authoring-library.mjs --compiler-cache /absolute/compiler-cache --node-modules /absolute/node_modules --chrome-executable /usr/bin/google-chrome
```

<a id="verify-artifact-pins"></a>

### Check file hashes

From the checkout root, check maintained files against the lock and four source roots under `web/`:

```bash
node web/build/verify-lock.mjs --web-root web
```

For a custom layout, pass all five options together: `--lock`, `--site-root`, `--guest-root`,
`--protocol-root` and `--notices-root`. `--web-root` cannot be combined with those options.

The lock includes the demo kit contract manifest. `--fetch` compares it with the published copy
over the network (report only):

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

<a id="assemble-and-accept-an-artifact"></a>

## Build and test the site

Assembly checks site, guest, protocol, notices, compiler-cache and runtime roots, including inventories, hashes, receipts, raw/gzip agreement and public paths. Runtime must contain exactly `blender.js`, `blender.wasm`, `blender.wasm.gz` and `runtime-input.json`. Output must be new. Assembly stages beside it and publishes complete artifacts only. It removes stale staging only when the owner record confirms the process stopped and the empty output matches its claim. Ambiguous paths need manual cleanup.

```bash
node web/build/assemble.mjs \
  --web-root web \
  --compiler-input /absolute/path/to/compiler-cache \
  --runtime-input /absolute/path/to/headless-runtime \
  --out /absolute/path/to/new-web-artifact
```

Use either `--web-root` or the five custom-layout options above. `--runtime-input` names the
headless runtime. If the lock includes GUI runtime pins, also pass `--gui-runtime-input /absolute/path/to/gui-runtime` and `--gui-build-receipt /absolute/path/to/gui-build-receipt.json`. Both are required together. The receipt is the runtime root's sibling build receipt.

Artifacts include readable frontend/helper sources and notices, but omit the private native crate,
Cargo/build files, repository metadata and source maps. This is not a reverse-engineering guarantee.
GLB preview uses the pinned local model-viewer module.

Run with installed Playwright and the pinned headless Chromium image. The runner blocks network
access and verifies container cleanup:

```bash
node web/tests/browser/run.mjs \
  --artifact /absolute/path/to/new-web-artifact \
  --source "$PWD/web/guest" \
  --node-modules /absolute/path/to/playwright/node_modules \
  --evidence /absolute/path/to/external/browser-evidence
```

Inspect the report and desktop/mobile captures. Results apply only to the tested Chromium
configuration and viewport. Assembly/source checks alone do not qualify browser behavior.

## Deployed playground

A manual step publishes the verified playground at <https://andrejorsula.github.io/blr/> as a standalone commit on `demo-pages-20261012` in public `AndrejOrsula/blr`. No workflow or script builds, commits or pushes it.

`pages.yml` separately builds `docs/site/showcase.html` with `scripts/build_docs.sh` (default
`--showcase-only`). Both use `web/site/demo-kit`.

<a id="distribution-boundary"></a>

## Source release and licensing

The deployed runtime statically combines modified GPL Blender with this private bridge, and
Blender's corresponding-source obligation remains outstanding. Notices and an artifact allowlist do
not resolve it. Do not describe this integration as a public source release or claim it satisfies
corresponding-source terms.
