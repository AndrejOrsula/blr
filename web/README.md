# Private browser consumer

`web/` is a private, experimental consumer of `blr`. It keeps browser authoring bounded and uses the
existing native runtime and typed geometry APIs behind a bounded demo bridge. The scene protocol
belongs to this consumer; it does not add a browser backend or public wire API to `blr`. This guide
describes the maintained source and repeatable workflows.

## Source map

- [`site/`](site/) contains the browser UI, compiler and guest workers, runtime frame, preview,
  service worker and asset-loading policy.
- [`guest/`](guest/) contains editable Rust/Python examples, the private adapter/build tooling and
  compiled `libblr.rlib`. Its recipe implementation includes the exact native PyO3-free domain
  sources. Only the rlib and example sources enter the public artifact; `blr_demo.rs` remains a
  separately verified public compatibility module for saved drafts. The browser compiler targets
  `wasm32-wasip1` and reports Rust 1.83.0-dev. Guest code must stay compatible with that compiler;
  the full native crate and arbitrary Cargo dependencies cannot be linked into this guest.
- [`bridge/`](bridge/) is the private PyO3 companion crate. It uses workspace `blr` APIs and native
  Rust 1.92 for development. The browser runtime links it statically for
  `wasm32-unknown-emscripten` with the pinned Emscripten nightly toolchain. See its
  [bridge guide](bridge/README.md) and the [runtime build guide](runtime/README.md) for build
  details and pins.
- [`protocol/`](protocol/) owns the consumer-local v1 command contract and shared raw-JSON
  acceptance fixtures. [`site/protocol/validate.js`](site/protocol/validate.js) is the browser
  preflight; [`tests/protocol/`](tests/protocol/) runs it against the shared fixtures. The guest
  helper and native bridge also consume those fixtures. All must agree on valid inputs, defaults,
  bounds and errors. Duplicate JSON object keys, including escaped duplicate spellings, are
  rejected. Browser checks improve feedback; the native bridge remains authoritative before
  Blender mutation. `protocol/spec.json` is the single source of the command limits and field
  lists: `node web/build/protocol-limits.mjs --write` rewrites the marked generated regions in
  the browser validator and page modules, `blr_demo.rs`, the bridge, the guest example check and
  the GUI driver, and `--check` reports a stale or malformed region without writing. A changed
  `blr_demo.rs` region also changes the authoring-library inputs, so rebuild that library. The
  spec also declares the field rules every validator enforces. `rules.required` names the fields
  an object must carry; `rules.null` rejects `null` for a common field and makes it select the
  default for a kind parameter; `rules.types` gives each common field's shape and the `dimension`
  type of every kind parameter `counts` does not name, or the `count` type of one it does;
  `defaults`, `counts`, `bounds`, `constraints` and `rules.name` give the values and ranges. A
  `vector3` is three finite numbers within ±`limits.transformAbs`, an `rgba` is four numbers
  checked after float32 rounding, and a `count` is written as a plain integer without sign,
  fraction or exponent. Unknown fields are rejected, including another kind's parameters set to
  `null`. [`tests/protocol/spec-rules.test.mjs`](tests/protocol/spec-rules.test.mjs) and the
  bridge's `spec_rules_match_bridge_acceptance_and_defaults` derive accept and reject probes from
  those rules; the bridge test also compares the defaults it resolves with `defaults`.
- [`build/`](build/) verifies pins, acquires hash-checked compiler inputs and assembles an
  artifact from explicit roots. [`runtime/`](runtime/) owns the pinned headless Blender, CPython,
  Emscripten and bridge recipes; [`runtime/gui/README.md`](runtime/gui/README.md) documents the
  separate Blender editor build and its inputs. [`tests/`](tests/) owns source, policy, assembly,
  guest and browser checks. [`notices/`](notices/) carries the selected runtime/compiler/vendor
  notices.

## Scene and runtime boundary

Every document that can start the threaded runtime loads `site/isolation.js`, including the page
and its runtime iframe. On a secure origin, the bootstrap installs the `/blr/` service worker,
waits for activation, then performs one navigation with the reserved trailing query marker
`__blr_coi_setup=1`. The next document removes that marker with `history.replaceState`, preserving
the original URL, query, fragment and history state. If isolation is still unavailable, setup stops
with a diagnostic instead of navigating again; a later user reload starts a fresh attempt without
depending on session storage. The `__blr_coi_setup=1` query component is reserved for this bootstrap;
a URL already ending with it is treated as the spent setup navigation, then cleaned before reporting
failure or continuing. A known nonisolated top-level ancestor is rejected with the direct demo URL.
If a cross-origin ancestor hides its isolation state, setup gets one bounded attempt and reports the
direct URL if it fails. Already isolated same-origin frames and delegated cross-origin embeds use the
normal readiness path.

The page selects GLB while a disposable worker checks whether the browser can acquire a usable
WebGPU adapter and device. Failure leaves GLB selected, explains that Blender needs WebGPU, and
does not load the GUI transport. Success selects Blender unless the user chose GLB during the
check. If editor startup fails before an operation is submitted, the same Rust commands or Python
source can run headlessly and produce a GLB. Once a GUI operation has been submitted, failures do
not automatically rerun it headlessly. A fatal GUI failure switches to GLB, marks any last validated
snapshot stale, and leaves the editor open for inspection; this transition does not claim the
in-flight operation stopped. Progress separates download, verification, decoding, unpacking,
initialization, compilation and execution. Download bytes come from streamed response bodies, with
totals only from the verified manifest; phases without measured work remain indeterminate.

Rust examples import actual `blr::domain` recipe types and export
`pub fn scene() -> Result<SceneRecipe, RecipeError>`. The native crate and private browser adapter
compile the same primitive, placement and recipe source files. Native startup calls
`scene()?.instantiate(access)`; the browser supplies a separate runner that calls the adapter.
The compiler links verified prebuilt `libblr.rlib` bytes, preserving user source and diagnostic
line numbers. The explicit Rust entrypoint control selects this scene-function path or a full
`main` program. Legacy `blr::Scene`/`blr::Object` names and `mod blr_demo;` remain supported in
full programs. They are compatibility builders, not native Blender handles.

The adapter emits the existing bounded command format for up to 64 objects
of six kinds: cube, UV sphere, cylinder, cone, torus and plane. The bridge validates raw JSON, rejects
unknown or duplicate fields and duplicate names, enforces the existing dimension, transform and
geometry bounds, creates primitives through `blr`, and returns owned mesh snapshots in world
coordinates. Reflected transforms preserve outward triangle winding. Color is preview tint metadata;
the bridge does not create materials. Shared protocol fixtures are the cross-language oracle;
bridge behavior and Blender state are authoritative. Shared native values cover ten primitive
kinds, but the adapter rejects unsupported kinds, UV-generation choices, fill modes and torus
radius modes explicitly. Browser limits do not constrain native recipe values. Command comparisons
expand protocol-defined defaults, so omitted and explicitly supplied default fields compare equally;
changed effective values still fail parity checks. The wire contract and existing runtime lease
semantics remain unchanged.

Startup validates the v2 examples manifest before requesting the library and legacy helper with
their expected SHA-256 values in the URL query. The library must also match its byte count and
exact compiler/sysroot asset identities. Each version has its own HTTP-cache key. Both responses
must pass the exact digest check. A digest mismatch permits one request that bypasses and refreshes
that HTTP-cache entry, within the same loading deadline, abort signal and response bounds
(16 MiB library, 128 KiB helper). Persistent mismatch fails preparation;
network, HTTP, size, UTF-8 and cancellation failures do not trigger this retry. Only verified inputs
enter the in-memory cache. Caller-supplied library bytes are copied and reverified before linking.
Recovery leaves saved drafts and other browser storage intact. New Rust draft records store source
and entrypoint together; existing raw drafts migrate as full programs without parsing their source.

Assembly versions the application loading graph with one deterministic `blr_app` query revision
derived from verified source hashes. Entry scripts, nested modules, module workers, runtime-frame
documents and stylesheets use that revision, including split vendored ESM dependencies. Source lock
hashes describe the original inputs; the artifact manifest hashes the transformed output. Both
runtime frame URLs accept one optional lowercase 64-hex `blr_app` value alongside their existing run
parameters; malformed, duplicate and unknown query fields still fail before startup. The build
parses JavaScript and HTML and rejects unsupported application loading edges instead of leaving them
silently unversioned. The already-qualified isolation bootstrap is an explicit SHA-256-pinned opaque
node, preserved byte-for-byte; changes require re-auditing its stable service-worker edge and
updating the accepted hash. Service-worker registration in other application modules is rejected
until explicitly supported. Independently pinned runtime/compiler payloads and data URLs keep their
existing integrity mechanisms. Exact publication verification reproduces the transformation. A fresh
entry document can consequently load one application revision even while the previous worker
controls the page. An already open document continues its current revision until navigation; this
does not force a reload or clear saved drafts.

The headless v1 path is transient: each run records baseline object, mesh and material identities,
tracks newly created IDs, and removes those exact IDs on completion. Success requires the baseline
inventories to match. If cleanup is uncertain, later scene calls in that runtime are rejected. A
canceled headless run discards its active guest or runtime frame before retry.

Rust and Python examples run through either the persistent Blender editor or the headless GLB
workflow. Each of the four examples has both languages, with separate per-example drafts. Python
executes real `bpy` code on Blender's owner thread in a fresh `playground.py` namespace. Source is
limited to 256 KiB; stdout, stderr and traceback are each capped at 64 KiB of UTF-8 by the bridge.
The page's diagnostics panel separately keeps only the newest 48 Ki (49,152) characters of its
serialized entry history, counted as JavaScript UTF-16 code units rather than bytes. Oldest entries
are removed first. Open disclosure groups use explicit emission classes; their headers are outside
that history cap. Within a group, known headless Blender startup notices (unloaded add-ons,
Freestyle, `addons_core`, the Python binary and font data paths) and the `wasm-ld` linker command
fold behind closed, counted toggles whose labels are also outside the cap. Errors, warnings, guest
boundary lines and compiler diagnostics never fold, and the panel's text content keeps every entry.
Run durations use the page's monotonic clock and freeze on completion, failure or cancellation. Rust
compile includes compiler preparation. Blender execution starts after compilation and includes only
the runtime startup still pending then, so an editor that finished starting during a long compile
adds nothing. Preview measures the GLB preparation performed by that run. Phases not entered show
“—”; a later manual editor snapshot does not change a completed run's durations. The strip also
shows the run's compiled guest Wasm, its validated scene-command JSON (UTF-8) and its preview GLB in
bytes; Python runs produce no guest module or scene commands, and editor runs no GLB, so those cells
show “—”. The editor keeps its textarea as the source of truth beneath an inert local syntax
overlay; token-dense drafts limit styled tokens to bound DOM work, leaving the remaining source
visible as plain text. Headless runs return the `blr-python-scene-v1` envelope; editor runs return
`blr-python-scene-v2`, which adds the retired lease's `relinquished` count. Headless Python runs
discard their isolated frame after snapshotting. Python is trusted code with access to the current
Blender process, not a sandbox; source and output limits do not constrain arbitrary Blender,
filesystem or process side effects.

Download draft exports the current source as a `blr-playground-draft-v1` JSON record with its
example, language and, for Rust, entrypoint. Load draft file validates the complete record and
256 KiB UTF-8 source limit before opening it; a different edited target draft requires overwrite
confirmation. It does not run the imported source. Other drafts remain separate, and malformed
browser storage remains protected. The file-size bound includes JSON escaping overhead, so every
valid editor draft can round-trip.

For the editor, successful Rust or Python runs stage and validate a new scene before retiring the
old generated-object lease. Replacement removes only exact identities owned by that lease and keeps
separately created Blender objects. Leased data still used by other Blender data, such as a mesh
shared by an Alt-D duplicate, is preserved and relinquished; replacement and Clear generated objects
report that count as `relinquished`, and the editor keeps working. Clear generated objects remains
an optional explicit removal action. Compile, syntax, validation and bounded creation failures
preserve the previous lease. Cleanup uncertainty poisons the bridge and is fatal. A Python lease
tracks exact newly created Blender IDs (up to 4,096 per call), including objects and their data;
capture includes only new mesh objects, and a newly created non-mesh object makes capture fail and
triggers cleanup. Python can also mutate pre-existing objects or other Blender state, and those
arbitrary changes are not rolled back; failure cleanup covers only IDs created by the attempt. Once
dispatched on Blender's owner thread, Python cannot be hard-aborted. Stop therefore requires closing
the editor runtime; confirmation discards unsaved editor changes; declining keeps the run busy. In
the headless workflow, abort disposes the isolated runtime frame. Loading another Blender document
invalidates the old lease.

Snapshotting includes only mesh objects owned by the active generated lease, using their current geometry, names and linear object colors. Separately created Blender objects remain in the editor and are excluded from GLB export. The frontend cancels the browser's wheel default over the canvas without stopping event propagation; ordinary page scrolling remains available outside it. Whether Blender consistently consumes those events is part of browser qualification. The UI uses a Workbench viewport with gray Solid shading; tint metadata becomes materials in the browser GLB preview. These workflows do not establish EEVEE, Cycles, F12 rendering, general `.blend` round trips or the full native API. Browser workflows remain experimental.

## Source checks

The authoring library is generated privately whenever its shared domain, adapter, legacy module or
builder changes. Use the acquired compiler cache and an installed Playwright package with the
declared Node version; an optional `--chrome-executable` selects an existing browser:

```bash
node web/guest/tools/build_authoring_library.mjs --compiler-cache /absolute/compiler-cache --node-modules /absolute/node_modules
node web/guest/tools/build_authoring_library.mjs --check
python3 web/guest/tools/build_examples_manifest.py
```

The builder runs the exact pinned WASI compiler, remaps private source paths, disables debug
information and proves that a separate guest links and executes with the compiled library alone.
`libblr.build.json` privately records the Rust inputs, builder, complete executed browser compiler
and guest harness source closure, effective compiler-cache asset pins, and output hashes. Its
`inputs` entries name source files by repository path and compiler assets as
`compiler-cache/<cache path>`; these entries record the three asset sizes and hashes used by this
toolchain. The separate harness closure includes the complete asset lock, which is read by the
browser compiler. A build hashes each cached compiler asset before
launching the browser and serves those same verified bytes to it. The receipt does not include
itself, the rlib does not include the receipt, and the public `examples.json` binds the rlib and
compiler identities rather than the receipt digest. `--check` needs no browser or compiler cache
and rejects drift in any recorded source or effective asset pin. Regenerate `examples.json` with
the command above after the build; refresh explicit asset-lock pins only when generated public bytes
changed. After changing those pins, rebuild once more to bind the private receipt to the final lock
and verify that the library bytes remain identical. Only exact `libblr.rlib` receives the binary allowlist exception;
other Rust build products and the adapter/shared implementation sources remain prohibited. A
compiled rlib contains Rust metadata and machine code, so source omission is not an obfuscation
guarantee. The public example bodies necessarily remain editable/readable.

`--check` does not compile. The guest-compiler gate runs the builder's real build and consumer
probe into a fresh scratch directory with the same inputs, then requires the committed library and
receipt to be byte-identical to that rebuild. It never writes `web/guest/`:

```bash
node web/build/verify-authoring-library.mjs --compiler-cache /absolute/compiler-cache --node-modules /absolute/node_modules --chrome-executable /usr/bin/google-chrome
```

A shared `domain`, adapter or legacy-module construct that the pinned compiler rejects fails with
that compiler's diagnostic. A source, builder, receipt or library change without regeneration fails
as drift. The `source-checks` job isolates Cargo and rustup below `RUNNER_TEMP`. The
`guest-compiler` job acquires the size- and SHA-256-pinned compiler inputs with
`web/build/acquire.mjs` and installs Playwright from `scripts/asset_tools/package-lock.json`. It
uses `/usr/bin/google-chrome` when executable; otherwise it installs the locked Playwright Chromium
below `RUNNER_TEMP`, without sudo or system dependency installation, and omits
`--chrome-executable`. It logs the selected browser and version. Compiler inputs, browser downloads,
npm cache and build scratch stay below `RUNNER_TEMP`. The host needs Chromium's system libraries and
network access to the pinned inputs and browser downloads; where unavailable, run the command above
on a prepared host. `web/check.mjs` keeps the receipt-only check so it stays offline and
browser-free.

Use Node 24.22.1, Rust 1.92.0, and the selected Python from the private
[web workflow](../.github/workflows/web.yml). `PYO3_PYTHON` must name that Python for the bridge
check. `RUSTUP_TOOLCHAIN` selects Rust 1.92.0 over the repository's `rust-toolchain.toml`. From
the repository root:

```bash
npm ci --prefix web/build --ignore-scripts --no-audit --no-fund
RUSTUP_TOOLCHAIN=1.92.0 node web/check.mjs
```

This checks maintained JavaScript syntax, generated protocol limits, the source lock, guest
examples, all five host-compiled Rust adapter tests and protocol fixtures. A deliberately failing
adapter-test fixture verifies that the runner detects failures. The gate also checks
the private authoring-library receipt, offline runtime recipe fixtures, web tests,
bridge format/check/test/strict Clippy, and
dependency-deny gates. The exact-pinned parsers in `build/package-lock.json` are build tools and
are excluded from the public artifact. This is a source gate; it
does not build the Emscripten Blender runtime or prove browser execution.

To check that source files still match the artifact lock:

```bash
node web/build/verify-lock.mjs \
  --lock web/assets.lock.json \
  --site-root web/site \
  --guest-root web/guest \
  --protocol-root web/protocol \
  --notices-root web/notices
```

The lock also records the demo kit's published contract manifest under `inputs.demoKit`: its URL,
source commit, SHA-256 and the parsed manifest, whose two-space JSON reproduces the published bytes.
The lock check fails unless the `demo-kit/theme.js` and `demo-kit/tokens.css` pins equal the
manifest's sizes and hashes for contract version 1. Comparing the record with the published copy
needs the network and is report-only:

```bash
node web/build/demo-kit-manifest.mjs --lock web/assets.lock.json --fetch
```

Download the compiler inputs only into an explicit cache directory. Each file is pinned by size
and SHA-256 in the lock:

```bash
node web/build/acquire.mjs --lock web/assets.lock.json --cache-root /absolute/path/to/compiler-cache
```

The complete headless runtime build has many explicit, pinned inputs and writes outside the source
tree. Follow the [runtime build guide](runtime/README.md); do not substitute host Blender, a native
Cargo build, or a different Emscripten toolchain. Private native gallery generation remains in the
documentation tooling and does not feed the runnable Pages demo. These steps produce inputs; they
do not themselves establish new runtime or browser qualification.

The Blender editor uses the separate [GUI runtime guide](runtime/gui/README.md) for its source,
dependency, toolchain, cache and output steps. Pass its four-file output to the assembler's
`--gui-runtime-input` option together with the sibling receipt through `--gui-build-receipt`;
`--runtime-input` still supplies the preserved headless runtime.

## Artifact assembly and browser acceptance

Assembly takes explicit real input roots for the maintained site, guest, protocol, notices,
verified compiler cache and built runtime. It checks the exact source inventory, hashes, runtime
receipt, raw/gzip agreement, public-path policy and final artifact contents. The static showcase
route contains only a link to the runnable playground; no precomputed gallery assets are assembled.
The runtime input contains exactly `blender.js`, `blender.wasm`, `blender.wasm.gz` and
`runtime-input.json`. The runtime build records its pinned compressor and checks repeated output;
assembly verifies the supplied gzip decompresses to the pinned raw Wasm. Each pinned source is
read once, and the hashed bytes are the bytes written. The output path must be new. Assembly
stages in an owned `.<output>.assemble-<pid>-<random>` directory beside the output, claims the
output with `mkdir`, records that empty claim's device, inode and birth time in the stage, and
renames the complete stage onto the claim, so an interrupted run leaves the output absent, empty
or complete. The next run for the same output removes a staging directory only when its owner
record matches the current process's hostname, boot ID, user ID and PID namespace and
`kill(pid, 0)` reports that the recorded PID does not exist; it then also releases an empty output
directory whose device, inode and birth time equal the claim identity that stage recorded. An
empty output that a stale stage cannot prove is its claim, because the run stopped before
recording the identity or the directory was replaced, is refused with the reason and kept with
that stage until the output is removed by hand. Any other matching directory, including one whose
scope fields are missing or unreadable, is retained and reported. For example, after preparing
those inputs:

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

The runnable GLB preview still uses the pinned local model-viewer module, with its built-in neutral
environment lighting, PBR Neutral tone mapping and a contact shadow; its bundled dependencies and
notices remain part of the artifact.

The artifact allowlist intentionally includes readable frontend/helper sources and notices. It
excludes the private native crate, Cargo/build files, build scripts, repository metadata and source
maps. The compiled runtime may retain nonsecret source-location metadata. Source omission is not a
reverse-engineering guarantee.

Run browser acceptance against the assembled artifact using an installed Playwright module and the
pinned headless Chromium image. The runner uses explicit artifact/source/dependency/evidence paths,
network isolation, and verifies cleanup of the exact container it creates:

```bash
node web/tests/browser/run.mjs \
  --artifact /absolute/path/to/new-web-artifact \
  --source "$PWD/web/guest" \
  --node-modules /absolute/path/to/playwright/node_modules \
  --evidence /absolute/path/to/external/browser-evidence
```

Inspect the generated report and desktop/mobile captures. Browser results qualify only the tested
headless Chromium configuration and viewport.

## Deployed playground

The playground at <https://andrejorsula.github.io/blr/> is this assembled artifact, not the output of `.github/workflows/pages.yml`. A manual step commits a verified `assemble.mjs` output (with its `artifact-manifest.json`) as a standalone commit on the `demo-pages-20261012` branch of the public `AndrejOrsula/blr` repository; GitHub's managed branch publishing serves that branch. Its `showcase/` route is the hash-locked link back to the playground (`web/site/showcase/index.html`).

`pages.yml` instead runs `scripts/build_docs.sh` (default `--showcase-only`), whose gallery showcase
comes from `docs/site/showcase.html`; that page is the only gallery showcase. Both sites load the
demo kit from `web/site/demo-kit`; `build_docs.sh` copies those bytes, mapping only the kit font URL
as assembly does. Neither ships a favicon: both link the kit's site-root `/img/favicon.svg`, which
the portfolio host serves.

## Distribution boundary

The deployed runtime statically combines modified GPL Blender with this private bridge. Notices and an artifact allowlist do not resolve that gap.
