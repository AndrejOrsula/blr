#!/usr/bin/env node
import { createHash } from 'node:crypto';
import { createReadStream } from 'node:fs';
import { lstat, mkdir, open, readFile, rm, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { generatedPins } from './cache-pins.mjs';
import { transformApplicationGraph } from './app-graph.mjs';
import { validateLockDemoKit } from './demo-kit.mjs';
import {
  DETERMINISTIC_GZIP_FIELDS, MAX_ARTIFACT_FILE, assertRealDirectory, compareText, createOwnedStage, digestFile, hasDeterministicGzipSettings, listRegularFiles, parseWebLayoutArgs, parseSourceSelector, publishOwnedStage, readJson, sameKeys, validateGuiCompressionPin,
  readPinnedFile, recoverStaleStages, requireNewOutput, safeRelative, verifyFile, verifyGzipExpansion,
  readPinnedAuthoringLibrary, validateAuthoringLibraryEntry, validatePublicArtifactPath,
  validatePublicSourcePath, verifyWasmRlib,
} from './lib.mjs';

const PRIVATE_REPO = /(?:https?:\/\/|git@)?(?:www\.)?(?:github\.com|raw\.githubusercontent\.com|githubusercontent\.com)[:/][^/:\s"'<>?#]+\/[^/\s"'<>?#]*[_-]private(?:\.git)?(?=$|[/?#\s"'<>])/i;
const PRIVATE_PATH = /(?:^|[\s"'=:(])\/(?:tmp|home|root|mnt\/data|workspace|workspaces)\/[^\s"'<>]*/im;
const PRIVATE_IDENTITY = /\b(?:source[_-]?identity|private[_-]?(?:source|repo(?:sitory)?|revision)(?:[_-]?(?:identity|revision))?|git[_-]?objects)/i;
const BINARY_ARTIFACT_EXTENSIONS = new Set(['.br', '.gz', '.wasm', '.woff2']);

async function sourcePath(base, value, entry) {
  const { kind, relative } = parseSourceSelector(value);
  const roots = { site: base.site, guest: base.guest, protocol: base.protocol, notices: base.notices };
  validatePublicSourcePath(relative, entry);
  return { root: roots[kind], relative, path: path.join(roots[kind], ...relative.split('/')) };
}

async function checkInventory(root, expected, label, { ignorePythonCaches = false } = {}) {
  if (new Set(expected).size !== expected.length) throw new Error(`${label} input inventory contains duplicate paths`);
  const actual = await listRegularFiles(root, { ignorePythonCaches });
  const allow = new Set(expected);
  const extra = actual.filter((file) => !allow.has(file));
  const missing = expected.filter((file) => !actual.includes(file));
  if (extra.length || missing.length) throw new Error(`${label} input inventory mismatch; extra=${extra.join(',') || '-'} missing=${missing.join(',') || '-'}`);
}

async function auditArtifact(root, lock) {
  for (const relative of await listRegularFiles(root)) {
    const lockEntry = lock.files.find((entry) => entry.target === relative);
    validatePublicArtifactPath(relative, lockEntry ?? { publicHelper: relative === 'blr_demo.rs' });
    if (relative === 'libblr.rlib') {
      if (!lockEntry || !validateAuthoringLibraryEntry(lockEntry)) throw new Error('unlocked public authoring library in artifact');
      const checked = await readPinnedAuthoringLibrary(path.join(root, relative), { size: lockEntry.size, sha256: lockEntry.sha256 }, relative);
      verifyWasmRlib(checked.bytes, relative);
      continue;
    }
    const bytes = await readFile(path.join(root, relative));
    if (BINARY_ARTIFACT_EXTENSIONS.has(path.posix.extname(relative).toLowerCase())) continue;
    const text = bytes.toString('utf8');
    if (PRIVATE_REPO.test(text) || PRIVATE_IDENTITY.test(text)) throw new Error(`private marker in artifact: ${relative}`);
    if (PRIVATE_PATH.test(text)) {
      const pin = relative === 'runtime/blender.js'
        ? lock.inputs.runtime?.['blender.js']
        : relative === 'runtime/gui/blender.js' ? lock.inputs.guiRuntime?.['blender.js'] : undefined;
      const knownRuntimeLoader = (relative === 'runtime/blender.js' || relative === 'runtime/gui/blender.js') && pin
        && pin.size === bytes.length && pin.sha256 === createHash('sha256').update(bytes).digest('hex');
      if (!knownRuntimeLoader) throw new Error(`private filesystem path in artifact: ${relative}`);
    }
    if (/sourceMappingURL\s*=/i.test(text)) {
      const vendorPin = lock.files.find((entry) => entry.target === 'vendor/model-viewer.min.js');
      const vendorBytes = relative === 'vendor/model-viewer.min.js' && vendorPin
        && vendorPin.size === bytes.length && vendorPin.sha256 === createHash('sha256').update(bytes).digest('hex');
      if (!vendorBytes) throw new Error(`source-map reference in artifact: ${relative}`);
    }
  }
}

const GUI_RUNTIME_FILES = ['blender.js', 'blender.wasm', 'blender.wasm.gz'];
const APPLICATION_GRAPH_BINARY_ASSETS = new Set(['demo-kit/Inter4.woff2']);
const SHA256 = /^[a-f0-9]{64}$/;
const SHA512 = /^[a-f0-9]{128}$/;
const GUI_BUILD_RECEIPT_MAX = 1024 * 1024;
const GUI_RUNTIME_RECEIPT_MAX = 64 * 1024;

function isDigest(value, pattern = SHA256) {
  return typeof value === 'string' && pattern.test(value);
}

function validPin(pin, label, maxSize = Number.MAX_SAFE_INTEGER) {
  if (!pin || !Number.isSafeInteger(pin.size) || pin.size <= 0 || pin.size > maxSize || !isDigest(pin.sha256)) {
    throw new Error(`invalid GUI runtime pin: ${label}`);
  }
}

function validateGuiPins(gui) {
  if (!gui || typeof gui !== 'object' || Array.isArray(gui)) throw new Error('GUI runtime pins are missing or malformed');
  const pinFields = [...GUI_RUNTIME_FILES, 'compression', 'buildReceipt'].sort();
  if (!sameKeys(gui, pinFields)) throw new Error('GUI runtime pin inventory mismatch');
  for (const name of GUI_RUNTIME_FILES) {
    const maximum = name === 'blender.wasm' ? 200 * 1024 * 1024 : name === 'blender.wasm.gz' ? MAX_ARTIFACT_FILE - 1 : MAX_ARTIFACT_FILE;
    validPin(gui[name], name, maximum);
  }
  validPin(gui.buildReceipt, 'build receipt', GUI_BUILD_RECEIPT_MAX);
  validateGuiCompressionPin(gui.compression, gui['blender.wasm'].sha256, gui['blender.wasm.gz'].sha256);
}

function validateGuiBuildReceipt(receipt, gui) {
  const commonFields = [
    'source_revision', 'source_patch_sha256', 'source_draft_receipt_sha256',
    'source_acquisition_receipt_sha256', 'source_inventory_sha256', 'configure_receipt_sha256',
    'bridge_archive_sha256', 'bridge_archive_size_bytes', 'bridge_receipt_sha256', 'bridge_attestation_sha256',
    'runtime_assets_manifest_sha256', 'compiled_lfs_hydration_receipt_sha256', 'archive_count',
    'webgpu_archives', 'emdawnwebgpu', 'build_script_sha256', 'build_log', 'outputs',
  ];
  const recipeV2 = receipt?.schema === 'blr-blender-gui-build-v2';
  const fields = recipeV2 ? [...commonFields, 'recipe_fingerprint_sha256'] : commonFields;
  if (!receipt || !['blr-blender-gui-build-v1', 'blr-blender-gui-build-v2'].includes(receipt.schema)
    || !sameKeys(receipt, [...fields, 'schema'])) throw new Error('invalid GUI build receipt schema or fields');
  for (const field of [
    'source_patch_sha256', 'source_draft_receipt_sha256', 'source_acquisition_receipt_sha256',
    'source_inventory_sha256', 'configure_receipt_sha256', 'bridge_archive_sha256',
    'bridge_receipt_sha256', 'bridge_attestation_sha256', 'runtime_assets_manifest_sha256',
    'compiled_lfs_hydration_receipt_sha256', 'build_script_sha256',
  ]) if (!isDigest(receipt[field])) throw new Error(`invalid GUI build receipt hash: ${field}`);
  if (recipeV2 && !isDigest(receipt.recipe_fingerprint_sha256)) {
    throw new Error('invalid GUI build receipt recipe fingerprint');
  }
  if (!Number.isSafeInteger(receipt.bridge_archive_size_bytes) || receipt.bridge_archive_size_bytes <= 0) throw new Error('invalid GUI build receipt bridge archive size');
  if (typeof receipt.source_revision !== 'string' || !receipt.source_revision) throw new Error('invalid GUI build receipt source revision');
  if (!sameKeys(receipt.build_log, ['size_bytes', 'sha256'])) {
    throw new Error('invalid GUI build log pin fields');
  }
  validPin({ size: receipt.build_log?.size_bytes, sha256: receipt.build_log?.sha256 }, 'build log');
  const emdawn = receipt.emdawnwebgpu;
  if (!sameKeys(emdawn, ['version', 'package_sha512', 'script_sha512'])
    || typeof emdawn.version !== 'string' || !emdawn.version
    || !isDigest(emdawn.package_sha512, SHA512) || !isDigest(emdawn.script_sha512, SHA512)) {
    throw new Error('invalid GUI build receipt emdawnwebgpu identity');
  }
  const archiveGroups = [['shaderc', 4], ['tint', 48], ['abseil', 9], ['spirv-tools', 2]];
  if (receipt.archive_count !== 63 || !Array.isArray(receipt.webgpu_archives) || receipt.webgpu_archives.length !== 63) throw new Error('invalid GUI build receipt archive inventory');
  const archivePaths = new Set();
  let archiveIndex = 0;
  for (const [group, count] of archiveGroups) for (let index = 0; index < count; index += 1) {
    const archive = receipt.webgpu_archives[archiveIndex];
    if (!sameKeys(archive, ['group', 'index', 'path', 'size_bytes', 'sha256'])
      || archive.index !== index || archive.group !== group
      || typeof archive.path !== 'string' || !path.isAbsolute(archive.path) || archive.path.includes('\\')
      || archive.path.includes('\0') || path.normalize(archive.path) !== archive.path) throw new Error(`invalid GUI build receipt archive: ${group}/${index}`);
    if (archivePaths.has(archive.path)) throw new Error(`duplicate GUI build receipt archive: ${archive.path}`);
    archivePaths.add(archive.path);
    validPin({ size: archive.size_bytes, sha256: archive.sha256 }, `WebGPU archive ${group}/${index}`);
    archiveIndex += 1;
  }
  const outputNames = [...GUI_RUNTIME_FILES, 'runtime-input.json'].sort();
  if (!sameKeys(receipt.outputs, outputNames)) {
    throw new Error('GUI build receipt output inventory mismatch');
  }
  for (const name of GUI_RUNTIME_FILES) {
    const pin = gui[name];
    const output = receipt.outputs[name];
    if (!sameKeys(output, ['size_bytes', 'sha256'])
      || output.size_bytes !== pin.size || output.sha256 !== pin.sha256) throw new Error(`GUI build receipt output pin mismatch: ${name}`);
  }
  const runtimeInputOutput = receipt.outputs['runtime-input.json'];
  if (!sameKeys(runtimeInputOutput, ['size_bytes', 'sha256'])) throw new Error('invalid GUI runtime-input output pin fields');
  validPin({ size: runtimeInputOutput.size_bytes, sha256: runtimeInputOutput.sha256 }, 'runtime-input.json', GUI_RUNTIME_RECEIPT_MAX);
}

async function readJsonBounded(file, maximumBytes, label) {
  const info = await lstat(file);
  if (!info.isFile() || info.isSymbolicLink()) throw new Error(`not a regular file: ${label}`);
  if (info.size > maximumBytes) throw new Error(`${label} exceeds ${maximumBytes}-byte JSON limit`);
  const chunks = [];
  let size = 0;
  for await (const chunk of createReadStream(file)) {
    size += chunk.length;
    if (size > maximumBytes) throw new Error(`${label} exceeds ${maximumBytes}-byte JSON limit`);
    chunks.push(chunk);
  }
  try { return JSON.parse(Buffer.concat(chunks, size).toString('utf8')); }
  catch (error) { throw new Error(`invalid JSON in ${label}: ${error.message}`); }
}

async function verifyRuntimeInput(runtimeRoot, runtimePins, label) {
  const file = path.join(runtimeRoot, 'runtime-input.json');
  const receipt = await readJsonBounded(file, GUI_RUNTIME_RECEIPT_MAX, `${label} runtime input receipt`);
  if (receipt.schema !== 'blr-runtime-input-v1'
    || !sameKeys(receipt, ['schema', 'files', 'compression'])
    || !sameKeys(receipt.files ?? {}, GUI_RUNTIME_FILES)) {
    throw new Error(`invalid ${label === 'GUI' ? 'GUI ' : ''}runtime input receipt schema or file inventory`);
  }
  for (const name of GUI_RUNTIME_FILES) {
    const pin = runtimePins[name];
    const runtimePin = receipt.files[name];
    if (!pin || !sameKeys(runtimePin, ['size', 'sha256'])
      || runtimePin.size !== pin.size || runtimePin.sha256 !== pin.sha256) {
      throw new Error(`${label === 'GUI' ? 'GUI ' : ''}runtime receipt pin mismatch: ${name}`);
    }
    await verifyFile(path.join(runtimeRoot, name), pin, `${label === 'GUI' ? 'runtime/gui' : 'runtime'}/${name}`);
  }
  const compression = receipt.compression;
  if (!sameKeys(compression, DETERMINISTIC_GZIP_FIELDS)
    || DETERMINISTIC_GZIP_FIELDS.some((field) => compression[field] !== runtimePins.compression?.[field])
    || !hasDeterministicGzipSettings(compression, runtimePins['blender.wasm'].sha256, runtimePins['blender.wasm.gz'].sha256)) {
    throw new Error(`${label === 'GUI' ? 'GUI ' : ''}deterministic gzip receipt does not match lock pins`);
  }
  await verifyGzipExpansion(path.join(runtimeRoot, 'blender.wasm.gz'), runtimePins['blender.wasm'],
    `${label === 'GUI' ? 'runtime/gui' : 'runtime'}/blender.wasm.gz`);
  return receipt;
}

async function verifyGuiRuntime(guiRoot, buildReceiptPath, guiPins, stage, lock) {
  validateGuiPins(guiPins);
  await checkInventory(guiRoot, [...GUI_RUNTIME_FILES, 'runtime-input.json'], 'GUI runtime');
  const receiptFile = path.resolve(buildReceiptPath);
  if (receiptFile !== `${guiRoot}.build-receipt.json`) throw new Error('GUI build receipt path must be the runtime input sibling receipt');
  await verifyFile(receiptFile, guiPins.buildReceipt, 'GUI build receipt');
  const buildReceipt = await readJsonBounded(receiptFile, GUI_BUILD_RECEIPT_MAX, 'GUI build receipt');
  validateGuiBuildReceipt(buildReceipt, guiPins);

  const runtimeReceiptFile = path.join(guiRoot, 'runtime-input.json');
  const runtimeReceiptOutput = buildReceipt.outputs['runtime-input.json'];
  const runtimeReceiptPin = { size: runtimeReceiptOutput.size_bytes, sha256: runtimeReceiptOutput.sha256 };
  validPin(runtimeReceiptPin, 'runtime-input.json', GUI_RUNTIME_RECEIPT_MAX);
  await verifyFile(runtimeReceiptFile, runtimeReceiptPin, 'GUI runtime input receipt');
  await verifyRuntimeInput(guiRoot, guiPins, 'GUI');
  const guiFiles = {};
  for (const name of GUI_RUNTIME_FILES) guiFiles[name] = guiPins[name];
  for (const name of ['blender.js', 'blender.wasm.gz']) {
    const target = path.join(stage, 'runtime', 'gui', name);
    await mkdir(path.dirname(target), { recursive: true });
    const bytes = await readFile(path.join(guiRoot, name));
    const handle = await open(target, 'wx', 0o644);
    try { await handle.writeFile(bytes); } finally { await handle.close(); }
    await verifyFile(target, guiPins[name], `runtime/gui/${name}`);
  }
  await writeFile(path.join(stage, 'runtime', 'gui', 'manifest.json'), `${JSON.stringify({ files: guiFiles }, null, 2)}\n`, { flag: 'wx', mode: 0o644 });
  return ['runtime/gui/blender.js', 'runtime/gui/blender.wasm.gz', 'runtime/gui/manifest.json'];
}

async function main() {
  const args = await parseWebLayoutArgs(process.argv.slice(2), ['compiler-input', 'runtime-input', 'out']);
  const lock = await readJson(args.lock);
  if (lock.schema !== 'blr-web-assets-v1' || !Array.isArray(lock.files) || !lock.inputs) throw new Error('unsupported assets lock schema');
  const guiEnabled = Object.hasOwn(lock.inputs, 'guiRuntime');
  if (guiEnabled !== Object.hasOwn(args, 'gui-runtime-input') || guiEnabled !== Object.hasOwn(args, 'gui-build-receipt')) {
    throw new Error(guiEnabled
      ? 'GUI runtime pins require --gui-runtime-input and --gui-build-receipt'
      : '--gui-runtime-input and --gui-build-receipt require GUI runtime pins');
  }
  if (guiEnabled) validateGuiPins(lock.inputs.guiRuntime);
  validateLockDemoKit(lock);
  const output = path.resolve(args.out);
  // An empty output left by an interrupted publication is accepted here and released below.
  await requireNewOutput(output, { allowInterruptedClaim: true });
  await assertRealDirectory(path.dirname(output), 'output parent');
  const base = {
    site: await assertRealDirectory(args['site-root']), guest: await assertRealDirectory(args['guest-root']),
    protocol: await assertRealDirectory(args['protocol-root']), notices: await assertRealDirectory(args['notices-root']),
  };
  const inputs = {
    compiler: await assertRealDirectory(args['compiler-input']), runtime: await assertRealDirectory(args['runtime-input']),
  };
  if (guiEnabled) inputs.guiRuntime = await assertRealDirectory(args['gui-runtime-input'], 'GUI runtime input');
  const allInputRoots = Object.values(inputs);
  if (new Set(allInputRoots).size !== allInputRoots.length) throw new Error('input roots must not alias');
  const outputCanonical = path.resolve(output);
  const maintainedRoots = Object.values(base);
  const protectedRoots = [...allInputRoots, ...maintainedRoots];
  if (protectedRoots.some((root) => outputCanonical === root || outputCanonical.startsWith(`${root}${path.sep}`) || root.startsWith(`${outputCanonical}${path.sep}`))) {
    throw new Error('output path aliases an input root');
  }
  if (guiEnabled && path.resolve(args['gui-build-receipt']) === path.resolve(args['gui-runtime-input'])) {
    throw new Error('GUI build receipt path aliases runtime input directory');
  }
  const recovery = await recoverStaleStages(output);
  for (const root of recovery.removed) process.stderr.write(`removed stale staging directory: ${root}\n`);
  if (recovery.releasedClaim) process.stderr.write(`released interrupted output claim: ${output}\n`);
  for (const { root, reason } of recovery.retained) process.stderr.write(`retained staging directory (${reason}): ${root}\n`);
  await requireNewOutput(output);
  const ownedStage = await createOwnedStage(output);
  const stage = ownedStage.artifact;
  let published = false;
  try {
    const expectedSite = [
      ...lock.files.filter((entry) => entry.source.startsWith('site:')).map((entry) => safeRelative(entry.source.slice('site:'.length))),
      ...(lock.omitted?.site ?? []).map(safeRelative),
    ];
    await checkInventory(base.site, expectedSite, 'site', { ignorePythonCaches: true });
    const expectedNotices = [
      ...lock.files.filter((entry) => entry.source.startsWith('notices:')).map((entry) => safeRelative(entry.source.slice('notices:'.length))),
      ...(lock.omitted?.notices ?? []).map(safeRelative),
    ];
    await checkInventory(base.notices, expectedNotices, 'notices', { ignorePythonCaches: true });
    for (const kind of ['guest', 'protocol']) {
      const expected = [
        ...lock.files.filter((entry) => entry.source.startsWith(`${kind}:`)).map((entry) => safeRelative(entry.source.slice(`${kind}:`.length))),
        ...(lock.omitted?.[kind] ?? []).map(safeRelative),
      ];
      await checkInventory(base[kind], expected, kind, { ignorePythonCaches: true });
    }
    const expectedCompiler = lock.files.filter((entry) => entry.source === 'external:compiler').map((entry) => safeRelative(entry.path));
    await checkInventory(inputs.compiler, expectedCompiler, 'compiler');
    await checkInventory(inputs.runtime, ['blender.js', 'blender.wasm', 'blender.wasm.gz', 'runtime-input.json'], 'runtime');
    const targets = new Set();
    const copied = [];
    const authoringEntries = [];
    for (const entry of lock.files) {
      const target = safeRelative(entry.target);
      if (validateAuthoringLibraryEntry(entry)) authoringEntries.push(entry);
      validatePublicArtifactPath(target, entry);
      if (targets.has(target)) throw new Error(`artifact path collision: ${target}`);
      targets.add(target);
      let sourceRoot;
      let sourceRelative;
      if (entry.source.startsWith('external:')) {
        const category = entry.source.slice('external:'.length);
        if (!Object.hasOwn(inputs, category)) throw new Error(`unknown external input: ${category}`);
        sourceRoot = inputs[category];
        sourceRelative = safeRelative(entry.path);
      } else {
        const selected = await sourcePath(base, entry.source, entry);
        sourceRoot = selected.root;
        sourceRelative = selected.relative;
      }
      const source = path.join(sourceRoot, ...sourceRelative.split('/'));
      const pin = { size: entry.size, sha256: entry.sha256 };
      const destination = path.join(stage, ...target.split('/'));
      await mkdir(path.dirname(destination), { recursive: true });
      const authoringLibrary = validateAuthoringLibraryEntry(entry);
      let bytes;
      // Write exactly the bytes that were hashed; the source is never reopened after verification.
      if (authoringLibrary) bytes = (await readPinnedAuthoringLibrary(source, pin, `${entry.source}/${sourceRelative}`)).bytes;
      else bytes = (await readPinnedFile(source, pin, `${entry.source}/${sourceRelative}`)).bytes;
      if (authoringLibrary) verifyWasmRlib(bytes, target);
      const handle = await open(destination, 'wx', 0o644);
      try { await handle.writeFile(bytes); } finally { await handle.close(); }
      copied.push(target);
    }
    if (authoringEntries.length > 1) throw new Error('lock has multiple public authoring library entries');

    const applicationSources = new Map();
    for (const entry of lock.files.filter((candidate) => candidate.source.startsWith('site:')
      && (/\.(?:js|html|css)$/i.test(candidate.target) || APPLICATION_GRAPH_BINARY_ASSETS.has(candidate.target)))) {
      const target = safeRelative(entry.target);
      applicationSources.set(target, {
        bytes: await readFile(path.join(stage, ...target.split('/'))),
        pin: { size: entry.size, sha256: entry.sha256 },
        source: entry.source,
      });
    }
    const applicationGraph = transformApplicationGraph(applicationSources);
    for (const relative of applicationGraph.nodes.map((node) => node.path)) {
      await writeFile(path.join(stage, ...relative.split('/')), applicationGraph.files.get(relative), { flag: 'w' });
    }

    const runtimePin = lock.inputs.runtime;
    await verifyRuntimeInput(inputs.runtime, runtimePin, 'headless');
    const compressedPin = runtimePin['blender.wasm.gz'];
    for (const name of ['blender.js', 'blender.wasm.gz']) {
      const target = path.join(stage, 'runtime', name);
      await mkdir(path.dirname(target), { recursive: true });
      const bytes = await readFile(path.join(inputs.runtime, name));
      const handle = await open(target, 'wx', 0o644);
      try { await handle.writeFile(bytes); } finally { await handle.close(); }
      const pin = name === 'blender.js' ? runtimePin['blender.js'] : compressedPin;
      copied.push(`runtime/${name}`);
      await verifyFile(target, pin, `runtime/${name}`);
    }
    const runtimeManifestData = {
      files: {
        'blender.js': runtimePin['blender.js'],
        'blender.wasm.gz': compressedPin,
        'blender.wasm': runtimePin['blender.wasm'],
      },
    };
    await writeFile(path.join(stage, 'runtime', 'manifest.json'), `${JSON.stringify(runtimeManifestData, null, 2)}\n`, { flag: 'wx', mode: 0o644 });

    if (guiEnabled) {
      for (const target of ['runtime/gui/blender.js', 'runtime/gui/blender.wasm.gz', 'runtime/gui/manifest.json']) {
        validatePublicArtifactPath(target);
        if ([...targets].some((existing) => existing === target || existing.startsWith(`${target}/`) || target.startsWith(`${existing}/`))) {
          throw new Error(`artifact path collision: ${target}`);
        }
        targets.add(target);
      }
      const generated = await verifyGuiRuntime(inputs.guiRuntime, args['gui-build-receipt'], lock.inputs.guiRuntime, stage, lock);
      copied.push(...generated);
    }

    const compilerManifest = await readJson(path.join(stage, 'compiler/cache-manifest.json'));
    if (compilerManifest.schema !== 'blr-rust-compiler-assets-v1' || !Array.isArray(compilerManifest.assets)) throw new Error('compiler cache manifest has unsupported schema');
    const serviceWorker = path.join(stage, 'coi-serviceworker.js');
    const serviceWorkerSource = await readFile(serviceWorker, 'utf8');
    const startMarker = '/* BLR_ASSET_PINS_BEGIN */';
    const endMarker = '/* BLR_ASSET_PINS_END */';
    const start = serviceWorkerSource.indexOf(startMarker);
    const end = serviceWorkerSource.indexOf(endMarker);
    if (start < 0 || end <= start || serviceWorkerSource.indexOf(startMarker, start + 1) !== -1 || serviceWorkerSource.indexOf(endMarker, end + 1) !== -1) {
      throw new Error('service-worker template must contain one asset-pin marker pair');
    }
    const pins = generatedPins(lock, compilerManifest);
    const generated = `${startMarker}\n${pins}\n${endMarker}`;
    await writeFile(serviceWorker, `${serviceWorkerSource.slice(0, start)}${generated}${serviceWorkerSource.slice(end + endMarker.length)}`, { flag: 'w' });

    const artifactFiles = [];
    for (const relative of await listRegularFiles(stage)) {
      if (relative === 'artifact-manifest.json') continue;
      const info = await digestFile(path.join(stage, relative));
      artifactFiles.push({ path: relative, ...info });
    }
    artifactFiles.sort((a, b) => compareText(a.path, b.path));
    const artifactManifest = { schema: 'blr-web-artifact-v1', files: artifactFiles };
    const manifestPath = path.join(stage, 'artifact-manifest.json');
    await writeFile(manifestPath, `${JSON.stringify(artifactManifest, null, 2)}\n`, { flag: 'wx', mode: 0o644 });
    await auditArtifact(stage, lock);
    try {
      await publishOwnedStage(ownedStage, output);
    } catch (error) {
      published = error.published === true;
      throw error;
    }
    published = true;
    process.stdout.write(`${JSON.stringify({ schema: 'blr-web-assembly-v1', output, fileCount: artifactFiles.length + 1, byteCount: artifactFiles.reduce((sum, file) => sum + file.size, 0), manifest: 'artifact-manifest.json', applicationGraph: { algorithm: applicationGraph.algorithm, revision: applicationGraph.revision, sourceDigest: applicationGraph.sourceDigest, nodes: applicationGraph.nodes, edges: applicationGraph.edges } }, null, 2)}\n`);
  } finally {
    if (!published) await rm(ownedStage.root, { recursive: true, force: true });
  }
}

main().catch((error) => { process.stderr.write(`${error.message}\n`); process.exitCode = 1; });
