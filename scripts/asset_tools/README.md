# Asset verification

Use Node.js 24.22.1 and the committed npm lockfile. This tool validates the standalone GLBs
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
