# Browser playground

Run Blender examples through `blr` in an experimental browser playground that you build and serve
locally. Native Blender is the supported environment.

<a id="source-map"></a>

## Files for maintainers

[`site/`](site/) is the frontend; [`guest/`](guest/) has examples and the WASI library;
[`bridge/`](bridge/) contains the bounded scene bridge ([guide](bridge/README.md)).
[`protocol/spec.json`](protocol/spec.json)
defines commands/limits; `node web/build/protocol-limits.mjs --write` updates generated regions and
`--check` verifies them. Rebuild the library when `blr_demo.rs` changes. [`build/`](build/) assembles;
[`runtime/`](runtime/) pins recipes ([GUI build](runtime/gui/README.md)); [`tests/`](tests/) has
checks; [`notices/`](notices/) has licenses.

<a id="scene-and-runtime-boundary"></a>

<a id="what-runs-in-the-browser"></a>

## What playground users can run

The pinned browser artifacts use Blender 5.2.2 and Rust 1.83.0-dev. Guest code must support that
WASI compiler; it cannot link the full native crate or arbitrary Cargo dependencies. Native bridge
tests use Blender 5.3.0 and Rust 1.92. The [runtime recipe](runtime/README.md) already builds
Blender 5.3.0; the site expects 5.2.2 until both browser runtimes are rebuilt and repinned.

Threaded startup needs cross-origin isolation. On secure origins, `site/isolation.js` enables the
`/blr/` service worker for one marked navigation; the next document removes `__blr_coi_setup=1`.
Failure reports an error and retries reload. Known nonisolated ancestors are rejected; opaque
cross-origin ancestors get one attempt.

The page starts on GLB while a worker checks for a WebGPU adapter and device. Failure keeps GLB and
skips GUI loading; success selects Blender unless the user chose GLB. A startup failure before
submission may run the same Rust or Python code headlessly. Submitted GUI work is never retried.
Fatal GUI failure returns to GLB, marks the last snapshot stale and leaves the editor open; the page
cannot confirm that work stopped.

Rust recipes use `blr::domain` and `pub fn scene() -> Result<SceneRecipe, RecipeError>`; native
startup instantiates them with `SessionAccess`, while the browser adapter emits bounded commands.
Entrypoints may run `main`. Legacy `blr::Scene`/`blr::Object` builders and `mod blr_demo;` support
saved programs without Blender handles. Browser recipes allow 64 objects: cubes, UV spheres,
cylinders, cones, toruses or planes. Unsupported kinds/options fail; native types support more.
Fixtures match after defaults. Color is preview tint, not a Blender material.

Headless runs snapshot geometry and remove their new IDs; uncertain cleanup blocks later calls.
Cancel discards the active frame before retry. The editor leases generated meshes: success stages
replacements before retiring the old lease; validation, compilation or creation failure keeps it.
Cleanup removes owned IDs only, preserves shared data in use and reports `relinquished`. Dispatched
Python cannot be interrupted. Closing runtime discards the run and unsaved edits; declining Close
confirmation leaves the editor busy.
Loading another document invalidates the lease. Snapshots and GLB exports include leased meshes only.
Trusted `bpy` runs unsandboxed on Blender's owner thread and can cause side effects. Each attempt may
create at most 4,096 IDs; capture includes new meshes only. See the [bridge guide](bridge/README.md).

Startup checks manifest, library/helper hashes and sizes, and compiler/sysroot identities. One
digest mismatch gets a cache-bypassing refresh within the original deadline; network, HTTP, size,
UTF-8 and cancellation failures do not retry. Only verified inputs are cached and rechecked after
copying. Drafts stay intact. Rust drafts pair source and entrypoint; old raw drafts migrate as full
programs without parsing.

The assembler hashes supported scripts, modules, workers, runtime frames and stylesheets into
`blr_app`'s deterministic revision. Unsupported loading edges fail. The isolation bootstrap is
byte-pinned; runtime and compiler payloads have separate integrity checks. New documents load its
current revision; open documents keep theirs until navigation.

Python source is limited to 256 KiB; stdout, stderr and traceback to 64 KiB UTF-8 each. The editor
keeps 49,152 UTF-16 code units, folds known startup notices and `wasm-ld`, and shows errors, warnings,
guest-boundary lines and compiler diagnostics. Monotonic timings stop at completion, failure or
cancellation and exclude editor startup. The textarea remains source under the syntax overlay;
dense excess tokens stay unstyled. Size reports guest Wasm, validated command JSON and preview GLB;
unmeasured phases stay indeterminate. Drafts use
`blr-playground-draft-v1` JSON. Imports validate the record and 256 KiB UTF-8 source, ask before
replacing an edited draft and never run imported code. Escaping counts toward the limit.

These workflows do not cover EEVEE, Cycles/F12, general `.blend` round trips, the full native API,
other browsers or mobile. Canvas wheel behavior also remains unqualified.

<a id="source-checks"></a>

## Maintainer checks

Use Node 26.13.1, Rust 1.92.0 and Python 3.11 or newer. Set `PYO3_PYTHON` to the Python
interpreter used by PyO3 and `RUSTUP_TOOLCHAIN=1.92.0` for bridge checks. Run at the repository
root:

```bash
npm ci --prefix web/build --ignore-scripts --no-audit --no-fund
RUSTUP_TOOLCHAIN=1.92.0 node web/check.mjs
```

`web/check.mjs` checks JavaScript, protocol limits, asset locks, examples/fixtures, adapter tests,
the authoring receipt, offline runtime fixtures, and bridge formatting, check, tests, strict Clippy
and dependency-deny. It does not build Blender with Emscripten or run a browser.

Build the authoring library with an acquired compiler cache and installed Playwright:

```bash
node web/guest/tools/build_authoring_library.mjs --compiler-cache /absolute/compiler-cache --node-modules /absolute/node_modules
node web/guest/tools/build_authoring_library.mjs --check
python3 web/guest/tools/build_examples_manifest.py
```

The builder uses the pinned WASI compiler and runs the guest link/run probe. `--check` validates pins
without compiling. After rebuilding, regenerate `examples.json`; when public bytes change, update
lock pins and compare rlib bytes. CI rebuilds in scratch and verifies library/receipt identity
without writing `web/guest/`:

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
`--runtime-input` names the headless runtime. The checked-in asset lock also pins GUI runtime
outputs, so assembling with this lock requires a four-file GUI build output and its build receipt,
passed as `--gui-runtime-input` and `--gui-build-receipt`. These are caller-supplied build outputs;
the GUI source patch and matching runtime build are not included here. An arbitrary GUI build will
not match the existing pins. The assembler verifies supplied files against the lock and receipt
before including them. With a different lock that omits GUI pins, these GUI options are not used.

<a id="assemble-and-accept-an-artifact"></a>

## Build and test the site

Assembly checks inventories, hashes, receipts, raw/gzip agreement and public paths across site,
guest, protocol, notices, compiler-cache and runtime roots. Runtime must contain exactly `blender.js`,
`blender.wasm`, `blender.wasm.gz` and `runtime-input.json`. Output must be new; assembly publishes
complete artifacts only. Stale staging is removed only after the owner record confirms the process
stopped and the empty output matches its claim. Ambiguous paths need manual cleanup.

```bash
node web/build/assemble.mjs \
  --web-root web \
  --compiler-input /absolute/path/to/compiler-cache \
  --runtime-input /absolute/path/to/headless-runtime \
  --gui-runtime-input /absolute/path/to/gui-runtime \
  --gui-build-receipt /absolute/path/to/gui-runtime.build-receipt.json \
  --out /absolute/path/to/new-web-artifact
```

Use either `--web-root` or all five custom-layout options. `--runtime-input` names the headless
runtime. If the lock pins a GUI runtime, also pass `--gui-runtime-input` and `--gui-build-receipt`;
both are required. The receipt sits beside the runtime root. The checked-in lock pins GUI outputs;
their source patch and build outputs must be supplied separately and match those pins.

Artifacts include frontend and helper sources and notices, but omit the native Rust crate, Cargo
build files, metadata and source maps. This offers no reverse-engineering guarantee. GLB preview
uses the pinned local model-viewer module.

Run the browser suite:

```bash
node web/tests/browser/run.mjs \
  --artifact /absolute/path/to/new-web-artifact \
  --source "$PWD/web/guest" \
  --node-modules /absolute/path/to/playwright/node_modules \
  --evidence /absolute/path/to/external/browser-evidence
```

See the [browser test guide](tests/browser/README.md) for test reports and captures.

<a id="distribution-boundary"></a>

## Source release and licensing

The site source and runtime binaries have separate distribution requirements. Blender is GPL
software, and the browser runtime is modified and statically linked with the scene bridge. This
repository does not provide the complete corresponding Blender source for every runtime binary.
Review the applicable source and license obligations before redistributing a browser runtime. The
license and notice files identify the included third-party components.
