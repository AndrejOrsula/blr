# Asset verification

Use Node.js 26.13.1 and the committed npm lockfile. The pinned Khronos glTF Validator checks
standalone recipe GLBs. It does not run Blender or establish visual equivalence. Rust native tests
cover geometry, materials, textures, and render semantics. The validator rejects external GLB
resources without reading or fetching them. Errors, warnings, unsupported extensions, and
truncated reports fail validation. Each input gets a JSON report and SHA-256. Keep both with native
workflow evidence.

```bash
npm ci --prefix scripts/asset_tools --ignore-scripts --no-audit --no-fund
npm test --prefix scripts/asset_tools
node scripts/asset_tools/validate.mjs /absolute/path/to/asset.glb
```

Exit codes are 0 for success, 1 for read or validation failure, and 2 for no input. Node and this tool are
development requirements, not Rust runtime dependencies.
