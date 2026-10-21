# Physical-GPU GUI acceptance

This harness qualifies the assembled artifact's Blender editor on a real NVIDIA GPU. The
[headless suite](../README.md) does not cover it. It drives host Google Chrome with WebGPU
through ANGLE/Vulkan on a private, authenticated Xvfb display that it owns, never the active
desktop. The pages come from the same inventory-checking static server (`../server.mjs`) the
headless suite uses. The harness installs nothing, changes no artifact byte and injects nothing
into the page.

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
retried too. Each run writes to its own `host-<UTC stamp>-<pid>/` directory. When the launcher
exits, even after an early failure, the EXIT trap stops the display, the server and every process
still using the profile, including Chrome left behind by a driver that died, then removes the
profile and records the result in `cleanup.txt`. A forced kill of the launcher itself bypasses that
trap.

## Phases and oracles

`acceptance.mjs` runs 17 phases in order. Each phase writes its result to `acceptance-report.json`
before the next starts.

1. `identity`: CDP `SystemInfo` reports exactly one GPU device, NVIDIA, matching `--gpu` and
   rendered through ANGLE/Vulkan.
1. `startup`: the page is cross-origin isolated by its service worker, and the main-frame WebGPU
   adapter is NVIDIA and not a fallback.
1. `editor-start`: the editor starts and its splash is dismissed by real input. At least one
   Blender worker reports an NVIDIA adapter that is not a fallback; workers that never yield are
   counted and skipped.
1. `rust-tower`: the layered tower runs in the live editor (9 objects, 73 vertices, 110 triangles,
   Blender 5.2.2).
1. `snapshot-baseline`: the downloaded GLB holds 9 distinct meshes with the same totals.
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
1. `python-cancel`: stopping a non-terminating Python run closes the editor after confirmation,
   and a restart runs.
1. `close-cancel-confirm-retry`: a dismissed Close keeps the editor; a confirmed Close removes it,
   and Retry runs.
1. `device-loss`: killing this run's Chrome GPU process yields the device-lost note, disables
   Snapshot, Clear and Start, and sets the badge to the uncertain state. Close and restart then
   recover.
1. `evidence-audit`: every served body matches the artifact inventory and completed. The page
   logged no page error, console error or HTTP error. Aborts are the only request failures.

Exit status: `0` only when all 17 phases ran in order and passed and cleanup left nothing behind,
`1` when a phase failed or an otherwise accepting run left a cleanup residue, and `2` for a phase
subset or a refused precondition. Malformed PNG captures or GLB snapshots fail their phase. The
pure oracles (`oracles.mjs`) are covered by `oracles.test.mjs`, which `web/check.mjs` runs; the
phases themselves need the GPU.

Captures use raw CDP `Page.captureScreenshot` clips, and focus reaches the editor only through
real mouse input: Playwright's frame screenshots and frame evaluation never return while the
Blender frame runs. Inspect at least the editor, tower, edited tower, duplicates, document load,
device-loss and recovery captures alongside the report.

Limits: the select-all edit also moves the startup camera, light and cube; the orbit oracle is a
changed frame; and the run qualifies only the GPU, driver, Chrome build and display it ran on. The
harness has no deferred-preview race, injected startup failure or direct bridge rejection phase.
