import { safeRelative } from './lib.mjs';

export function generatedPins(lock, compilerManifest) {
  const cache = lock.cache;
  if (!cache || !Number.isSafeInteger(cache.maxRuntimeBytes) || !Number.isSafeInteger(cache.maxCompilerBytes)) {
    throw new Error('cache policy is missing explicit byte limits');
  }
  const runtime = ['blender.js', 'blender.wasm.gz'].map((name) => ({ path: `runtime/${name}`, ...lock.inputs.runtime[name] }));
  const compilerManifestAssets = compilerManifest.assets.map((asset) => ({ path: asset.file, size: asset.bytes, sha256: asset.sha256 }));
  const compiler = [cache.compilerManifest, ...compilerManifestAssets];
  const normalize = (entries) => entries.map((entry) => ({ path: entry.path, size: entry.size, sha256: entry.sha256 }));
  if (JSON.stringify(normalize(compiler)) !== JSON.stringify(normalize(cache.compilerAssets))) {
    throw new Error('compiler service-worker pins differ from cache-manifest.json');
  }
  for (const entry of [...runtime, ...compiler]) {
    safeRelative(entry.path);
    if (!Number.isSafeInteger(entry.size) || entry.size <= 0 || !/^[a-f0-9]{64}$/.test(entry.sha256)) throw new Error(`invalid cache pin: ${entry.path}`);
    const listed = lock.files.some((file) => file.target === entry.path && file.size === entry.size && file.sha256 === entry.sha256)
      || runtime.some((file) => file.path === entry.path && file.size === entry.size && file.sha256 === entry.sha256);
    if (!listed) throw new Error(`cache pin is absent from artifact allowlist: ${entry.path}`);
  }
  const sum = (entries) => entries.reduce((total, item) => total + item.size, 0);
  if (sum(runtime) > cache.maxRuntimeBytes || sum(compiler) > cache.maxCompilerBytes) throw new Error('declared cache pins exceed configured byte budget');
  const mapRows = (entries) => entries.map(({ path: name, size, sha256 }) => `  [\`${'${scopePath}'}${name}\`, { size: ${size}, sha256: ${JSON.stringify(sha256)} }],`).join('\n');
  return [
    `const runtimeAssets = new Map([\n${mapRows(runtime)}\n]);`,
    `const maxRuntimeCacheBytes = ${cache.maxRuntimeBytes};`,
    `const compilerAssets = new Map([\n${mapRows(compiler)}\n]);`,
    `const maxCompilerCacheBytes = ${cache.maxCompilerBytes};`,
  ].join('\n');
}
