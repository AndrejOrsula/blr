#!/usr/bin/env node
import path from 'node:path';
import {
  MAX_ARTIFACT_FILE, assertNoSymlinkPath, assertRealDirectory, listRegularFiles, parseArgs, readJson, safeRelative,
  validatePublicArtifactPath, validatePublicSourcePath, verifyFile,
} from './lib.mjs';

const GUI_FILES = ['blender.js', 'blender.wasm', 'blender.wasm.gz'];
const GUI_COMPRESSION_FIELDS = ['tool', 'node_version', 'zlib_version', 'level', 'mtime', 'command', 'raw_sha256', 'gzip_sha256'];
const SHA256 = /^[a-f0-9]{64}$/;
const GUI_BUILD_RECEIPT_MAX = 1024 * 1024;

function validateGuiPins(gui) {
  if (!gui || typeof gui !== 'object' || Array.isArray(gui)) throw new Error('GUI runtime pins are missing or malformed');
  if (JSON.stringify(Object.keys(gui).sort()) !== JSON.stringify([...GUI_FILES, 'compression', 'buildReceipt'].sort())) {
    throw new Error('GUI runtime pin inventory mismatch');
  }
  for (const name of GUI_FILES) {
    const pin = gui[name];
    const max = name === 'blender.wasm' ? 200 * 1024 * 1024 : name === 'blender.wasm.gz' ? MAX_ARTIFACT_FILE - 1 : MAX_ARTIFACT_FILE;
    if (!pin || !Number.isSafeInteger(pin.size) || pin.size <= 0 || pin.size > max || !SHA256.test(pin.sha256 ?? '')) {
      throw new Error(`GUI runtime pin missing or malformed: ${name}`);
    }
  }
  const buildReceipt = gui.buildReceipt;
  if (!buildReceipt || !Number.isSafeInteger(buildReceipt.size) || buildReceipt.size <= 0
    || buildReceipt.size > GUI_BUILD_RECEIPT_MAX || !SHA256.test(buildReceipt.sha256 ?? '')) {
    throw new Error('GUI build receipt pin missing or malformed');
  }
  const compression = gui.compression;
  if (!compression || JSON.stringify(Object.keys(compression).sort()) !== JSON.stringify([...GUI_COMPRESSION_FIELDS].sort())
    || compression.tool !== 'node' || typeof compression.node_version !== 'string' || !compression.node_version
    || typeof compression.zlib_version !== 'string' || !compression.zlib_version
    || compression.level !== 9 || compression.mtime !== 0
    || compression.command !== 'node zlib.gzipSync(level=9,mtime=0)'
    || compression.raw_sha256 !== gui['blender.wasm'].sha256
    || compression.gzip_sha256 !== gui['blender.wasm.gz'].sha256) {
    throw new Error('GUI deterministic gzip receipt pin is missing or malformed');
  }
}

async function main() {
  const args = parseArgs(process.argv.slice(2), ['lock', 'site-root', 'guest-root', 'protocol-root', 'notices-root']);
  const lock = await readJson(path.resolve(args.lock));
  if (lock.schema !== 'blr-web-assets-v1' || !Array.isArray(lock.files) || !Array.isArray(lock.downloads)) throw new Error('unsupported assets lock schema');
  const roots = {
    site: await assertRealDirectory(args['site-root']), guest: await assertRealDirectory(args['guest-root']),
    protocol: await assertRealDirectory(args['protocol-root']), notices: await assertRealDirectory(args['notices-root']),
  };
  const targets = new Set();
  const sourcePins = new Map();
  for (const entry of lock.files) {
    const target = safeRelative(entry.target);
    validatePublicArtifactPath(target, entry);
    if (targets.has(target)) throw new Error(`duplicate artifact target: ${target}`);
    targets.add(target);
    const match = /^(site|guest|protocol|notices):(.+)$/.exec(entry.source);
    if (!match) continue;
    const [, kind, relativeValue] = match;
    const relative = safeRelative(relativeValue);
    validatePublicSourcePath(relative, entry);
    const info = await verifyFile(await assertNoSymlinkPath(roots[kind], relative), { size: entry.size, sha256: entry.sha256 }, entry.source);
    sourcePins.set(entry.source, info);
  }

  for (const kind of Object.keys(roots)) {
    const pinned = lock.files.filter((entry) => entry.source.startsWith(`${kind}:`)).map((entry) => safeRelative(entry.source.slice(`${kind}:`.length)));
    const omitted = (lock.omitted?.[kind] ?? []).map(safeRelative);
    const expected = [...pinned, ...omitted];
    if (new Set(expected).size !== expected.length) throw new Error(`${kind} source inventory contains duplicates`);
    const actual = await listRegularFiles(roots[kind], { ignorePythonCaches: true });
    const allowed = new Set(expected);
    const extra = actual.filter((file) => !allowed.has(file));
    const missing = expected.filter((file) => !actual.includes(file));
    if (extra.length || missing.length) throw new Error(`${kind} source inventory mismatch; extra=${extra.join(',') || '-'} missing=${missing.join(',') || '-'}`);
  }

  for (const kind of Object.keys(roots)) {
    for (const omitted of lock.omitted?.[kind] ?? []) {
      const relative = safeRelative(omitted);
      if (lock.files.some((entry) => entry.source === `${kind}:${relative}`)) throw new Error(`omitted ${kind} source is also public: ${relative}`);
    }
  }
  const compilerManifestPath = 'compiler/cache-manifest.json';
  const compilerEntry = lock.files.find((entry) => entry.target === compilerManifestPath);
  if (!compilerEntry || !compilerEntry.source.startsWith('site:')) throw new Error('compiler cache manifest is missing from source allowlist');
  const manifestFile = path.join(roots.site, ...compilerEntry.source.slice('site:'.length).split('/'));
  const compilerManifest = await readJson(manifestFile);
  if (compilerManifest.schema !== 'blr-rust-compiler-assets-v1' || !Array.isArray(compilerManifest.assets)) throw new Error('unsupported compiler cache manifest');
  const compilerPins = [lock.cache?.compilerManifest, ...compilerManifest.assets.map((asset) => ({ path: asset.file, size: asset.bytes, sha256: asset.sha256 }))];
  if (JSON.stringify(compilerPins) !== JSON.stringify(lock.cache?.compilerAssets)) throw new Error('service-worker cache pins drift from compiler manifest');
  for (const pin of compilerPins) {
    if (!targets.has(pin.path)) throw new Error(`cache asset missing from public output allowlist: ${pin.path}`);
  }

  const downloads = new Map();
  for (const item of lock.downloads) {
    const file = safeRelative(item.path);
    if (downloads.has(file) || !/^https:\/\//.test(item.url) || !Number.isSafeInteger(item.size) || item.size <= 0 || !/^[a-f0-9]{64}$/.test(item.sha256)) {
      throw new Error(`invalid or repeated download pin: ${file}`);
    }
    downloads.set(file, { size: item.size, sha256: item.sha256 });
  }
  const compilerInputs = lock.files.filter((entry) => entry.source === 'external:compiler');
  if (compilerInputs.length !== downloads.size) throw new Error('compiler external input/download inventories differ');
  for (const entry of compilerInputs) {
    const pin = downloads.get(entry.path);
    if (!pin || pin.size !== entry.size || pin.sha256 !== entry.sha256) throw new Error(`compiler download pin mismatch: ${entry.path}`);
  }

  const runtime = lock.inputs?.runtime;
  for (const name of ['blender.js', 'blender.wasm', 'blender.wasm.gz']) {
    const pin = runtime?.[name];
    if (!pin || !Number.isSafeInteger(pin.size) || pin.size <= 0 || !/^[a-f0-9]{64}$/.test(pin.sha256)) throw new Error(`runtime pin missing or malformed: ${name}`);
  }
  const compression = runtime.compression;
  if (!compression || compression.tool !== 'node' || compression.level !== 9 || compression.mtime !== 0
    || compression.command !== 'node zlib.gzipSync(level=9,mtime=0)'
    || typeof compression.node_version !== 'string' || typeof compression.zlib_version !== 'string'
    || compression.raw_sha256 !== runtime['blender.wasm'].sha256
    || compression.gzip_sha256 !== runtime['blender.wasm.gz'].sha256) {
    throw new Error('runtime deterministic gzip receipt pin is missing or malformed');
  }
  const guiEnabled = Object.hasOwn(lock.inputs, 'guiRuntime');
  if (guiEnabled) {
    validateGuiPins(lock.inputs.guiRuntime);
    for (const target of ['runtime/gui/blender.js', 'runtime/gui/blender.wasm.gz', 'runtime/gui/manifest.json']) {
      validatePublicArtifactPath(target);
      if ([...targets].some((existing) => existing === target || existing.startsWith(`${target}/`) || target.startsWith(`${existing}/`))) {
        throw new Error(`GUI runtime target collides with lock artifact: ${target}`);
      }
    }
  }
  if (sourcePins.size === 0) throw new Error('lock has no pinned maintained source files');
  process.stdout.write(`${JSON.stringify({ schema: 'blr-web-lock-check-v1', sourceFiles: sourcePins.size, artifactPaths: targets.size + (guiEnabled ? 3 : 0), compilerDownloads: downloads.size, compilerCacheBytes: compilerPins.reduce((sum, pin) => sum + pin.size, 0), guiRuntime: guiEnabled, ok: true }, null, 2)}\n`);
}

main().catch((error) => { process.stderr.write(`${error.message}\n`); process.exitCode = 1; });
