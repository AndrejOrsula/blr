# Browser acceptance

This suite checks the assembled private web artifact's headless GLB workflow in a pinned Chromium
container. It uses the installed Playwright module as an explicit read-only input, runs the static
server and browser in one isolated container, and writes reports, downloads, logs, cleanup proof,
and screenshots to an external evidence directory. The capability probe and editor GUI require the
[physical-GPU GUI acceptance](gpu/README.md); the headless run does not qualify them.

Build the site artifact with `web/build/assemble.mjs` first. Before Docker starts, the runner checks the exact artifact file inventory against `artifact-manifest.json`, rejecting unsafe or duplicate paths, symlinks, missing files, extra files, size mismatches, and SHA-256 mismatches. The manifest itself is excluded from its file list and its digest is passed to the container. The server checks every response body against that frozen inventory and records the expected and served digests; acceptance fails if any body differs or any request is incomplete. The artifact must contain the v2 `examples.json`, compiled `libblr.rlib`, compatibility helper and pinned compiler and Blender runtime files. The matching `web/guest` source root supplies exact manifest source and library bytes for comparison and is mounted read-only. The suite checks shared native `blr::domain` scene functions plus legacy full programs using `blr::Scene` or `mod blr_demo;`, with an explicit entrypoint for each.

Before creating the evidence directory, the runner resolves existing path components (including symlink parents) and rejects evidence paths that overlap the artifact tree in either direction. This keeps evidence writes from changing the immutable inventory being accepted.

Run from the repository root, replacing the example input paths with canonical absolute paths:

```sh
node web/tests/browser/run.mjs \
  --artifact /absolute/path/to/assembled-site \
  --source "$PWD/web/guest" \
  --node-modules /absolute/path/to/installed/playwright/node_modules \
  --evidence /absolute/path/to/external/browser-evidence
```

Run the static-server containment regression separately with `node web/tests/browser/artifact-path.test.mjs`. It verifies traversal rejection and rejects symlinks that resolve outside the mounted artifact.

The runner explicitly selects the page's **GLB preview** mode after startup and after each reload,
then confirms no Blender GUI iframe starts. It runs all four maintained examples twice in each
language, in mixed orders, and compares actual Blender geometry and colors between Rust and Python.
It also checks edited-source output, saved-draft migration, entrypoint persistence/reset, legacy
full programs, and retries after transient failures and cancellation. It does not qualify
capability-based initial mode selection, startup fallback, persistent generated-scene replacement,
the Blender GUI, WebGPU rendering, user-Python cancellation, or physical GPU behavior.

The runner uses `mcr.microsoft.com/playwright@sha256:1507cbfc550a63a6b7396791ca4f00df17beb56342d2447b3f106c306f525579` (Playwright 1.65.1, Chromium 159.0.8154.6), headless Chromium, software/browser rendering, a headerless localhost server, desktop viewport 1365×900, and mobile viewport 390×844. It requires Docker and the pinned image to be available locally. It installs nothing and makes no network requests from the acceptance container.

`acceptance-report.json` captures request/response and console oracles, explicit headless GLB mode selection, example runs, guest isolation proof, Blender identity and object results, GLB hashes and geometry, cancellation/retry behavior, and screenshots. It records compiler JavaScript modules loaded during page setup separately from compiler and Blender binaries, which must wait for Run. Each intentional injected HTTP 503 carries a unique one-use response token through the service worker; the token binds the exact outer Playwright `Request`, frame, document, and active app or runtime run. Response headers do not mark a request complete before `requestfinished` or `requestfailed`. An aborted startup examples-manifest, helper or authoring-library request is classified only when all three exact Requests have unique same-document fetches, exact artifact byte counts at EOF, no retry/error/cancel, and successful `Ready` after the reads; helper and library URLs must carry their manifest digests. An aborted compiler-manifest, compiler, or sysroot request can also be classified only when one exact page fetch in the same frame, document, and run returned HTTP 200 from the service worker, read the full artifact-pinned byte count to EOF without an error, cancellation, or aborted signal, and the same run completed with the pinned compiler. Decoder-Wasm aborts are classified as a complete group only when exactly two outer Requests in one frame/document/run/capture have terminal states, returned HTTP 200 from the service worker, and correspond by complete counts to exactly two decoder Workers, dedicated CDP targets, and target requests; the only outer failures may be ERR_ABORTED. Both assets must be exactly rustc and sysroot, and each target must report exact artifact-pinned decoder bytes/hash plus its Worker’s completed verification, ready, decode, and result messages. Each inner target request must finish normally or report exact canceled ERR_ABORTED; other or missing terminal states fail. The report records each outer Request’s terminal state and the whole group, makes no invented per-Request-to-Worker assignment, and classifies only failed Requests; an outer Request that finished normally stays ordinary. Runtime manifest, Blender loader, and compressed-Wasm aborts require an exact runtime iframe request and fetch/EOF identity. The manifest body must match its artifact SHA-256; loader and compressed-Wasm bodies must match the manifest pins; decompressed Wasm must pass its manifest hash; and the same runtime frame and run must exit successfully with a validated scene result. A runtime-manifest abort in the deliberately canceled Blender run, which has no exit or result, is classified only when its exact iframe fetch read the artifact-pinned manifest bytes and SHA-256 to EOF and the recorded cancellation owns that runtime run and frame. The report retains each raw `ERR_ABORTED`; unmatched requests remain failures. Other intentional aborts must bind the exact request to a recorded run cancellation, detached runtime frame, replaced document, or consumed injected-failure token; URL shape alone is insufficient. Requests created during cancellation are eligible only inside a bounded intent tied to the exact owning app run, runtime run, and already-resolved frame. Rust fixtures prove their declared production stage: compiler syntax failure, guest Worker failure, guest Wasm-policy rejection before Worker creation, Rust scene-output parsing, or downstream browser bridge validation. Successful Rust/guest fixtures require the pinned compiler. Bridge validation also proves no Blender runtime assets were requested, and every failure fixture rejects a successful scene result. Any other page error, console error, external request, failing HTTP response, failed request, or cleanup failure fails the run. Inspect `desktop-ready.png`, `desktop-success.png`, and `mobile-success.png` alongside the report.

The maintained browser flow also checks the runnable-first layout before Run and writes four
additional screenshots: `layout-desktop-light.png`, `layout-desktop-dark.png`,
`layout-mobile-light.png`, and `layout-mobile-dark.png`. The report records viewport overflow,
initial editor/preview visibility, labeled example/language/Run controls, removal of static gallery
links, portfolio links, keyboard focus and About disclosure behavior, demo-kit hash theme events,
the scheme precedence (embedding page, then fragment, then saved `theme` choice, then dark regardless
of the system preference), the header toggle (aligned in each capture, flips and saves the scheme,
drops a `#light`/`#dark` fragment, updates `theme-color`, hidden in a same-origin embed), and the
locally loaded Inter font. After a real scene preview settles, it checks the
computed preview host backgrounds against the light and dark kit tokens; this does not claim GPU
rendering. The helper restores the page hash, saved scheme, emulated color scheme, viewport, and focused element
before the existing runtime request correlation phases continue. The existing strict artifact
inventory and raw Request failure oracle remain authoritative.

Portable-draft acceptance downloads and reloads Rust and Python drafts, including a full-size Rust
draft and its entrypoint. It checks canceled overwrites, malformed and oversized files, offscreen
example activation, per-example draft isolation, malformed-storage preservation and recovery after
Reset. Reverse-tab focus follows the language and entrypoint controls, while streaming diagnostics
remain outside a live region. The helper restores edited drafts, pending autosaves and original
local storage before runtime acceptance continues; loading a draft never executes it.

Each run gets a unique child directory. Docker execution is bounded to 20 minutes; each ownership inspection and cleanup command is bounded to 30 seconds. After Docker exits or times out, the runner polls its private cidfile for up to 10 seconds to allow a late container ID write. The browser child is bounded to 18 minutes. Timed-out child process groups receive `SIGTERM`, then `SIGKILL` after a two-second grace period, with a further bounded wait. The runner removes only the exact valid container ID returned through its private Docker cidfile, then verifies that ID is absent. A successful inspection must match that ID and this run's label; if inspection itself fails or times out, cleanup still attempts only the exact cidfile ID. A positive ownership mismatch prevents removal. If no valid ID appears, creation state and absence remain unverified; the runner does not attempt broad cleanup or claim the container is gone. Cleanup failure is retained in `container-cleanup.json` and fails the run. A failed acceptance retains its logs and report for diagnosis.

The focused offline regressions run through `web/check.mjs` discovery and can also run directly:

```sh
node --test web/tests/browser/artifact-path.test.mjs web/tests/browser/artifact-inventory.test.mjs web/tests/browser/acceptance-oracles.test.mjs web/tests/browser/runner-preflight.test.mjs web/tests/browser/server-integrity.test.mjs web/tests/browser/docker-lifecycle.test.mjs web/tests/browser/child-deadline.test.mjs web/tests/browser/preview-module.test.mjs
```

These fixtures use temporary artifact trees, a fake Docker command adapter, and bounded local child processes. They do not require Docker or launch a browser.
