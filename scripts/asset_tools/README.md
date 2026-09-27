# Asset verification

Use Node.js 24.21.0 and the committed npm lockfile. This tool validates the standalone GLBs
produced by the Rust recipes; Rust native tests separately check geometry, material, texture and
render semantics. It does not run Blender or certify visual equivalence between renderers.

```bash
npm ci --prefix scripts/asset_tools --ignore-scripts --no-audit --no-fund
npm test --prefix scripts/asset_tools
node scripts/asset_tools/validate.mjs /absolute/path/to/asset.glb
```

The pinned [Khronos glTF Validator](https://github.com/KhronosGroup/glTF-Validator) emits one JSON
report and input SHA-256 per input. Errors, warnings, unsupported extensions and truncated reports
fail acceptance; other informational messages remain in the report. Inputs must be GLBs.
External resources are rejected instead of read or fetched. Exit 0 means every input
passed, exit 1 means a read/validation failure, and exit 2 means no input was supplied. Preserve
the reports with the native workflow evidence. Node and this tool are development requirements,
not dependencies of either Rust crate or their runtime.

## Local gallery

Generate all three recipes inside a qualified runtime. Use an existing writable parent, with
these output directories initially absent, and default resolution 256 for the capture fixture:

```bash
cargo run --locked -p blr --example procedural_asset -- --output /outputs/recipes/procedural_asset
cargo run --locked -p blr --example geometry_nodes -- --output /outputs/recipes/geometry_nodes
cargo run --locked -p blr --example camera_turntable -- --output /outputs/recipes/camera_turntable
```

On the host, point `BLR_GALLERY_INPUT` at that retained output root. The build checks the recipe
source hashes against this checkout; regenerate artifacts after changing recipe sources.
Set `BLR_NODE` when Node 24.21.0 is not the default executable. Use new/empty site and evidence
directories; the tools preserve existing output and reject symlinked artifact paths.

```bash
env BLR_GALLERY_INPUT=/absolute/path/to/recipes bash scripts/build_docs.sh /absolute/path/to/new-site
node scripts/asset_tools/node_modules/playwright/cli.js install chromium
node scripts/asset_tools/capture_site.mjs /absolute/path/to/new-site /absolute/path/to/new-evidence
```

To browse the artifact yourself, serve it locally and open `http://127.0.0.1:8000/`:

```bash
python3 -m http.server 8000 --bind 127.0.0.1 --directory /absolute/path/to/new-site
```

The gallery contains four variants: the prism, two node heights and the turntable asset. Budgets
are 8 MiB per variant, 24 MiB total artifacts, 1 MiB total preview PNGs and 2 MiB viewer code.
All file hashes, PNG dimensions, GLB structural validation and triangle counts must agree with
the manifests. Missing assets, source mismatches, unknown inventory and budget violations fail the
build. The synthetic adversarial fixtures in `gallery.test.mjs` prove build rejection behavior;
only the native Rust workflow tests prove Blender semantics.

The self-hosted [model-viewer 4.3.1](https://github.com/google/model-viewer) bundle is pinned by
the npm lockfile; its Apache-2.0 license is copied beside the bundle. The
[official loading documentation](https://modelviewer.dev/examples/loading/) describes the viewer's
poster and loading behavior. These recipes use embedded PNG resources without external decoders.
The viewer and selected model load only on user request. Precomputed variant controls do not run
Blender. Blender renders, static downloads and a no-JavaScript list remain available as fallbacks.

[Playwright 1.63.0](https://github.com/microsoft/playwright) is also pinned. The capture harness
uses its headless Chromium with ANGLE SwiftShader, fixed desktop/mobile viewports, reduced motion,
locale, pixel scale and camera. It checks `/` and `/blr/`, keyboard selection, download responses,
deferred model loading, JavaScript-disabled content and a deliberately blocked viewer. It records
browser/backend identity and unexpected console/network errors, and saves images outside source.
Inspect those images before accepting visual behavior. This is software browser evidence, not
native GPU evidence. No deployment is performed by these tools.
