# Browser acceptance

The suite exercises the assembled private artifact's headless GLB flow in pinned Chromium, using
installed Playwright read-only, an isolated container, and external evidence. It does not qualify
capability-based startup, Blender GUI, WebGPU, or physical GPU behavior; see
[physical-GPU GUI acceptance](gpu/README.md).

Run `web/build/assemble.mjs` to assemble the artifact. Before Docker, the runner checks inventory,
hashes, sizes, and safe paths; the server checks each response against that inventory. Include v2
`examples.json`, `libblr.rlib`, compatibility helper, compiler and Blender runtime. The matching
`web/guest` source root is mounted read-only for byte comparisons. Evidence paths must be canonical
and disjoint from the artifact.

Run from the repository root with canonical absolute paths:

```sh
node web/tests/browser/run.mjs \
  --artifact /absolute/path/to/assembled-site \
  --source "$PWD/web/guest" \
  --node-modules /absolute/path/to/installed/playwright/node_modules \
  --evidence /absolute/path/to/external/browser-evidence
```

The runner pins `mcr.microsoft.com/playwright@sha256:1507cbfc550a63a6b7396791ca4f00df17beb56342d2447b3f106c306f525579` (Playwright 1.65.1, Chromium 159.0.8154.6), desktop 1365×900 and mobile 390×844. Docker and the image must be available; the container installs nothing and makes no network requests.

The suite selects GLB preview mode and runs four maintained Rust and Python examples twice in mixed
order, comparing Blender geometry and colors. It covers draft migration, source edits, entrypoint
persistence, legacy programs, retries, cancellation, light/dark and mobile layouts, controls, theme
precedence, saved-draft recovery, malformed or oversized files, and focus. GUI startup or fallback,
persistent generated-scene replacement, user-Python cancellation, and GPU rendering remain untested.

`acceptance-report.json` records screenshots, Blender results, GLB hashes/geometry, isolation,
request/response, console, cancellation, and cleanup oracles. It separates setup-loaded compiler
modules from binaries deferred until Run. Intentional failures and aborts must match the exact
request, frame, document, and active run. Injected 503s need a one-use token; service-worker fetches
must reach EOF with artifact-pinned byte counts/hashes; decoder aborts must reconcile both outer
requests, Workers, and CDP targets; runtime aborts must match manifest-pinned assets and a successful
result or exact cancellation case. The report retains raw `ERR_ABORTED` states. URL patterns alone
do not excuse failures. Unmatched requests, unexpected console/page errors, HTTP failures, and
cleanup failures fail acceptance. Inspect `desktop-ready.png`, `desktop-success.png`,
`mobile-success.png`, and the four `layout-{desktop,mobile}-{light,dark}.png` captures.

Each run gets a unique directory. Docker and browser limits are 20 and 18 minutes; inspections and
cleanup each have 30 seconds. Cleanup targets the exact cidfile ID and verifies container absence;
ownership mismatch prevents removal. A missing ID leaves creation and absence unverified. Failures
retain logs and reports. `container.log` holds the container output and `container-cleanup.json`
records the run status and cleanup. The launcher exits with the suite's status; a failed cleanup
makes an otherwise passing run exit 1.

Run containment regression directly with `node web/tests/browser/artifact-path.test.mjs`.
The focused offline checks, also discovered by `web/check.mjs`, are:

```sh
node --test web/tests/browser/artifact-path.test.mjs web/tests/browser/artifact-inventory.test.mjs web/tests/browser/acceptance-oracles.test.mjs web/tests/browser/runner-preflight.test.mjs web/tests/browser/server-integrity.test.mjs web/tests/browser/docker-lifecycle.test.mjs web/tests/browser/child-deadline.test.mjs web/tests/browser/preview-module.test.mjs
```

They use temporary artifact trees, fake Docker and bounded local processes; no Docker or browser
is launched.
