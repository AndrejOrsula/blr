# Asset verification

Use Node.js 26.13.1 with the committed npm lockfile. The pinned Khronos glTF Validator checks
standalone recipe GLBs; it does not run Blender or establish visual equivalence. Native Rust tests
cover geometry, materials, textures, and render semantics. Validation rejects external resources,
errors, warnings, unsupported extensions, and truncated reports without fetching resources. Each
input produces a JSON report and SHA-256; retain both with workflow evidence.

```bash
npm ci --prefix scripts/asset_tools --ignore-scripts --no-audit --no-fund
npm test --prefix scripts/asset_tools
node scripts/asset_tools/validate.mjs /absolute/path/to/asset.glb
```

Exit codes: 0 success, 1 read or validation failure, 2 no input. Node is a development requirement,
not a Rust runtime dependency.
