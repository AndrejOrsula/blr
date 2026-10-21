# Physical-GPU GUI acceptance

This harness qualifies the assembled artifact's Blender editor on a real NVIDIA GPU. The
[headless suite](../README.md) does not cover it. It drives host Google Chrome with WebGPU
through ANGLE/Vulkan on a private, authenticated Xvfb display that it owns, never the active
desktop. The pages come from the same inventory-checking static server (`../server.mjs`) the
headless suite uses. The harness installs nothing and changes no artifact byte. It performs no
Blender-frame evaluation. Only `deferred-preview-race` and `gui-startup-503` install named network
routes, described below. Main-page evaluation reads browser
capabilities; existing worker probes read adapter identity. During `rust-cone-rejection` only,
main-page evaluation writes a Python probe into the live frame's MEMFS and reads its JSON result.
Real keyboard input executes that probe in Blender's Python console on its owner thread; temporary
MEMFS files are removed and the area returns to the 3D viewport.

Requirements: an NVIDIA GPU with its Vulkan ICD, host `google-chrome`, `Xvfb`, `xauth`, `mcookie`,
`curl`, `nvidia-smi`, Node and an installed Playwright module (the directory that contains
`playwright/index.mjs`). Run it from the repository root:

```sh
web/tests/browser/gpu/run.sh \
  --artifact /absolute/path/to/assembled-site \
  --manifest-sha256 <64-hex SHA-256 of the accepted artifact-manifest.json> \
  --node-modules /absolute/path/to/installed/playwright/node_modules \
  --evidence /absolute/path/to/external/gpu-evidence
```

Pass the manifest digest recorded when the artifact was assembled, not one computed at launch,
so that a changed artifact is refused. Optional arguments go to `acceptance.mjs`:

- `--gpu REGEX` replaces the required device (default `RTX 4090`);
- `--chrome PATH` replaces `/usr/bin/google-chrome`, and `environment.txt` records its version;
- `--phases a,b` runs an exploratory subset.

`VK_DRIVER_FILES` overrides the NVIDIA ICD path.

The launcher refuses an evidence tree that overlaps the artifact. It takes the first display from
`:160` to `:199` whose Xvfb lock it wins, so concurrent launches retry rather than collide. The
server counts as ready only while it runs, answers the readiness probe and has logged a response to
its own request log, which it empties at startup, so a port that another process takes first is
retried too. Each run writes to its own `host-<UTC stamp>-<pid>/` directory. The argument and
artifact checks refuse before anything starts. After them, whenever the launcher exits, even after
an early failure or on `SIGTERM`, the EXIT trap stops the display, the server and every process
still using the profile, including Chrome left behind by a driver that died, then removes the
profile and records the result in `cleanup.txt`. A `SIGKILL` of the launcher itself bypasses that
trap.

## Phases and oracles

`acceptance.mjs` runs 21 phases in order. Each phase writes its result to `acceptance-report.json`
before the next starts.

1. `identity`: CDP `SystemInfo` reports exactly one GPU device, NVIDIA, matching `--gpu` and
   rendered through ANGLE/Vulkan.
1. `startup`: the page is cross-origin isolated by its service worker, and the main-frame WebGPU
   adapter is NVIDIA and not a fallback.
1. `deferred-preview-race`: hold exactly the app graph's versioned model-viewer request; cancel a
   tower run at `Preparing mesh preview`, start an orbiting-ring run, then release the request while
   the second preview is pending. Its 10-object summary, viewer label and downloaded GLB must all
   describe the ring: the meshes must be exactly `central star`, `tilted orbit` and `moon 0` to
   `moon 7`, in that order. State and download stay identical beyond the abandoned preview's
   15-second deadline. A CDP service-worker bypass and disabled cache apply only during this phase.
1. `gui-startup-503`: fulfil exactly one GUI runtime manifest request with HTTP 503 during a Rust
   tower run. The note names `GUI runtime manifest request failed (503)` and the Rust headless
   fallback; diagnostics confirm it. `Complete · GLB fallback`, a 9-mesh download and no editor
   iframe prove recovery through the fallback. Remove the route; the following `editor-start`
   phase retries startup successfully.
1. `editor-start`: the editor starts and its splash is dismissed by real input. At least one
   Blender worker reports an NVIDIA adapter that is not a fallback; workers that never yield are
   counted and skipped.
1. `rust-tower`: the layered tower runs in the live editor (9 objects, 73 vertices, 110 triangles,
   Blender 5.2.2).
1. `snapshot-baseline`: the downloaded GLB holds 9 distinct meshes with the same totals.
1. `rust-cone-rejection`: directly call `_blr_browser_probe.create_gui_scene` from Blender's
   owner-thread Python console with cone radius1 `1.0`, depth `2.0` and radius2 `0.00001`.
   This bypasses frontend validation by design: the headless suite already covers that validator,
   while this phase must prove the Rust bridge's own minimum-feature rejection. The native call
   raises exactly
   `Value error: effective minimum primitive feature must be at least 0.0001 world units` as a
   `RuntimeError`. Before/after inventories compare every Blender object's name, pointer,
   session identity, data identity and transform, and every mesh's name, identity, users, vertices,
   edges and polygons. They must match exactly. A subsequent normal UI owner-worker snapshot must
   match both the preceding snapshot and the baseline GLB SHA-256, proving the lease stays usable.
   `cone-native-observation.json` records the raw probe, including the exact error. No page error
   or additional console/HTTP exemption is allowed. The app's source and transport are unchanged.
1. `viewport-orbit`: a middle-drag changes the presented frame.
1. `edit-translate`: select all and `G X 1` move every mesh's GLB X bounds by +1, leaving Y, Z,
   topology and names unchanged.
1. `edit-mode-reset-guard`: a reset in Edit Mode is rejected and the objects stay.
1. `linked-duplicate-reset`: after Alt-D duplicates, the reset removes 9 objects, reports at least
   9 retained meshes as relinquished and logs the matching diagnostic.
1. `python-inspect-after-reset`: a Python inspection finds the 9 duplicates with distinct meshes,
   one user each, and no generated survivor.
1. `python-tower-parity`: the Python tower's GLB bounds match the Rust baseline within 1e-3, and
   its topology is equal.
1. `rust-replace`: a Rust run replaces the Python lease with 9 tower objects that own fresh meshes;
   the user's duplicates remain.
1. `document-load`: Ctrl+N clears the lease, the bridge resumes, Snapshot is disabled, the badge
   does not claim a ready scene, and a new run works.
1. `document-load-reset`: after document load and a fresh run, Clear removes 9 generated objects,
   reports zero missing/relinquished datablocks, disables Snapshot/Clear and keeps the editor open.
   Python inspection confirms only the startup cube remains as a mesh; a Rust run works again.
1. `python-cancel`: stopping a non-terminating Python run closes the editor after confirmation,
   and a restart runs.
1. `close-cancel-confirm-retry`: a dismissed Close keeps the editor; a confirmed Close removes it,
   and Retry runs.
1. `device-loss`: killing this run's Chrome GPU process yields the device-lost note, disables
   Snapshot, Clear and Start, and sets the badge to the uncertain state. Close and restart then
   recover.
1. `evidence-audit`: every served body matches the artifact inventory and completed. The page
   logged no page error or unexpected console/HTTP error. The sole exception is one HTTP 503 at
   the exact absolute `runtime/gui/manifest.json` URL during `gui-startup-503`, plus one Chromium
   console error at that URL and phase with the exact text
   `Failed to load resource: the server responded with a status of 503 (Service Unavailable)`.
   Both events are recorded under `intentionalFailures` in the audit details. Duplicate events
   fail, and so does a missing one once `gui-startup-503` has run. No served response is exempt:
   route-fulfilled 503 bytes never reach the shared server. Aborts are the only tolerated
   request failures; unmatched URLs, phases, status codes or console text fail.

Exit status: `0` only when all 21 phases ran in order and passed and cleanup left nothing behind,
`1` when a phase failed or an otherwise accepting run left a cleanup residue, and `2` for a phase
subset or a refused precondition. `acceptance-exit.txt` records the driver's exit
(`acceptance_exit`) before cleanup when the driver ran, and the launcher's final exit
(`launcher_exit`) after cleanup whenever the trap ran. Malformed PNG captures or GLB snapshots fail
their phase. The pure oracles (`oracles.mjs`) are covered by `oracles.test.mjs`, which
`web/check.mjs` runs; the phases themselves need the GPU.

Captures use raw CDP `Page.captureScreenshot` clips, and focus reaches the editor only through
real mouse input: Playwright's frame screenshots and frame evaluation never return while the
Blender frame runs. Inspect at least the editor, tower, edited tower, duplicates, document load,
device-loss and recovery captures alongside the report.

Limits: the select-all edit also moves the startup camera, light and cube; the orbit oracle is a
changed frame; and the run qualifies only the GPU, driver, Chrome build and display it ran on. The
race uses visible Cancel and example controls; it does not exercise arbitrary page-script mutation.

Replay a physical observation and prove the cone oracle rejects an absent native error, changed
object identity and changed geometry:

```sh
BLR_CONE_OBSERVATION=/absolute/path/to/cone-native-observation.json \
  node --test web/tests/browser/gpu/oracles.test.mjs
```
