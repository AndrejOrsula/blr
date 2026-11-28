# Browser tests

`run.mjs` tests the assembled site's headless GLB flow in pinned Chromium. It uses installed
Playwright read-only and writes evidence outside the artifact. It does not test Blender GUI startup,
fallback, WebGPU or physical GPU behavior. Optional hardware acceptance for those paths is described
in the [physical-GPU GUI run](gpu/README.md).

## Run the browser suite

First assemble the site with `web/build/assemble.mjs`. The browser runner checks artifact inventory,
hashes, sizes and safe paths before Docker starts; its server checks each response. The artifact
must include v2 `examples.json`, `libblr.rlib`, the compatibility helper, compiler and Blender
runtime. Mount matching `web/guest` source read-only for byte comparisons. Keep evidence outside
and separate from the artifact.

From the repository root, pass canonical absolute paths:

```sh
node web/tests/browser/run.mjs \
  --artifact /absolute/path/to/assembled-site \
  --source "$PWD/web/guest" \
  --node-modules /absolute/path/to/installed/playwright/node_modules \
  --evidence /absolute/path/to/external/browser-evidence
```

The runner uses `mcr.microsoft.com/playwright@sha256:1507cbfc550a63a6b7396791ca4f00df17beb56342d2447b3f106c306f525579` (Playwright 1.65.1, Chromium 159.0.8154.6), desktop 1365×900 and mobile 390×844. Docker and the image must already be available. The container installs nothing and makes no network requests.

The suite selects GLB preview and runs four maintained Rust and Python examples twice in mixed
order, comparing Blender geometry and colors. It also checks draft migration, source edits,
entrypoint persistence, legacy programs, retries, cancellation, light/dark and mobile layouts,
controls, theme precedence, saved-draft recovery, malformed or oversized files, and focus. It
does not cover GUI startup or fallback, generated-scene replacement, user-Python cancellation, or
GPU rendering. Results apply only to the pinned artifact and Chromium environment described here.

`acceptance-report.json` records screenshots, Blender results, GLB hashes and geometry, isolation,
network traffic, console, cancellation and cleanup. It distinguishes compiler modules loaded at
setup from binaries loaded on Run. Intentional failures and aborts must match the request, frame,
document and active run; injected 503s need a one-use token. Service-worker fetches must finish and
match artifact-pinned byte counts and hashes. Decoder aborts must reconcile both outer requests,
Workers and CDP targets. Runtime aborts must match manifest-pinned assets and either a successful
result or the exact cancellation case. The report keeps raw `ERR_ABORTED` states. URL patterns do
not excuse failures. Unmatched requests, unexpected console/page errors, HTTP errors or cleanup
failures fail the run. Inspect `desktop-ready.png`, `desktop-success.png`, `mobile-success.png`,
and `layout-{desktop,mobile}-{light,dark}.png`.

Each run gets a unique directory. Docker and browser limits are 20 and 18 minutes; inspection and
cleanup limits are 30 seconds each. Cleanup removes the exact cidfile ID and verifies the container
is gone. Ownership mismatch prevents removal; a missing ID leaves creation and absence unverified.
Failures keep logs and reports. `acceptance-exit.txt` records driver and launcher statuses. Exit 0
means every phase passed and cleanup is clear; exit 1 means a phase or cleanup failed; exit 2 means
a precondition failed or the requested phase subset was refused.

Run the containment regression with `node web/tests/browser/artifact-path.test.mjs`. `web/check.mjs`
also finds these focused offline checks:

```sh
node --test web/tests/browser/artifact-path.test.mjs web/tests/browser/artifact-inventory.test.mjs web/tests/browser/acceptance-oracles.test.mjs web/tests/browser/runner-preflight.test.mjs web/tests/browser/server-integrity.test.mjs web/tests/browser/docker-lifecycle.test.mjs web/tests/browser/child-deadline.test.mjs web/tests/browser/preview-module.test.mjs
```

They use temporary artifact trees, fake Docker and bounded local processes.
