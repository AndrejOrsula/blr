# Physical-GPU GUI acceptance

This harness tests the assembled artifact's Blender editor on a named physical NVIDIA GPU,
separately from the [headless suite](../README.md). It drives host Chrome through ANGLE/Vulkan on a
private authenticated Xvfb display, not the active desktop. The inventory-checking
[`server.mjs`](../server.mjs) installs nothing, changes no artifact bytes, and evaluates no Blender
frames. Only `deferred-preview-race` and `gui-startup-503` add network routes. Main-page evaluation
reads capabilities; worker probes read adapter identity. `rust-cone-rejection` alone writes a Python
probe into frame MEMFS; real keyboard input runs it in Blender's owner-thread console, then removes
temporary files and restores the area.

Requires an NVIDIA GPU and Vulkan ICD, host `google-chrome`, `Xvfb`, `xauth`, `mcookie`, `curl`,
`nvidia-smi`, Node and installed Playwright. From the repository root, pass the assembled
artifact's recorded manifest digest:

```sh
web/tests/browser/gpu/run.sh \
  --artifact /absolute/path/to/assembled-site \
  --manifest-sha256 <64-hex SHA-256 of the accepted artifact-manifest.json> \
  --node-modules /absolute/path/to/installed/playwright/node_modules \
  --evidence /absolute/path/to/external/gpu-evidence
```

Pass the digest recorded for the accepted artifact. The launcher refuses a changed artifact.
Optional
`--gpu REGEX` (default `RTX 4090`), `--chrome PATH` (default `/usr/bin/google-chrome`) and
`--phases a,b` go to `acceptance.mjs`; a subset is exploratory and exits 2. `VK_DRIVER_FILES`
overrides the NVIDIA ICD.

The launcher refuses an evidence directory that overlaps the artifact. It takes a free Xvfb display
from `:160` to `:199`. Before use, the localhost server must pass readiness and log its own probe.
Runs write
to unique `host-<UTC stamp>-<pid>/` directories. After startup checks, the EXIT trap stops the
display, server and profile users, removes the profile and records `cleanup.txt`, including on
failure or `SIGTERM`. `SIGKILL` bypasses cleanup.

## Phases and evidence

All 21 phases run in order, each recorded in `acceptance-report.json`:

1. `identity`, `startup`: exactly one selected NVIDIA CDP device, ANGLE/Vulkan, and a main-frame non-fallback WebGPU adapter.
1. `deferred-preview-race`: cancel a tower preview, start the orbiting-ring preview, then release model-viewer; the ring's 10-object summary, label and GLB remain correct past the canceled run's deadline.
1. `gui-startup-503`, `editor-start`: one GUI runtime manifest request gets HTTP 503 during a Rust tower run. Require the `GUI runtime manifest request failed (503)` note, diagnostics, `Complete · GLB fallback`, a 9-mesh download and no editor iframe; remove the route, then require editor startup and an NVIDIA worker adapter.
1. `rust-tower`, `snapshot-baseline`: Blender 5.2.2 tower has 9 objects, 73 vertices and 110 triangles; downloaded GLB has 9 distinct meshes with matching totals.
1. `rust-cone-rejection`: call `_blr_browser_probe.create_gui_scene` with radius1 `1.0`, depth `2.0`, radius2 `0.00001`. Require `RuntimeError: Value error: effective minimum primitive feature must be at least 0.0001 world units`; compare object name, pointer, session/data identity and transform, plus mesh name, identity, users, vertices, edges and polygons, exactly unchanged. A later owner-worker snapshot must match its predecessor and baseline GLB SHA-256. `cone-native-observation.json` stores the raw probe.
1. `viewport-orbit`, `edit-translate`: middle-drag changes the presented frame; `G X 1` shifts mesh GLB X bounds by +1 without changing Y/Z, topology or names. Select-all also moves startup camera, light and cube.
1. `edit-mode-reset-guard`, `linked-duplicate-reset`, `python-inspect-after-reset`: reset is rejected in Edit Mode; after Alt-D duplicates, reset removes generated objects while retaining user meshes; Python confirms distinct single-user duplicate meshes and no generated survivor.
1. `python-tower-parity`, `rust-replace`: Python tower matches Rust bounds within 1e-3 and topology; Rust replacement owns fresh meshes while user duplicates remain.
1. `document-load`, `document-load-reset`: Ctrl+N clears the lease and permits another run; Clear then removes generated objects, leaves only startup cube, disables Snapshot/Clear and keeps editor open.
1. `python-cancel`, `close-cancel-confirm-retry`, `device-loss`: cancellation closes and restart works; dismissed Close keeps editor, confirmed Close removes it and Retry works; killing this Chrome GPU process marks state uncertain, disables controls, and close/restart recovers.
1. `evidence-audit`: all served bytes match inventory; no unexpected page, console, HTTP or request failures. Only the exact GUI manifest 503 and its matching Chromium console error in `gui-startup-503` are allowed. Route-fulfilled bytes are not treated as served responses; aborts require exact matching evidence.

Exit 0 means all phases passed and cleanup left no residue; 1 means phase or cleanup failure; 2
means refused precondition or subset. `acceptance-exit.txt` records driver status and, when the
trap runs, final launcher status. Malformed PNG or GLB captures fail. The pure oracle tests
(`oracles.test.mjs`) run in `web/check.mjs`; acceptance phases require a physical NVIDIA GPU.

Captures use raw CDP `Page.captureScreenshot` clips. Real mouse input gives Blender focus. Frame
screenshots and evaluation do not return while Blender runs. Inspect editor, tower, edited tower,
duplicates, document-load, device-loss, and recovery captures with the report. Evidence qualifies
only that GPU, driver, Chrome build, and display. The race uses visible controls. Orbit checks for a
changed frame.

Replay an observation and verify the cone oracle rejects missing native error, changed identity or
changed geometry:

```sh
BLR_CONE_OBSERVATION=/absolute/path/to/cone-native-observation.json \
  node --test web/tests/browser/gpu/oracles.test.mjs
```
