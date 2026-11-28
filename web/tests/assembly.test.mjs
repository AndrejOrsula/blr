import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { constants as fsConstants } from 'node:fs';
import { lstat, mkdtemp, mkdir, readFile, readlink, readdir, rm, rmdir, symlink, truncate, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import test from 'node:test';
import { isDeepStrictEqual } from 'node:util';
import { gzipSync } from 'node:zlib';
import { pathToFileURL } from 'node:url';
import {
  MAX_AUTHORING_LIBRARY, atomicDownload, createOwnedStage, publishDirectoryNoReplace, readPinnedAuthoringLibrary,
  readPinnedFile, recoverStaleStages, requireNewOutput, validatePublicArtifactPath, validatePublicSourcePath, verifyWasmRlib,
  listRegularFiles,
} from '../build/lib.mjs';

const buildRoot = path.resolve(import.meta.dirname, '../build');
const assemble = path.join(buildRoot, 'assemble.mjs');
const verifyLock = path.join(buildRoot, 'verify-lock.mjs');
const faultInjection = path.resolve(import.meta.dirname, 'assembly-fault-injection.mjs');
const buildLib = pathToFileURL(path.join(buildRoot, 'lib.mjs')).href;
const showcase = path.resolve(import.meta.dirname, '../site/showcase/index.html');
const showcaseCss = path.resolve(import.meta.dirname, '../site/site.css');
const sha = (data) => createHash('sha256').update(data).digest('hex');
// The fixture vendors the real demo-kit files, so it carries the real lock's manifest record.
const demoKitRecord = JSON.parse(await readFile(path.resolve(import.meta.dirname, '../assets.lock.json'), 'utf8')).inputs.demoKit;

function wasmSection(name, contents = Buffer.alloc(0)) {
  const nameBytes = Buffer.from(name);
  const payload = Buffer.concat([Buffer.from([nameBytes.length]), nameBytes, contents]);
  return Buffer.concat([Buffer.from([0, payload.length]), payload]);
}

function wasmObjectFixture({ metadata = false } = {}) {
  return Buffer.concat([
    Buffer.from([0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00]),
    wasmSection('linking', Buffer.from([2])),
    wasmSection(metadata ? '.rmeta' : 'reloc.CODE'),
  ]);
}

function arMember(name, body) {
  const header = [
    name.padEnd(16), '0'.padEnd(12), '0'.padEnd(6), '0'.padEnd(6),
    '100644'.padEnd(8), String(body.length).padEnd(10), '`\n',
  ].join('');
  return Buffer.concat([Buffer.from(header), body, body.length % 2 ? Buffer.from('\n') : Buffer.alloc(0)]);
}

function wasmRlibFixture({ objectBodies = [wasmObjectFixture()] } = {}) {
  const names = objectBodies.map((_, index) => `libblr.blr.af2466eefc95d8ab-cgu.${index}.rcgu.o`);
  const longNames = arMember('//', Buffer.from(`${names.map((name) => `${name}/\n`).join('')}`));
  const metadata = arMember('lib.rmeta/', wasmObjectFixture({ metadata: true }));
  const symbolBytes = Buffer.alloc(16);
  symbolBytes.writeUInt32BE(1, 0);
  symbolBytes.write('symbol\0\0', 8, 'ascii');
  const symbolTable = arMember('/', symbolBytes);
  const objectOffset = 8 + symbolTable.length + longNames.length + metadata.length;
  symbolBytes.writeUInt32BE(objectOffset, 4);
  const objects = objectBodies.map((body, index) => {
    const nameOffset = names.slice(0, index).reduce((sum, name) => sum + name.length + 2, 0);
    return arMember(`/${nameOffset}`, body);
  });
  return Buffer.concat([Buffer.from('!<arch>\n'), arMember('/', symbolBytes), longNames, metadata, ...objects]);
}

async function addAuthoringLibraryFixture(f) {
  const library = wasmRlibFixture();
  const compilerAssetBytes = {
    'assets/rustc_opt.wasm.br': Buffer.from('pinned rustc fixture'),
    'assets/wasm32-wasip1.tar.br': Buffer.from('pinned sysroot fixture'),
  };
  for (const [relative, bytes] of Object.entries(compilerAssetBytes)) {
    const filename = path.join(f.paths.compiler, ...relative.split('/'));
    await mkdir(path.dirname(filename), { recursive: true });
    await writeFile(filename, bytes);
  }
  const pinnedCompilerAssets = Object.entries(compilerAssetBytes).map(([relative, bytes]) => ({
    relative, bytes, pin: { size: bytes.length, sha256: sha(bytes) },
  }));
  const originalCompilerManifest = JSON.parse(f.content['site/compiler/cache-manifest.json']);
  const compilerManifest = {
    ...originalCompilerManifest,
    assets: [
      ...originalCompilerManifest.assets,
      ...pinnedCompilerAssets.map(({ relative, bytes, pin }) => ({ file: `compiler/${relative}`, bytes: pin.size, sha256: pin.sha256 })),
    ],
  };
  const compilerManifestBytes = Buffer.from(JSON.stringify(compilerManifest));
  await writeFile(path.join(f.paths.site, 'compiler/cache-manifest.json'), compilerManifestBytes);
  f.content['site/compiler/cache-manifest.json'] = compilerManifestBytes;
  const compilerManifestEntry = f.lock.files.find((entry) => entry.source === 'site:compiler/cache-manifest.json');
  Object.assign(compilerManifestEntry, { size: compilerManifestBytes.length, sha256: sha(compilerManifestBytes) });
  for (const { relative, bytes, pin } of pinnedCompilerAssets) {
    const downloadPath = relative;
    f.lock.downloads.push({ url: `https://assets.invalid/${downloadPath}`, path: downloadPath, ...pin });
    f.lock.files.push({ source: 'external:compiler', path: downloadPath, target: `compiler/${relative}`, ...pin });
  }
  f.lock.cache.compilerManifest = {
    path: 'compiler/cache-manifest.json', size: compilerManifestBytes.length, sha256: sha(compilerManifestBytes),
  };
  f.lock.cache.compilerAssets = [
    f.lock.cache.compilerManifest,
    ...compilerManifest.assets.map((asset) => ({ path: asset.file, size: asset.bytes, sha256: asset.sha256 })),
  ];
  const sourceTree = {
    'adapter.rs': '// private adapter source\n',
    'libblr.build.json': '{}\n',
    'tests/adapter_test.rs': '// private adapter test\n',
    'tools/build_authoring_library.mjs': '// private builder\n',
  };
  for (const [relative, value] of Object.entries(sourceTree)) {
    const filename = path.join(f.paths.guest, ...relative.split('/'));
    await mkdir(path.dirname(filename), { recursive: true });
    await writeFile(filename, value);
  }
  const lockLibrary = { source: 'guest:libblr.rlib', target: 'libblr.rlib', publicAuthoringLibrary: true, size: library.length, sha256: sha(library) };
  const manifest = {
    schema: 'blr-rust-demo-examples-v2',
    languages: ['rust', 'python'],
    helperModule: 'blr_demo.rs',
    helperSha256: sha(f.content['guest/blr_demo.rs']),
    compilerTarget: 'wasm32-wasip1',
    authoringLibrary: {
      file: 'libblr.rlib', bytes: library.length, sha256: sha(library),
      compilerVersion: 'rustc 1.83.0-dev', target: 'wasm32-wasip1',
      rustcAssetSha256: sha(compilerAssetBytes['assets/rustc_opt.wasm.br']),
      sysrootAssetSha256: sha(compilerAssetBytes['assets/wasm32-wasip1.tar.br']),
    },
    examples: [],
  };
  const manifestBytes = Buffer.from(`${JSON.stringify(manifest, null, 2)}\n`);
  await writeFile(path.join(f.paths.guest, 'libblr.rlib'), library);
  await writeFile(path.join(f.paths.guest, 'examples.json'), manifestBytes);
  f.lock.omitted = { guest: Object.keys(sourceTree) };
  f.lock.files.push(
    { source: 'guest:examples.json', target: 'examples.json', size: manifestBytes.length, sha256: sha(manifestBytes) },
    lockLibrary,
  );
  await writeFile(f.lockPath, `${JSON.stringify(f.lock, null, 2)}\n`);
  return { library, lockLibrary, manifest };
}

async function snapshotTree(root) {
  const result = [];
  async function visit(directory, relative = '') {
    for (const entry of (await readdir(directory, { withFileTypes: true })).sort((left, right) => left.name.localeCompare(right.name))) {
      const name = relative ? `${relative}/${entry.name}` : entry.name;
      const absolute = path.join(directory, entry.name);
      if (entry.isSymbolicLink()) result.push([name, 'symlink', await readlink(absolute)]);
      else if (entry.isDirectory()) {
        result.push([name, 'directory']);
        await visit(absolute, name);
      } else {
        const bytes = await readFile(absolute);
        result.push([name, 'file', bytes.length, sha(bytes)]);
      }
    }
  }
  await visit(root);
  return result;
}

async function fixture({ gui = false, guiSchema = 'v1' } = {}) {
  const root = await mkdtemp(path.join(os.tmpdir(), 'blr-assembly-fixture-'));
  const paths = Object.fromEntries(['site', 'guest', 'protocol', 'notices', 'compiler', 'runtime', 'guiRuntime'].map((name) => [name, path.join(root, name)]));
  for (const dir of Object.values(paths)) await mkdir(dir, { recursive: true });
  const compilerManifestText = JSON.stringify({ schema: 'blr-rust-compiler-assets-v1', assets: [
    { file: 'compiler/assets/compiler.wasm.br', bytes: Buffer.byteLength('compiler-payload'), sha256: sha('compiler-payload') },
  ] });
  const demoKitFiles = ['Inter4.woff2', 'local-font.css', 'theme.js', 'tokens.css'];
  const content = {
    'site/index.html': '<!doctype html><link rel="icon" href="/img/favicon.svg"><link rel="stylesheet" href="./app.css"><link rel="stylesheet" href="./demo-kit/tokens.css"><link rel="stylesheet" href="./demo-kit/local-font.css"><script src="./demo-kit/theme.js"></script><script type="module" src="./main.js"></script>',
    'site/showcase/index.html': '<!doctype html><title>BLR playground</title><h1>Try blr in your browser</h1><a href="../#playground">Open the playground</a>',
    'site/app.css': 'body { color: red; }\n',
    'site/main.js': 'import { leaf } from "./leaf.js"; export { leaf };\n',
    'site/leaf.js': 'export const leaf = 1;\n',
    'site/coi-serviceworker.js': '/* BLR_ASSET_PINS_BEGIN */\nconst runtimeAssets = new Map();\nconst maxRuntimeCacheBytes = 1;\nconst compilerAssets = new Map();\nconst maxCompilerCacheBytes = 1;\n/* BLR_ASSET_PINS_END */\n',
    'site/compiler/cache-manifest.json': compilerManifestText,
    'guest/blr_demo.rs': 'pub fn main() {}\n',
    'protocol/fixture.json': '{"schema":"test"}\n',
    'notices/NOTICE.txt': 'Notice\n',
    'compiler/assets/compiler.wasm.br': 'compiler-payload',
    'runtime/blender.js': 'loader-payload',
    'runtime/blender.wasm': 'wasm-payload',
  };
  for (const name of demoKitFiles) {
    content[`site/demo-kit/${name}`] = await readFile(path.resolve(import.meta.dirname, `../site/demo-kit/${name}`));
  }
  for (const [relative, value] of Object.entries(content)) {
    const [rootName, ...parts] = relative.split('/');
    const file = path.join(paths[rootName], ...parts);
    await mkdir(path.dirname(file), { recursive: true });
    await writeFile(file, value);
  }
  const js = Buffer.from(content['runtime/blender.js']);
  const wasm = Buffer.from(content['runtime/blender.wasm']);
  const gz = gzipSync(wasm, { level: 9, mtime: 0 });
  content['runtime/blender.wasm.gz'] = gz;
  await writeFile(path.join(paths.runtime, 'blender.wasm.gz'), gz);
  const pins = Object.fromEntries(Object.entries(content).map(([relative, value]) => [relative, { size: Buffer.byteLength(value), sha256: sha(value) }]));
  const compression = {
    tool: 'node', node_version: `v${process.versions.node}`, zlib_version: process.versions.zlib,
    level: 9, mtime: 0, command: 'node zlib.gzipSync(level=9,mtime=0)',
    raw_sha256: pins['runtime/blender.wasm'].sha256,
    gzip_sha256: pins['runtime/blender.wasm.gz'].sha256,
  };
  await writeFile(path.join(paths.runtime, 'runtime-input.json'), JSON.stringify({
    schema: 'blr-runtime-input-v1',
    files: { 'blender.js': pins['runtime/blender.js'], 'blender.wasm': pins['runtime/blender.wasm'], 'blender.wasm.gz': pins['runtime/blender.wasm.gz'] },
    compression,
  }));
  const lock = {
    schema: 'blr-web-assets-v1',
    inputs: { runtime: {
      'blender.js': pins['runtime/blender.js'],
      'blender.wasm': pins['runtime/blender.wasm'],
      'blender.wasm.gz': pins['runtime/blender.wasm.gz'],
      compression,
    }, demoKit: demoKitRecord },
    downloads: [{
      url: 'https://assets.invalid/compiler.wasm.br', path: 'assets/compiler.wasm.br',
      ...pins['compiler/assets/compiler.wasm.br'],
    }],
    files: [
      { source: 'site:index.html', target: 'index.html', ...pins['site/index.html'] },
      { source: 'site:showcase/index.html', target: 'showcase/index.html', ...pins['site/showcase/index.html'] },
      { source: 'site:app.css', target: 'app.css', ...pins['site/app.css'] },
      { source: 'site:main.js', target: 'main.js', ...pins['site/main.js'] },
      { source: 'site:leaf.js', target: 'leaf.js', ...pins['site/leaf.js'] },
      { source: 'site:coi-serviceworker.js', target: 'coi-serviceworker.js', ...pins['site/coi-serviceworker.js'] },
      { source: 'site:compiler/cache-manifest.json', target: 'compiler/cache-manifest.json', ...pins['site/compiler/cache-manifest.json'] },
      ...demoKitFiles.map((name) => ({ source: `site:demo-kit/${name}`, target: `demo-kit/${name}`, ...pins[`site/demo-kit/${name}`] })),
      { source: 'guest:blr_demo.rs', target: 'blr_demo.rs', publicHelper: true, ...pins['guest/blr_demo.rs'] },
      { source: 'protocol:fixture.json', target: 'protocol/fixture.json', ...pins['protocol/fixture.json'] },
      { source: 'notices:NOTICE.txt', target: 'notices/NOTICE.txt', ...pins['notices/NOTICE.txt'] },
      { source: 'external:compiler', path: 'assets/compiler.wasm.br', target: 'compiler/assets/compiler.wasm.br', ...pins['compiler/assets/compiler.wasm.br'] },
    ],
    cache: {
      maxRuntimeBytes: 10 * 1024 * 1024,
      maxCompilerBytes: 10 * 1024 * 1024,
      compilerManifest: { path: 'compiler/cache-manifest.json', ...pins['site/compiler/cache-manifest.json'] },
      compilerAssets: [
        { path: 'compiler/cache-manifest.json', ...pins['site/compiler/cache-manifest.json'] },
        { path: 'compiler/assets/compiler.wasm.br', ...pins['compiler/assets/compiler.wasm.br'] },
      ],
    },
  };
  if (gui) {
    const guiContent = {
      'blender.js': Buffer.from('gui-loader-payload'),
      'blender.wasm': Buffer.from('gui-wasm-payload'),
    };
    guiContent['blender.wasm.gz'] = gzipSync(guiContent['blender.wasm'], { level: 9, mtime: 0 });
    for (const [name, bytes] of Object.entries(guiContent)) await writeFile(path.join(paths.guiRuntime, name), bytes);
    const guiPins = Object.fromEntries(Object.entries(guiContent).map(([name, bytes]) => [name, { size: bytes.length, sha256: sha(bytes) }]));
    const guiCompression = {
      tool: 'node', node_version: `v${process.versions.node}`, zlib_version: process.versions.zlib,
      level: 9, mtime: 0, command: 'node zlib.gzipSync(level=9,mtime=0)',
      raw_sha256: guiPins['blender.wasm'].sha256, gzip_sha256: guiPins['blender.wasm.gz'].sha256,
    };
    const guiRuntimeReceipt = {
      schema: 'blr-runtime-input-v1', files: guiPins, compression: guiCompression,
    };
    const guiRuntimeReceiptBytes = Buffer.from(JSON.stringify(guiRuntimeReceipt));
    await writeFile(path.join(paths.guiRuntime, 'runtime-input.json'), guiRuntimeReceiptBytes);
    const buildReceipt = {
      schema: `blr-blender-gui-build-${guiSchema}`, source_revision: 'fixture-revision',
      source_patch_sha256: sha('patch'), source_draft_receipt_sha256: sha('draft-receipt'),
      source_acquisition_receipt_sha256: sha('acquisition-receipt'), source_inventory_sha256: sha('source-inventory'),
      configure_receipt_sha256: sha('configure-receipt'), bridge_archive_sha256: sha('bridge-archive'), bridge_archive_size_bytes: 1,
      bridge_receipt_sha256: sha('bridge-receipt'), bridge_attestation_sha256: sha('bridge-attestation'),
      runtime_assets_manifest_sha256: sha('assets-manifest'), compiled_lfs_hydration_receipt_sha256: sha('lfs-receipt'),
      archive_count: 63,
      webgpu_archives: [
        ...Array.from({ length: 4 }, (_, index) => ({ group: 'shaderc', index, path: `/fixture/shaderc-${index}.a`, size_bytes: 1, sha256: sha(`shaderc-${index}`) })),
        ...Array.from({ length: 48 }, (_, index) => ({ group: 'tint', index, path: `/fixture/tint-${index}.a`, size_bytes: 1, sha256: sha(`tint-${index}`) })),
        ...Array.from({ length: 9 }, (_, index) => ({ group: 'abseil', index, path: `/fixture/abseil-${index}.a`, size_bytes: 1, sha256: sha(`abseil-${index}`) })),
        ...Array.from({ length: 2 }, (_, index) => ({ group: 'spirv-tools', index, path: `/fixture/spirv-tools-${index}.a`, size_bytes: 1, sha256: sha(`spirv-tools-${index}`) })),
      ],
      emdawnwebgpu: { version: 'fixture', package_sha512: 'a'.repeat(128), script_sha512: 'b'.repeat(128) },
      build_script_sha256: sha('build-script'),
      ...(guiSchema === 'v2' ? { recipe_fingerprint_sha256: sha('recipe-fingerprint') } : {}),
      build_log: { size_bytes: 1, sha256: sha('log') },
      outputs: {
        ...Object.fromEntries(['blender.js', 'blender.wasm', 'blender.wasm.gz'].map((name) => [name, { size_bytes: guiPins[name].size, sha256: guiPins[name].sha256 }])),
        'runtime-input.json': { size_bytes: guiRuntimeReceiptBytes.length, sha256: sha(guiRuntimeReceiptBytes) },
      },
    };
    const buildReceiptBytes = Buffer.from(JSON.stringify(buildReceipt));
    const buildReceiptPath = `${paths.guiRuntime}.build-receipt.json`;
    await writeFile(buildReceiptPath, buildReceiptBytes);
    lock.inputs.guiRuntime = {
      ...guiPins,
      compression: guiCompression,
      buildReceipt: { size: buildReceiptBytes.length, sha256: sha(buildReceiptBytes) },
    };
  }
  const lockPath = path.join(root, 'assets.lock.json');
  await writeFile(lockPath, `${JSON.stringify(lock, null, 2)}\n`);
  const output = path.join(root, 'out');
  const lockArgs = ['--lock', lockPath, '--site-root', paths.site, '--guest-root', paths.guest,
    '--protocol-root', paths.protocol, '--notices-root', paths.notices];
  const inputs = ['--compiler-input', paths.compiler, '--runtime-input', paths.runtime];
  if (gui) inputs.push('--gui-runtime-input', paths.guiRuntime, '--gui-build-receipt', `${paths.guiRuntime}.build-receipt.json`);
  const args = [...lockArgs, ...inputs, '--out', output];
  const run = (argv = args) => spawnSync(process.execPath, [assemble, ...argv], { encoding: 'utf8' });
  const runFromWebRoot = (out = output) => run(['--web-root', root, ...inputs, '--out', out]);
  const runLock = (argv = lockArgs) => spawnSync(process.execPath, [verifyLock, ...argv], { encoding: 'utf8' });
  return { root, paths, content, lock, lockPath, output, args, run, runFromWebRoot, runLock, gui };
}

function assertCliRejects(result, expected) {
  assert.notEqual(result.status, 0, result.stderr);
  assert.match(result.stderr, expected);
}

test('showcase route offers an accessible playground link without static gallery content', async () => {
  const [html, css] = await Promise.all([readFile(showcase, 'utf8'), readFile(showcaseCss, 'utf8')]);
  assert.match(html, /<html lang="en">/);
  assert.match(html, /<h1>[^<]+<\/h1>/i);
  const playgroundLink = html.match(/<a href="\.\.\/#playground">([^<]+)<\/a>/i);
  assert.ok(playgroundLink, 'playground link points to the browser app');
  assert.match(playgroundLink[1].trim(), /\bopen\b/i);
  assert.match(playgroundLink[1].trim(), /\bplayground\b/i);
  assert.doesNotMatch(html, /<script\b|gallery|asset\.glb|asset\.blend|download/i);
  assert.doesNotMatch(css, /gallery|model-viewer/i);
});

test('assembles pinned inputs into deterministic artifact and refuses dirty output', async (t) => {
  const f = await fixture();
  t.after(() => rm(f.root, { recursive: true, force: true }));
  const first = f.run();
  assert.equal(first.status, 0, first.stderr);
  const assemblyEvidence = JSON.parse(first.stdout);
  assert.equal(assemblyEvidence.applicationGraph.algorithm, 'blr-app-graph-v1');
  assert.equal(assemblyEvidence.applicationGraph.nodes.length, 9);
  assert.ok(assemblyEvidence.applicationGraph.nodes.some((node) => node.path === 'demo-kit/Inter4.woff2'));
  assert.ok(!assemblyEvidence.applicationGraph.nodes.some((node) => node.path === 'demo-kit/favicon.svg'));
  assert.ok(assemblyEvidence.applicationGraph.edges.some((edge) => edge.from === 'main.js' && edge.to === 'leaf.js'));
  const revision = assemblyEvidence.applicationGraph.revision;
  const tokensCss = await readFile(path.join(f.output, 'demo-kit/tokens.css'), 'utf8');
  assert.ok(tokensCss.includes(`url('./Inter4.woff2?blr_app=${revision}') format('woff2')`));
  assert.ok(!tokensCss.includes("url('/fonts/Inter4.woff2')"));
  const localFontCss = await readFile(path.join(f.output, 'demo-kit/local-font.css'), 'utf8');
  assert.ok(localFontCss.includes(`url('./Inter4.woff2?blr_app=${revision}') format('woff2')`));
  const manifest = JSON.parse(await readFile(path.join(f.output, 'artifact-manifest.json'), 'utf8'));
  assert.equal(manifest.schema, 'blr-web-artifact-v1');
  assert.ok(manifest.files.some((entry) => entry.path === 'runtime/blender.wasm.gz'));
  assert.ok(manifest.files.some((entry) => entry.path === 'blr_demo.rs'));
  assert.ok(manifest.files.some((entry) => entry.path === 'compiler/assets/compiler.wasm.br'));
  assert.ok(manifest.files.some((entry) => entry.path === 'demo-kit/Inter4.woff2'));
  assert.ok(!manifest.files.some((entry) => entry.path === 'demo-kit/favicon.svg'));
  assert.ok(!manifest.files.some((entry) => /^(?:gallery(?:\/|\.json$)|build-provenance\.json|gallery\.js$)/.test(entry.path)));
  assert.equal(await readFile(path.join(f.output, 'showcase/index.html'), 'utf8').then((html) => html.includes('href="../#playground"')), true);
  const secondOutput = path.join(f.root, 'out-repeat');
  const repeated = f.runFromWebRoot(secondOutput);
  assert.equal(repeated.status, 0, repeated.stderr);
  assert.deepEqual(JSON.parse(repeated.stdout).applicationGraph, assemblyEvidence.applicationGraph);
  const repeatedManifest = await readFile(path.join(secondOutput, 'artifact-manifest.json'));
  assert.deepEqual(repeatedManifest, await readFile(path.join(f.output, 'artifact-manifest.json')));
  for (const record of manifest.files) {
    assert.deepEqual(await readFile(path.join(secondOutput, record.path)), await readFile(path.join(f.output, record.path)));
  }
  const compactLock = f.runLock(['--web-root', f.root]);
  assert.equal(compactLock.status, 0, compactLock.stderr);
  const explicitLock = f.runLock();
  assert.equal(explicitLock.status, 0, explicitLock.stderr);
  assert.equal(compactLock.stdout, explicitLock.stdout);
  const second = spawnSync(process.execPath, [assemble, ...f.args], { encoding: 'utf8' });
  assert.notEqual(second.status, 0);
  assert.match(second.stderr, /refusing to overwrite existing output/);
  assert.match(await readFile(path.join(f.output, 'index.html'), 'utf8'), new RegExp(`main\\.js\\?blr_app=${revision}`));
  const transformedMain = await readFile(path.join(f.output, 'main.js'));
  assert.match(transformedMain.toString(), new RegExp(`leaf\\.js\\?blr_app=${revision}`));
  const mainRecord = manifest.files.find((record) => record.path === 'main.js');
  assert.equal(mainRecord.size, transformedMain.length);
  assert.equal(mainRecord.sha256, sha(transformedMain));
  assert.equal((await readFile(path.join(f.output, 'leaf.js'), 'utf8')).toString(), f.content['site/leaf.js']);
});

test('web-root rejects empty and mixed layouts and preserves explicit required inputs', () => {
  for (const [tool, args, expected] of [
    [assemble, ['--web-root', ''], /empty --web-root/],
    [verifyLock, ['--web-root', 'web', '--web-root', 'web'], /duplicate argument: --web-root/],
    [verifyLock, ['--web-root', 'web', '--lock', 'web/assets.lock.json'], /cannot be combined with --lock/],
    [assemble, ['--web-root', 'web'], /missing --compiler-input/],
    [assemble, ['--lock', 'web/assets.lock.json'], /missing --site-root/],
    [verifyLock, ['--site-root', 'web/site'], /missing --lock/],
  ]) {
    const result = spawnSync(process.execPath, [tool, ...args], { encoding: 'utf8' });
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, expected);
  }
});

test('web-root requires a real directory and a non-symlink lock beneath it', async (t) => {
  const root = await mkdtemp(path.join(os.tmpdir(), 'blr-web-root-symlink-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const rootAlias = path.join(root, 'root-alias');
  await symlink(root, rootAlias);
  const rootResult = spawnSync(process.execPath, [verifyLock, '--web-root', rootAlias], { encoding: 'utf8' });
  assert.notEqual(rootResult.status, 0);
  assert.match(rootResult.stderr, /input root must be a real directory/);

  const lockPath = path.join(root, 'assets.lock.json');
  await writeFile(path.join(root, 'alternate.json'), '{}');
  await symlink('alternate.json', lockPath);
  const lockResult = spawnSync(process.execPath, [verifyLock, '--web-root', root], { encoding: 'utf8' });
  assert.notEqual(lockResult.status, 0);
  assert.match(lockResult.stderr, /symlink path rejected: assets.lock.json/);
});

test('private marker audit scans NUL-containing text files', async (t) => {
  const f = await fixture();
  t.after(() => rm(f.root, { recursive: true, force: true }));
  const target = 'notices/NOTICE.txt';
  const entry = f.lock.files.find((item) => item.target === target);
  const bytes = Buffer.from('license\0private-source metadata marker\n');
  await writeFile(path.join(f.paths.notices, 'NOTICE.txt'), bytes);
  entry.size = bytes.length;
  entry.sha256 = sha(bytes);
  await writeFile(f.lockPath, JSON.stringify(f.lock));

  const rejected = f.run();
  assert.notEqual(rejected.status, 0, rejected.stdout);
  assert.match(rejected.stderr, /private marker in artifact: notices\/NOTICE\.txt/);
});

test('final distribution audit rejects private source coordinates but accepts public upstream coordinates', async (t) => {
  const f = await fixture();
  t.after(() => rm(f.root, { recursive: true, force: true }));
  const target = 'notices/NOTICE.txt';
  const entry = f.lock.files.find((item) => item.target === target);
  const writeNotice = async (value) => {
    const bytes = Buffer.from(value);
    await writeFile(path.join(f.paths.notices, 'NOTICE.txt'), bytes);
    entry.size = bytes.length;
    entry.sha256 = sha(bytes);
    await writeFile(f.lockPath, JSON.stringify(f.lock));
  };

  await writeNotice('distribution receipt\0https://github.com/example-org/sample-project_private.git\n');
  const privateHttps = f.run();
  assert.notEqual(privateHttps.status, 0, privateHttps.stdout);
  assert.match(privateHttps.stderr, /private marker in artifact: notices\/NOTICE\.txt/);

  await writeNotice('distribution receipt\0git@github.com:example-org/sample-project-private.git\n');
  const privateSsh = f.run();
  assert.notEqual(privateSsh.status, 0, privateSsh.stdout);
  assert.match(privateSsh.stderr, /private marker in artifact: notices\/NOTICE\.txt/);

  await writeNotice('{"private_source_revision":"fixture-revision"}\n');
  const privateField = f.run();
  assert.notEqual(privateField.status, 0, privateField.stdout);
  assert.match(privateField.stderr, /private marker in artifact: notices\/NOTICE\.txt/);

  await writeNotice('upstream: https://github.com/oligamiq/rust_wasm/releases/tag/v0.2.1-release\n');
  const publicUpstream = f.run();
  assert.equal(publicUpstream.status, 0, publicUpstream.stderr);
});

test('regular file paths sort by UTF-8 byte order', async (t) => {
  const root = await mkdtemp(path.join(os.tmpdir(), 'blr-byte-order-inventory-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  await writeFile(path.join(root, 'z.txt'), 'z');
  await writeFile(path.join(root, 'ä.txt'), 'accent');

  assert.deepEqual(await listRegularFiles(root), ['z.txt', 'ä.txt']);

  const f = await fixture();
  t.after(() => rm(f.root, { recursive: true, force: true }));
  for (const name of ['z.txt', 'ä.txt']) {
    const bytes = Buffer.from(name);
    await writeFile(path.join(f.paths.notices, name), bytes);
    f.lock.files.push({ source: `notices:${name}`, target: `notices/${name}`, size: bytes.length, sha256: sha(bytes) });
  }
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  const assembled = f.run();
  assert.equal(assembled.status, 0, assembled.stderr);
  const manifest = JSON.parse(await readFile(path.join(f.output, 'artifact-manifest.json'), 'utf8'));
  const paths = manifest.files.map(entry => entry.path);
  assert.ok(paths.indexOf('notices/z.txt') < paths.indexOf('notices/ä.txt'));
});

test('lock verifier rejects unknown source selectors and external categories', async (t) => {
  const f = await fixture();
  t.after(() => rm(f.root, { recursive: true, force: true }));
  const valid = f.runLock();
  assert.equal(valid.status, 0, valid.stderr);
  const entry = { source: 'bogus:x.txt', target: 'x.txt', size: 1, sha256: '0'.repeat(64) };
  f.lock.files.push(entry);
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  const unknownKind = f.runLock();
  assert.equal(unknownKind.status, 1);
  assert.match(unknownKind.stderr, /unknown source selector: bogus:x\.txt/);
  // Assembly splits a selector on every colon and needs exactly one, so the verifier must
  // reject an extra colon even when the named file exists and its pin matches.
  await writeFile(path.join(f.root, 'site', 'x:y.txt'), 'x');
  Object.assign(entry, { source: 'site:x:y.txt', sha256: createHash('sha256').update('x').digest('hex') });
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  const extraColon = f.runLock();
  assert.equal(extraColon.status, 1);
  assert.match(extraColon.stderr, /unknown source selector: site:x:y\.txt/);
  await rm(path.join(f.root, 'site', 'x:y.txt'));
  entry.sha256 = '0'.repeat(64);
  Object.assign(entry, { source: 'external:bogus', path: 'x.txt' });
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  const unknownExternal = f.runLock();
  assert.equal(unknownExternal.status, 1);
  assert.match(unknownExternal.stderr, /unknown external input: bogus/);
  Object.assign(entry, { source: 'external:compiler', path: '../x.txt' });
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  const unsafeExternal = f.runLock();
  assert.equal(unsafeExternal.status, 1);
  assert.match(unsafeExternal.stderr, /unsafe relative path: \.\.\/x\.txt/);
});

test('publishes only the exact pinned WASI authoring library and keeps its source inputs private', async (t) => {
  const f = await fixture();
  t.after(() => rm(f.root, { recursive: true, force: true }));
  const { library, lockLibrary, manifest: originalManifest } = await addAuthoringLibraryFixture(f);
  let manifest = structuredClone(originalManifest);
  const validLock = f.runLock();
  assert.equal(validLock.status, 0, validLock.stderr);
  lockLibrary.size = MAX_AUTHORING_LIBRARY + 1;
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  assert.match(f.runLock().stderr, /invalid authoring library pin: guest:libblr\.rlib/);
  lockLibrary.size = library.length;
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  const assembled = f.run();
  assert.equal(assembled.status, 0, assembled.stderr);
  assert.deepEqual(await readFile(path.join(f.output, 'libblr.rlib')), library);
  const artifactManifest = JSON.parse(await readFile(path.join(f.output, 'artifact-manifest.json'), 'utf8'));
  assert.deepEqual(artifactManifest.files.find((entry) => entry.path === 'libblr.rlib'), {
    path: 'libblr.rlib', size: library.length, sha256: sha(library),
  });
  for (const relative of ['adapter.rs', 'libblr.build.json', 'tests/adapter_test.rs', 'tools/build_authoring_library.mjs']) {
    assert.equal(artifactManifest.files.some((entry) => entry.path === relative), false);
  }

  const libraryPath = path.join(f.paths.guest, 'libblr.rlib');
  await writeFile(libraryPath, Buffer.concat([library, Buffer.from('tamper')]));
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  assert.match(f.runLock().stderr, /pin mismatch: guest:libblr\.rlib/);
  await writeFile(libraryPath, library);

  const manifestEntry = f.lock.files.find((entry) => entry.source === 'guest:examples.json');
  const writeManifest = async () => {
    const bytes = Buffer.from(`${JSON.stringify(manifest, null, 2)}\n`);
    Object.assign(manifestEntry, { size: bytes.length, sha256: sha(bytes) });
    await writeFile(path.join(f.paths.guest, 'examples.json'), bytes);
    await writeFile(f.lockPath, JSON.stringify(f.lock));
  };
  manifest.authoringLibrary.compilerVersion = 'rustc 9.99.0';
  await writeManifest();
  assert.match(f.runLock().stderr, /examples manifest authoring library pin or compiler identity mismatch/);

  manifest = structuredClone(originalManifest);
  manifest.authoringLibrary.extra = true;
  await writeManifest();
  assertCliRejects(f.runLock(), /examples manifest authoring library pin or compiler identity mismatch/);
  manifest = structuredClone(originalManifest);
  await writeManifest();

  lockLibrary.target = 'other.rlib';
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  assert.match(f.runLock().stderr, /public authoring library must use guest:libblr\.rlib/);
  lockLibrary.target = 'libblr.rlib';
  lockLibrary.publicAuthoringLibrary = false;
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  assert.match(f.runLock().stderr, /authoring library entry requires publicAuthoringLibrary/);
  lockLibrary.publicAuthoringLibrary = true;
  lockLibrary.source = 'guest:renamed.rlib';
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  assert.match(f.runLock().stderr, /public authoring library must use guest:libblr\.rlib/);
  lockLibrary.source = 'guest:libblr.rlib';

  const unlisted = path.join(f.paths.guest, 'adapter-extra.rs');
  await writeFile(unlisted, '// private source not declared in the inventory\n');
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  assert.match(f.runLock().stderr, /guest source inventory mismatch/);
  await rm(unlisted);

  const invalidLibrary = Buffer.from('not an archive');
  await writeFile(path.join(f.paths.guest, 'libblr.rlib'), invalidLibrary);
  Object.assign(lockLibrary, { size: invalidLibrary.length, sha256: sha(invalidLibrary) });
  manifest.authoringLibrary.bytes = invalidLibrary.length;
  manifest.authoringLibrary.sha256 = sha(invalidLibrary);
  await writeManifest();
  assert.match(f.runLock().stderr, /authoring library is not an ar archive/);
});

test('public path exceptions stay exact and the rlib must contain WebAssembly object members', () => {
  assert.doesNotThrow(() => validatePublicArtifactPath('blr_demo.rs', { publicHelper: true }));
  assert.doesNotThrow(() => validatePublicSourcePath('blr_demo.rs', { publicHelper: true }));
  assert.doesNotThrow(() => validatePublicArtifactPath('libblr.rlib', { publicAuthoringLibrary: true }));
  assert.doesNotThrow(() => validatePublicSourcePath('libblr.rlib', { publicAuthoringLibrary: true }));
  for (const privatePath of ['other.rlib', 'libblr.rmeta', 'native.rs', 'adapter.rs', 'Cargo.toml']) {
    assert.throws(() => validatePublicArtifactPath(privatePath, { publicAuthoringLibrary: true }));
    assert.throws(() => validatePublicSourcePath(privatePath, { publicAuthoringLibrary: true }));
  }
  assert.throws(() => validatePublicArtifactPath('libblr.rlib'));
  assert.throws(() => validatePublicSourcePath('libblr.rlib'));

  const fakeWasmElf = Buffer.from([0x00, 0x61, 0x73, 0x6d, 0x7f, 0x45, 0x4c, 0x46]);
  assert.throws(() => verifyWasmRlib(wasmRlibFixture({ objectBodies: [wasmObjectFixture(), fakeWasmElf] })), /invalid WebAssembly header/);
  assert.throws(() => verifyWasmRlib(Buffer.from('not an archive')), /not an ar archive/);
  assert.doesNotThrow(() => verifyWasmRlib(wasmRlibFixture()));
});

test('accepts the current Rust WebAssembly library structure verified by its receipt', async () => {
  const root = path.resolve(import.meta.dirname, '../guest');
  const receipt = JSON.parse(await readFile(path.join(root, 'libblr.build.json'), 'utf8'));
  const library = await readPinnedAuthoringLibrary(path.join(root, 'libblr.rlib'), {
    size: receipt.output.bytes, sha256: receipt.output.sha256,
  }, 'current libblr.rlib');
  assert.deepEqual(verifyWasmRlib(library.bytes), { members: 7, wasmObjects: 4, metadata: 1 });
});

test('authoring library rejects oversized pins before open and oversized files before reading', async (t) => {
  const root = await mkdtemp(path.join(os.tmpdir(), 'blr-rlib-size-fixture-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const filename = path.join(root, 'libblr.rlib');
  await writeFile(filename, Buffer.from('x'));
  await assert.rejects(
    readPinnedAuthoringLibrary(path.join(root, 'missing.rlib'), { size: MAX_AUTHORING_LIBRARY + 1, sha256: sha('large') }),
    /invalid authoring library pin/,
  );
  await truncate(filename, MAX_AUTHORING_LIBRARY + 1);
  await assert.rejects(
    readPinnedAuthoringLibrary(filename, { size: 1, sha256: sha('x') }),
    /authoring library exceeds 16777216-byte limit/,
  );
});

test('authoring library rejects a FIFO without blocking', async (t) => {
  if (!['linux', 'darwin', 'freebsd', 'openbsd', 'netbsd'].includes(os.platform())
    || typeof fsConstants.O_NONBLOCK !== 'number' || fsConstants.O_NONBLOCK === 0) {
    t.skip('requires a supported POSIX platform with O_NONBLOCK');
    return;
  }

  const root = await mkdtemp(path.join(os.tmpdir(), 'blr-rlib-fifo-fixture-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const filename = path.join(root, 'libblr.rlib');
  const fifo = spawnSync('mkfifo', [filename], { encoding: 'utf8', timeout: 1000 });
  if (fifo.error?.code === 'ENOENT') {
    t.skip('requires the POSIX mkfifo utility');
    return;
  }
  assert.equal(fifo.error, undefined, fifo.error?.message);
  assert.equal(fifo.status, 0, fifo.stderr);

  const script = `
    const { readPinnedAuthoringLibrary } = await import(${JSON.stringify(buildLib)});
    try {
      await readPinnedAuthoringLibrary(process.argv[1], { size: 1, sha256: '0'.repeat(64) });
      process.exitCode = 2;
    } catch (error) {
      console.log(error.message);
    }
  `;
  const result = spawnSync(process.execPath, ['--input-type=module', '-e', script, filename], {
    encoding: 'utf8', timeout: 1000,
  });
  assert.equal(result.error, undefined, result.error?.message);
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /not a regular file/);
});

test('assembly rejects gallery records without a gallery input or output', async (t) => {
  const f = await fixture();
  t.after(() => rm(f.root, { recursive: true, force: true }));
  f.lock.files.push({ source: 'external:gallery', path: 'gallery/item.glb', target: 'gallery/item.glb', size: 7, sha256: sha('gallery') });
  await writeFile(f.lockPath, `${JSON.stringify(f.lock, null, 2)}\n`);

  const rejected = f.run();
  assert.notEqual(rejected.status, 0);
  assert.match(rejected.stderr, /unknown external input: gallery/);
  await assert.rejects(lstat(f.output), { code: 'ENOENT' });
});

test('assembly rejects a missing locked application module', async (t) => {
  const f = await fixture();
  t.after(() => rm(f.root, { recursive: true, force: true }));
  const source = 'import "./missing.js";\n';
  await writeFile(path.join(f.paths.site, 'main.js'), source);
  const entry = f.lock.files.find((item) => item.target === 'main.js');
  entry.size = Buffer.byteLength(source);
  entry.sha256 = sha(source);
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  const failed = f.run();
  assert.notEqual(failed.status, 0);
  assert.match(failed.stderr, /unresolved application edge/);
});

test('source inventories ignore Python bytecode caches while artifact paths reject them', async (t) => {
  const f = await fixture();
  t.after(() => rm(f.root, { recursive: true, force: true }));
  const bytecode = Buffer.from([0x42, 0x0d, 0x0d, 0x0a, 0x00]);
  const cacheDirectory = path.join(f.paths.guest, 'examples', '__pycache__');
  await mkdir(cacheDirectory, { recursive: true });
  await writeFile(path.join(cacheDirectory, 'example.cpython-313.pyc'), bytecode);
  await writeFile(path.join(f.paths.guest, 'generated.pyc'), bytecode);
  const cacheNamedSymlink = path.join(f.paths.guest, 'generated-cache.pyc');
  await symlink(path.join(f.paths.guest, 'blr_demo.rs'), cacheNamedSymlink);
  assert.match(f.runLock().stderr, /symlink rejected: generated-cache\.pyc/);
  await rm(cacheNamedSymlink);
  const nestedSymlink = path.join(cacheDirectory, 'linked-source.py');
  await symlink(path.join(f.paths.guest, 'blr_demo.rs'), nestedSymlink);
  assert.match(f.runLock().stderr, /symlink rejected: examples\/__pycache__\/linked-source\.py/);
  await rm(nestedSymlink);

  const lockCheck = f.runLock();
  assert.equal(lockCheck.status, 0, lockCheck.stderr);
  const assembled = f.run();
  assert.equal(assembled.status, 0, assembled.stderr);
  const manifest = JSON.parse(await readFile(path.join(f.output, 'artifact-manifest.json'), 'utf8'));
  assert.equal(manifest.files.some((entry) => entry.path.includes('__pycache__') || entry.path.endsWith('.pyc')), false);

  const htmlEntry = f.lock.files.find((entry) => entry.source === 'site:index.html');
  for (const target of ['__pycache__/leaked.cpython-313.pyc', 'leaked.pyc']) {
    htmlEntry.target = target;
    await writeFile(f.lockPath, JSON.stringify(f.lock));
    assert.match(f.runLock().stderr, /private artifact path rejected/);
  }
});

test('rejects wrong hash, wrong size, unsafe path, symlink, private extra, and collision', async (t) => {
  const f = await fixture();
  t.after(() => rm(f.root, { recursive: true, force: true }));
  const entry = f.lock.files[0];
  const hash = entry.sha256;
  entry.sha256 = '0'.repeat(64);
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  assert.notEqual(f.run().status, 0);
  entry.sha256 = hash;
  entry.size += 1;
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  assert.notEqual(f.run().status, 0);
  entry.size -= 1;
  entry.target = 'Cargo.toml';
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  assert.match(f.run().stderr, /private artifact path rejected/);
  entry.target = 'index.html';
  await writeFile(path.join(f.paths.guest, 'Cargo.toml'), '[package]\n');
  const privateSource = Buffer.from('[package]\n');
  f.lock.files.push({ source: 'guest:Cargo.toml', target: 'private-source.json', size: privateSource.length, sha256: sha(privateSource) });
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  assert.match(f.run().stderr, /private source path rejected/);
  f.lock.files.pop();
  await rm(path.join(f.paths.guest, 'Cargo.toml'));
  entry.source = 'site:../Cargo.toml';
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  assert.notEqual(f.run().status, 0);
  entry.source = 'site:index.html';
  await symlink(path.join(f.paths.site, 'index.html'), path.join(f.paths.site, 'linked.html'));
  entry.source = 'site:linked.html';
  entry.target = 'index.html';
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  assert.notEqual(f.run().status, 0);
  await rm(path.join(f.paths.site, 'linked.html'));
  entry.source = 'site:index.html';
  await writeFile(path.join(f.paths.site, 'Cargo.toml'), '[package]\n');
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  assert.match(f.run().stderr, /input inventory mismatch/);
  await rm(path.join(f.paths.site, 'Cargo.toml'));
  const extra = Buffer.from('collision source');
  await writeFile(path.join(f.paths.site, 'collision.html'), extra);
  f.lock.files.push({ source: 'site:collision.html', target: 'index.html', size: extra.length, sha256: sha(extra) });
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  assert.match(f.run().stderr, /collision/);
});

test('rejects a pinned gzip whose expanded bytes differ from raw Wasm', async (t) => {
  const f = await fixture();
  t.after(() => rm(f.root, { recursive: true, force: true }));
  const wrongGzip = gzipSync(Buffer.alloc(Buffer.byteLength(f.content['runtime/blender.wasm']), 0x78), { level: 9, mtime: 0 });
  const wrongPin = { size: wrongGzip.length, sha256: sha(wrongGzip) };
  await writeFile(path.join(f.paths.runtime, 'blender.wasm.gz'), wrongGzip);
  Object.assign(f.lock.inputs.runtime['blender.wasm.gz'], wrongPin);
  f.lock.inputs.runtime.compression.gzip_sha256 = wrongPin.sha256;
  const receipt = JSON.parse(await readFile(path.join(f.paths.runtime, 'runtime-input.json'), 'utf8'));
  Object.assign(receipt.files['blender.wasm.gz'], wrongPin);
  receipt.compression.gzip_sha256 = wrongPin.sha256;
  await writeFile(path.join(f.paths.runtime, 'runtime-input.json'), JSON.stringify(receipt));
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  assert.match(f.run().stderr, /gzip expansion pin mismatch/);
});

test('headless runtime input receipt is bounded and rejects unknown keys', async (t) => {
  const f = await fixture();
  t.after(() => rm(f.root, { recursive: true, force: true }));
  const receiptPath = path.join(f.paths.runtime, 'runtime-input.json');
  const receipt = JSON.parse(await readFile(receiptPath, 'utf8'));
  await writeFile(receiptPath, `${' '.repeat(64 * 1024 + 1)}${JSON.stringify(receipt)}`);
  assert.match(f.run().stderr, /runtime input receipt exceeds 65536-byte JSON limit/);

  receipt.extra = true;
  await writeFile(receiptPath, JSON.stringify(receipt));
  assert.match(f.run().stderr, /invalid runtime input receipt schema or file inventory/);

  const originalCompression = structuredClone(f.lock.inputs.runtime.compression);
  for (const [field, value] of [['node_version', 123], ['zlib_version', 123], ['level', 8]]) {
    const compression = structuredClone(originalCompression);
    compression[field] = value;
    f.lock.inputs.runtime.compression = compression;
    await writeFile(f.lockPath, JSON.stringify(f.lock));
    assertCliRejects(f.runLock(), /runtime deterministic gzip receipt pin is missing or malformed/);
  }

  delete receipt.extra;
  await writeFile(receiptPath, JSON.stringify(receipt));
  delete f.lock.inputs.runtime.compression;
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  assertCliRejects(f.run(), /deterministic gzip receipt does not match lock pins/);
});

test('assembles a separate GUI runtime without publishing its raw Wasm or receipt', async (t) => {
  const f = await fixture({ gui: true });
  t.after(() => rm(f.root, { recursive: true, force: true }));
  const result = f.runFromWebRoot();
  assert.equal(result.status, 0, result.stderr);
  const manifest = JSON.parse(await readFile(path.join(f.output, 'runtime/gui/manifest.json'), 'utf8'));
  assert.deepEqual(Object.keys(manifest.files).sort(), ['blender.js', 'blender.wasm', 'blender.wasm.gz'].sort());
  assert.deepEqual(manifest.files['blender.wasm'], f.lock.inputs.guiRuntime['blender.wasm']);
  assert.deepEqual((await readdir(path.join(f.output, 'runtime/gui'))).sort(), ['blender.js', 'blender.wasm.gz', 'manifest.json']);
  const artifact = JSON.parse(await readFile(path.join(f.output, 'artifact-manifest.json'), 'utf8'));
  assert.deepEqual(
    artifact.files.filter((entry) => entry.path.startsWith('runtime/gui/')).map((entry) => entry.path).sort(),
    ['runtime/gui/blender.js', 'runtime/gui/blender.wasm.gz', 'runtime/gui/manifest.json'],
  );
  assert.equal(artifact.files.some((entry) => entry.path.includes('build-receipt') || entry.path === 'runtime/gui/blender.wasm'), false);
});

test('GUI assembly rejects changed, missing, or extra runtime inputs and receipt or compression drift', async (t) => {
  const f = await fixture({ gui: true });
  t.after(() => rm(f.root, { recursive: true, force: true }));
  const jsPath = path.join(f.paths.guiRuntime, 'blender.js');
  const originalJs = await readFile(jsPath);
  const gzipPath = path.join(f.paths.guiRuntime, 'blender.wasm.gz');
  const originalGzip = await readFile(gzipPath);
  await writeFile(jsPath, Buffer.from('changed-loader-payload'));
  assert.match(f.run().stderr, /input inventory mismatch|pin mismatch/);
  await writeFile(jsPath, originalJs);
  await rm(gzipPath);
  assert.match(f.run().stderr, /input inventory mismatch/);
  await writeFile(gzipPath, originalGzip);
  await writeFile(path.join(f.paths.guiRuntime, 'unexpected.bin'), 'extra');
  assert.match(f.run().stderr, /input inventory mismatch/);
  await rm(path.join(f.paths.guiRuntime, 'unexpected.bin'));
  const guiArg = f.args.indexOf('--gui-runtime-input');
  f.args[guiArg + 1] = f.paths.runtime;
  assert.match(f.run().stderr, /input roots must not alias/);
  f.args[guiArg + 1] = f.paths.guiRuntime;
  const outputArg = f.args.indexOf('--out');
  f.args[outputArg + 1] = path.join(f.paths.guiRuntime, 'nested-output');
  assert.match(f.run().stderr, /output path aliases an input root/);
  f.args[outputArg + 1] = f.output;
  const receiptArg = f.args.indexOf('--gui-build-receipt');
  f.args[receiptArg + 1] = f.paths.guiRuntime;
  assert.match(f.run().stderr, /build receipt path aliases runtime input directory/);
  f.args[receiptArg + 1] = `${f.paths.guiRuntime}.build-receipt.json`;

  const runtimeReceiptPath = path.join(f.paths.guiRuntime, 'runtime-input.json');
  const originalRuntimeReceipt = JSON.parse(await readFile(runtimeReceiptPath, 'utf8'));
  const originalBuildReceipt = JSON.parse(await readFile(f.args[receiptArg + 1], 'utf8'));
  const writeRuntimeReceipt = async (edit) => {
    const runtimeReceipt = structuredClone(originalRuntimeReceipt);
    edit(runtimeReceipt);
    const runtimeBytes = Buffer.from(JSON.stringify(runtimeReceipt));
    await writeFile(runtimeReceiptPath, runtimeBytes);
    const buildReceipt = structuredClone(originalBuildReceipt);
    Object.assign(buildReceipt.outputs['runtime-input.json'], { size_bytes: runtimeBytes.length, sha256: sha(runtimeBytes) });
    const buildBytes = Buffer.from(JSON.stringify(buildReceipt));
    await writeFile(f.args[receiptArg + 1], buildBytes);
    Object.assign(f.lock.inputs.guiRuntime.buildReceipt, { size: buildBytes.length, sha256: sha(buildBytes) });
    await writeFile(f.lockPath, JSON.stringify(f.lock));
  };
  await writeRuntimeReceipt((receipt) => { receipt.files['blender.js'].extra = true; });
  assertCliRejects(f.run(), /GUI runtime receipt pin mismatch: blender\.js/);
  await writeRuntimeReceipt((receipt) => { receipt.compression.node_version = 'other-node'; });
  assertCliRejects(f.run(), /GUI deterministic gzip receipt does not match lock pins/);

  f.lock.inputs.guiRuntime.compression.level = 8;
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  assert.match(f.run().stderr, /deterministic gzip receipt pin/);
  f.lock.inputs.guiRuntime.compression.level = 9;
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  const receiptPath = f.args[f.args.indexOf('--gui-build-receipt') + 1];
  const receipt = JSON.parse(await readFile(receiptPath, 'utf8'));
  receipt.outputs['blender.js'].sha256 = 'f'.repeat(64);
  await writeFile(receiptPath, JSON.stringify(receipt));
  assert.match(f.run().stderr, /GUI build receipt/);
});

test('GUI compression pin shape rejects invalid types and missing or extra fields in both validators', async (t) => {
  const f = await fixture({ gui: true });
  t.after(() => rm(f.root, { recursive: true, force: true }));
  const original = structuredClone(f.lock.inputs.guiRuntime.compression);
  const cases = [
    null,
    [],
    (compression) => { delete compression.node_version; return compression; },
    (compression) => { compression.node_version = ''; return compression; },
    (compression) => { compression.zlib_version = 123; return compression; },
    (compression) => { compression.zlib_version = ''; return compression; },
    (compression) => { compression.extra = true; return compression; },
  ];
  for (const malformed of cases) {
    const compression = typeof malformed === 'function' ? malformed(structuredClone(original)) : malformed;
    f.lock.inputs.guiRuntime.compression = compression;
    await writeFile(f.lockPath, JSON.stringify(f.lock));
    assertCliRejects(f.run(), /GUI deterministic gzip receipt pin is missing or malformed/);
    assertCliRejects(f.runLock(), /GUI deterministic gzip receipt pin is missing or malformed/);
  }
});

test('GUI runtime pins reject invalid values but defer the exact maximum to receipt validation', async (t) => {
  const f = await fixture({ gui: true });
  t.after(() => rm(f.root, { recursive: true, force: true }));
  const original = structuredClone(f.lock.inputs.guiRuntime['blender.js']);
  const cases = [
    [null, /invalid GUI runtime pin: blender\.js/],
    [{ ...original, size: '19' }, /invalid GUI runtime pin: blender\.js/],
    [{ ...original, size: 0 }, /invalid GUI runtime pin: blender\.js/],
    [{ ...original, size: 100 * 1024 * 1024 }, /GUI build receipt output pin mismatch: blender\.js/],
  ];
  for (const [pin, expected] of cases) {
    f.lock.inputs.guiRuntime['blender.js'] = pin;
    await writeFile(f.lockPath, JSON.stringify(f.lock));
    assertCliRejects(f.run(), expected);
  }
});

test('GUI assembly rejects raw and gzip pins that agree individually but not after expansion', async (t) => {
  const f = await fixture({ gui: true });
  t.after(() => rm(f.root, { recursive: true, force: true }));
  const gui = f.lock.inputs.guiRuntime;
  const wrongGzip = gzipSync(Buffer.alloc(gui['blender.wasm'].size, 0x5a), { level: 9, mtime: 0 });
  const wrongPin = { size: wrongGzip.length, sha256: sha(wrongGzip) };
  await writeFile(path.join(f.paths.guiRuntime, 'blender.wasm.gz'), wrongGzip);
  Object.assign(gui['blender.wasm.gz'], wrongPin);
  gui.compression.gzip_sha256 = wrongPin.sha256;
  const runtimeReceiptPath = path.join(f.paths.guiRuntime, 'runtime-input.json');
  const runtimeReceipt = JSON.parse(await readFile(runtimeReceiptPath, 'utf8'));
  Object.assign(runtimeReceipt.files['blender.wasm.gz'], wrongPin);
  runtimeReceipt.compression.gzip_sha256 = wrongPin.sha256;
  const runtimeReceiptBytes = Buffer.from(JSON.stringify(runtimeReceipt));
  await writeFile(runtimeReceiptPath, runtimeReceiptBytes);
  const buildReceiptPath = f.args[f.args.indexOf('--gui-build-receipt') + 1];
  const buildReceipt = JSON.parse(await readFile(buildReceiptPath, 'utf8'));
  Object.assign(buildReceipt.outputs['blender.wasm.gz'], { size_bytes: wrongPin.size, sha256: wrongPin.sha256 });
  Object.assign(buildReceipt.outputs['runtime-input.json'], { size_bytes: runtimeReceiptBytes.length, sha256: sha(runtimeReceiptBytes) });
  const buildReceiptBytes = Buffer.from(JSON.stringify(buildReceipt));
  await writeFile(buildReceiptPath, buildReceiptBytes);
  Object.assign(gui.buildReceipt, { size: buildReceiptBytes.length, sha256: sha(buildReceiptBytes) });
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  assert.match(f.run().stderr, /gzip expansion pin mismatch/);
});

test('GUI assembly checks the v2 recipe fingerprint and digest types', async (t) => {
  const f = await fixture({ gui: true, guiSchema: 'v2' });
  t.after(() => rm(f.root, { recursive: true, force: true }));
  const receiptPath = f.args[f.args.indexOf('--gui-build-receipt') + 1];
  const originalReceipt = JSON.parse(await readFile(receiptPath, 'utf8'));
  assert.equal(f.run().status, 0, 'well-formed v2 receipt should assemble');
  await rm(f.output, { recursive: true, force: true });
  const writeReceipt = async (receipt) => {
    const bytes = Buffer.from(JSON.stringify(receipt));
    await writeFile(receiptPath, bytes);
    Object.assign(f.lock.inputs.guiRuntime.buildReceipt, { size: bytes.length, sha256: sha(bytes) });
    await writeFile(f.lockPath, JSON.stringify(f.lock));
  };
  await writeReceipt(null);
  assertCliRejects(f.run(), /invalid GUI build receipt schema or fields/);

  for (const [malformed, expected] of [
    [(receipt) => { receipt.schema = 'blr-blender-gui-build-v3'; }, /invalid GUI build receipt schema or fields/],
    [(receipt) => { delete receipt.recipe_fingerprint_sha256; }, /invalid GUI build receipt schema or fields/],
    [(receipt) => { receipt.recipe_fingerprint_sha256 = 'invalid'; }, /invalid GUI build receipt recipe fingerprint/],
    [(receipt) => { receipt.recipe_fingerprint_sha256 = [receipt.recipe_fingerprint_sha256]; }, /invalid GUI build receipt recipe fingerprint/],
    [(receipt) => { receipt.source_patch_sha256 = [receipt.source_patch_sha256]; }, /invalid GUI build receipt hash: source_patch_sha256/],
    [(receipt) => { receipt.emdawnwebgpu.package_sha512 = 'short'; }, /invalid GUI build receipt emdawnwebgpu identity/],
    [(receipt) => { receipt.emdawnwebgpu.script_sha512 = [receipt.emdawnwebgpu.script_sha512]; }, /invalid GUI build receipt emdawnwebgpu identity/],
    [(receipt) => { receipt.build_log.sha256 = [receipt.build_log.sha256]; }, /invalid GUI runtime pin: build log/],
  ]) {
    const receipt = structuredClone(originalReceipt);
    malformed(receipt);
    await writeReceipt(receipt);
    const result = f.run();
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, expected);
  }
});

test('legacy GUI v1 receipt retains its exact accepted field set', async (t) => {
  const f = await fixture({ gui: true, guiSchema: 'v1' });
  t.after(() => rm(f.root, { recursive: true, force: true }));
  assert.equal(f.run().status, 0, 'locked v1 receipt remains accepted');
  await rm(f.output, { recursive: true, force: true });
  const receiptPath = f.args[f.args.indexOf('--gui-build-receipt') + 1];
  const receipt = JSON.parse(await readFile(receiptPath, 'utf8'));
  receipt.recipe_fingerprint_sha256 = sha('unexpected-v2-field');
  const bytes = Buffer.from(JSON.stringify(receipt));
  await writeFile(receiptPath, bytes);
  Object.assign(f.lock.inputs.guiRuntime.buildReceipt, { size: bytes.length, sha256: sha(bytes) });
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  assert.match(f.run().stderr, /invalid GUI build receipt schema or fields/);
});

test('assembly rejects output nested in every maintained input before mutating any input', async (t) => {
  for (const rootName of ['site', 'guest', 'protocol', 'notices']) {
    const f = await fixture();
    t.after(() => rm(f.root, { recursive: true, force: true }));
    const output = path.join(f.paths[rootName], 'assembled-output');
    f.args[f.args.indexOf('--out') + 1] = output;
    const before = await snapshotTree(f.root);

    const rejected = f.run();
    assert.notEqual(rejected.status, 0, `${rootName}: unexpectedly assembled into an input`);
    assert.match(rejected.stderr, /output path aliases an input root/, `${rootName}: ${rejected.stderr}`);
    await assert.rejects(lstat(output), { code: 'ENOENT' });
    assert.deepEqual(await snapshotTree(f.root), before, `${rootName} or another input changed`);
  }
});

test('assembly rejects an output parent reached through a symlink before mutation', async (t) => {
  const f = await fixture();
  t.after(() => rm(f.root, { recursive: true, force: true }));
  const alias = path.join(f.root, 'site-alias');
  await symlink(f.paths.site, alias);
  const output = path.join(alias, 'assembled-output');
  f.args[f.args.indexOf('--out') + 1] = output;
  const before = await snapshotTree(f.root);

  const rejected = f.run();
  assert.notEqual(rejected.status, 0);
  assert.match(rejected.stderr, /output parent/);
  await assert.rejects(lstat(path.join(f.paths.site, 'assembled-output')), { code: 'ENOENT' });
  assert.deepEqual(await snapshotTree(f.root), before);
});

test('assembly refuses an existing output ancestor of all inputs without mutation', async (t) => {
  const f = await fixture();
  t.after(() => rm(f.root, { recursive: true, force: true }));
  f.args[f.args.indexOf('--out') + 1] = f.root;
  const before = await snapshotTree(f.root);
  const rejected = f.run();
  assert.notEqual(rejected.status, 0);
  assert.match(rejected.stderr, /refusing to overwrite existing output/);
  assert.deepEqual(await snapshotTree(f.root), before);
});

test('GUI assembly rejects an oversized runtime receipt before JSON parsing', async (t) => {
  const f = await fixture({ gui: true });
  t.after(() => rm(f.root, { recursive: true, force: true }));
  const runtimeReceiptPath = path.join(f.paths.guiRuntime, 'runtime-input.json');
  const runtimeReceipt = JSON.parse(await readFile(runtimeReceiptPath, 'utf8'));
  const runtimeReceiptBytes = Buffer.from(`${' '.repeat(64 * 1024 + 1)}${JSON.stringify(runtimeReceipt)}`);
  await writeFile(runtimeReceiptPath, runtimeReceiptBytes);
  const buildReceiptPath = f.args[f.args.indexOf('--gui-build-receipt') + 1];
  const buildReceipt = JSON.parse(await readFile(buildReceiptPath, 'utf8'));
  Object.assign(buildReceipt.outputs['runtime-input.json'], { size_bytes: runtimeReceiptBytes.length, sha256: sha(runtimeReceiptBytes) });
  const buildReceiptBytes = Buffer.from(JSON.stringify(buildReceipt));
  await writeFile(buildReceiptPath, buildReceiptBytes);
  Object.assign(f.lock.inputs.guiRuntime.buildReceipt, { size: buildReceiptBytes.length, sha256: sha(buildReceiptBytes) });
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  assert.match(f.run().stderr, /invalid GUI runtime pin: runtime-input.json/);
});

test('GUI CLI arguments must match whether the lock declares GUI runtime pins', async (t) => {
  const headless = await fixture();
  t.after(() => rm(headless.root, { recursive: true, force: true }));
  headless.args.push('--gui-runtime-input', headless.paths.guiRuntime);
  assert.match(headless.run().stderr, /require GUI runtime pins/);
  const gui = await fixture({ gui: true });
  t.after(() => rm(gui.root, { recursive: true, force: true }));
  gui.args.splice(gui.args.indexOf('--gui-runtime-input'), 4);
  assert.match(gui.run().stderr, /require --gui-runtime-input and --gui-build-receipt/);
});

test('lock verifier validates optional GUI pins and counts only the three emitted GUI files', async (t) => {
  const f = await fixture({ gui: true });
  t.after(() => rm(f.root, { recursive: true, force: true }));
  const valid = f.runLock();
  assert.equal(valid.status, 0, valid.stderr);
  assert.equal(JSON.parse(valid.stdout).guiRuntime, true);
  assert.equal(JSON.parse(valid.stdout).artifactPaths, f.lock.files.length + 3);
  const collision = f.lock.files.find((entry) => entry.source === 'site:main.js');
  collision.target = 'runtime/gui';
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  assert.match(f.runLock().stderr, /GUI runtime target collides with lock artifact/);
  collision.target = 'main.js';
  const gzipPin = { ...f.lock.inputs.guiRuntime['blender.wasm.gz'] };
  f.lock.inputs.guiRuntime['blender.wasm.gz'].sha256 = '0'.repeat(64);
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  assert.match(f.runLock().stderr, /GUI deterministic gzip receipt pin/);
  f.lock.inputs.guiRuntime['blender.wasm.gz'] = gzipPin;
  f.lock.inputs.guiRuntime['blender.wasm.gz'].size = 100 * 1024 * 1024;
  await writeFile(f.lockPath, JSON.stringify(f.lock));
  assert.match(f.runLock().stderr, /GUI runtime pin missing or malformed: blender.wasm.gz/);
});

test('failed acquisition removes partial bytes and exact retry is cacheable', async (t) => {
  const root = await mkdtemp(path.join(os.tmpdir(), 'blr-acquire-fixture-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const destination = path.join(root, 'cache', 'payload.bin');
  const bytes = Buffer.from('verified payload');
  const pin = { size: bytes.length, sha256: sha(bytes) };
  const fake = (body) => async () => new Response(body, { status: 200, headers: { 'content-length': String(body.length) } });
  await assert.rejects(atomicDownload('https://assets.invalid/payload', destination, { ...pin, sha256: 'f'.repeat(64) }, fake(bytes)));
  assert.deepEqual(await readdir(path.dirname(destination)), []);
  const stalled = async (_url, { signal }) => new Response(new ReadableStream({
    start(controller) { signal.addEventListener('abort', () => controller.error(signal.reason), { once: true }); },
  }), { status: 200 });
  await assert.rejects(atomicDownload('https://assets.invalid/payload', destination, pin, stalled, 15));
  assert.deepEqual(await readdir(path.dirname(destination)), []);
  await atomicDownload('https://assets.invalid/payload', destination, pin, fake(bytes));
  assert.equal(await readFile(destination, 'utf8'), bytes.toString());
  await assert.rejects(atomicDownload('https://assets.invalid/payload', destination, pin, fake(bytes)), /refusing to overwrite/);
});

test('final publication refuses a concurrently created output without touching it', async (t) => {
  const root = await mkdtemp(path.join(os.tmpdir(), 'blr-publish-fixture-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const stage = path.join(root, 'stage');
  const output = path.join(root, 'out');
  await mkdir(stage);
  await writeFile(path.join(stage, 'artifact.txt'), 'ours');
  await mkdir(output);
  await writeFile(path.join(output, 'user.txt'), 'keep');
  await assert.rejects(publishDirectoryNoReplace(stage, output), { code: 'EEXIST' });
  assert.equal(await readFile(path.join(output, 'user.txt'), 'utf8'), 'keep');
  assert.equal(await readFile(path.join(stage, 'artifact.txt'), 'utf8'), 'ours');
});

test('a failed publication keeps an empty directory that replaced its claim', async (t) => {
  const root = await mkdtemp(path.join(os.tmpdir(), 'blr-publish-fixture-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const stage = path.join(root, 'stage');
  const output = path.join(root, 'out');
  await mkdir(stage);
  await writeFile(path.join(stage, 'artifact.txt'), 'ours');
  let replacement;
  const onClaim = async () => {
    // ext4 commonly reuses the freed inode number at once; the pause moves the replacement's birth
    // time past the coarse timestamp tick, so only birth time tells the two directories apart.
    await rmdir(output);
    await new Promise((resolve) => { setTimeout(resolve, 20); });
    await mkdir(output);
    replacement = await lstat(output, { bigint: true });
    throw new Error('claim record failed');
  };
  await assert.rejects(publishDirectoryNoReplace(stage, output, { onClaim }), /claim record failed/);
  const kept = await lstat(output, { bigint: true });
  assert.deepEqual([kept.dev, kept.ino, kept.birthtimeNs], [replacement.dev, replacement.ino, replacement.birthtimeNs]);
  assert.equal(await readFile(path.join(stage, 'artifact.txt'), 'utf8'), 'ours');
});

function runWithFaults(f, faults) {
  return spawnSync(process.execPath, ['--import', faultInjection, assemble, ...f.args], {
    encoding: 'utf8', env: { ...process.env, ...faults },
  });
}

async function treeOrNull(root) {
  try { return await snapshotTree(root); } catch (error) { if (error.code === 'ENOENT') return null; throw error; }
}

test('assembly publishes the bytes it hashed even when the source is replaced after verification', async (t) => {
  const f = await fixture();
  t.after(() => rm(f.root, { recursive: true, force: true }));
  const source = path.join(f.paths.notices, 'NOTICE.txt');
  const pinned = await readFile(source);
  const unpinned = Buffer.from('Unpinned replacement notice\n');
  const replacement = path.join(f.root, 'NOTICE.replacement');
  await writeFile(replacement, unpinned);
  const faultLog = path.join(f.root, 'fault.log');

  const result = runWithFaults(f, {
    BLR_FAULT_LOG: faultLog, BLR_FAULT_REPLACE_PATH: source, BLR_FAULT_REPLACEMENT_PATH: replacement,
  });
  const events = await readFile(faultLog, 'utf8');
  assert.ok(events.includes(`replaced ${source} after `), `source was not replaced during assembly:\n${events}`);
  assert.deepEqual(await readFile(source), unpinned);
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(await readFile(path.join(f.output, 'notices/NOTICE.txt')), pinned, 'artifact contains unpinned replacement bytes');
  const manifest = JSON.parse(await readFile(path.join(f.output, 'artifact-manifest.json'), 'utf8'));
  const record = manifest.files.find((entry) => entry.path === 'notices/NOTICE.txt');
  assert.deepEqual({ size: record.size, sha256: record.sha256 }, { size: pinned.length, sha256: sha(pinned) });
});

test('assembly killed before any publication step leaves no partial output and the next run recovers or refuses an unproven claim', async (t) => {
  const f = await fixture();
  t.after(() => rm(f.root, { recursive: true, force: true }));
  const reference = path.join(f.root, 'reference');
  const referenceRun = spawnSync(process.execPath, [assemble, ...f.args.slice(0, -1), reference], { encoding: 'utf8' });
  assert.equal(referenceRun.status, 0, referenceRun.stderr);
  const expected = await snapshotTree(reference);
  const stagePrefix = `.${path.basename(f.output)}.`;
  const leftovers = async () => (await readdir(f.root)).filter((name) => name.startsWith(stagePrefix)).sort();
  const violations = [];
  const observed = new Set();
  let completedAt;
  for (let killAt = 1; killAt <= 100; killAt += 1) {
    const faultLog = path.join(f.root, `fault-${killAt}.log`);
    // Arm once the staged artifact is complete, then kill before the killAt-th filesystem mutation.
    const faulted = runWithFaults(f, {
      BLR_FAULT_LOG: faultLog, BLR_FAULT_ARM_SUFFIX: `${path.sep}artifact-manifest.json`, BLR_FAULT_KILL_AT: String(killAt),
    });
    const events = await readFile(faultLog, 'utf8');
    assert.match(events, /^armed after writeFile .*artifact-manifest\.json$/m, events);
    if (faulted.signal === null) {
      assert.equal(faulted.status, 0, faulted.stderr);
      assert.doesNotMatch(events, /^killed before/m);
      assert.deepEqual(await snapshotTree(f.output), expected);
      assert.deepEqual(await leftovers(), []);
      completedAt = killAt;
      break;
    }
    assert.equal(faulted.signal, 'SIGKILL', faulted.stderr);
    assert.match(events, new RegExp(`^killed before mutation ${killAt}$`, 'm'));
    const step = `kill before ${events.match(/^mutation \d+ .*$/gm).at(-1)}`;
    const interrupted = await treeOrNull(f.output);
    const complete = interrupted !== null && isDeepStrictEqual(interrupted, expected);
    if (interrupted !== null && interrupted.length !== 0 && !complete) {
      violations.push(`${step}: visible partial output with ${interrupted.length} of ${expected.length} entries`);
    }
    // An empty output is provably this run's claim only once its stage recorded the claim identity.
    const interruptedStages = await leftovers();
    const claimRecords = [];
    for (const name of interruptedStages) {
      try { claimRecords.push(await readFile(path.join(f.root, name, 'claim'), 'utf8')); } catch (error) { if (error.code !== 'ENOENT') throw error; }
    }
    const recorded = claimRecords.some((record) => record.length !== 0);
    const state = interrupted === null ? 'absent'
      : interrupted.length === 0 ? (recorded ? 'empty claim' : 'unrecorded claim') : complete ? 'complete' : 'partial';
    observed.add(state);
    t.diagnostic(`${step.replaceAll(f.root, '<root>')}: ${state}`);
    let retry = f.run();
    if (state === 'empty claim' && retry.status === 0 && !retry.stderr.includes(`released interrupted output claim: ${f.output}`)) {
      violations.push(`${step}: next run did not report releasing the interrupted claim`);
    }
    if (state === 'unrecorded claim') {
      // Killed between mkdir(2) and the identity write: nothing proves the empty output is this
      // run's claim, so the next run refuses it and keeps the evidence until an operator removes it.
      const reason = /^refusing to overwrite existing output: .*; empty directory not proven to be the claim of .*: owner process \d+ is gone, but its output claim identity is not recorded$/m;
      if (retry.status === 0 || !reason.test(retry.stderr)) violations.push(`${step}: an unrecorded claim was not refused with its reason`);
      if (!isDeepStrictEqual(await treeOrNull(f.output), []) || !isDeepStrictEqual(await leftovers(), interruptedStages)) {
        violations.push(`${step}: the refused run did not keep the empty output and its stage`);
      }
      await rm(f.output, { recursive: true, force: true });
      retry = f.run();
    }
    if (complete) {
      if (retry.status === 0 || !/refusing to overwrite existing output/.test(retry.stderr)) {
        violations.push(`${step}: a complete published output was not refused`);
      }
      await rm(f.output, { recursive: true });
      retry = f.run();
    }
    if (retry.status !== 0) violations.push(`${step}: next run failed: ${retry.stderr.trim()}`);
    else if (!isDeepStrictEqual(await snapshotTree(f.output), expected)) violations.push(`${step}: next run published a different artifact`);
    const remaining = await leftovers();
    if (remaining.length !== 0) violations.push(`${step}: stale staging entries remain after the next run: ${remaining.join(',')}`);
    await rm(f.output, { recursive: true, force: true });
    for (const name of remaining) await rm(path.join(f.root, name), { recursive: true, force: true });
  }
  assert.deepEqual(violations, []);
  assert.ok(completedAt > 3, `publication was interrupted at only ${completedAt === undefined ? 'unbounded' : completedAt - 1} steps`);
  // The interruptions cover every state publication passes through, including its empty claim
  // before and after the claim identity is recorded.
  assert.deepEqual([...observed].sort(), ['absent', 'complete', 'empty claim', 'unrecorded claim']);
});

test('pinned reads return exactly the hashed bytes and reject drift, growth and symlinks', async (t) => {
  const root = await mkdtemp(path.join(os.tmpdir(), 'blr-pinned-read-fixture-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const file = path.join(root, 'input.txt');
  const bytes = Buffer.from('pinned input\n');
  const pin = { size: bytes.length, sha256: sha(bytes) };
  await writeFile(file, bytes);
  const read = await readPinnedFile(file, pin, 'fixture/input.txt');
  assert.deepEqual(read, { bytes, size: bytes.length, sha256: pin.sha256 });
  await writeFile(file, Buffer.concat([bytes, Buffer.from('x')]));
  await assert.rejects(readPinnedFile(file, pin, 'fixture/input.txt'), /pin mismatch: fixture\/input\.txt; .* got 14 bytes/);
  await writeFile(file, bytes.subarray(1));
  await assert.rejects(readPinnedFile(file, pin, 'fixture/input.txt'), /pin mismatch: fixture\/input\.txt; .* got 12 bytes/);
  await writeFile(file, Buffer.from('pinned INPUT\n'));
  await assert.rejects(readPinnedFile(file, pin, 'fixture/input.txt'), /pin mismatch: fixture\/input\.txt/);
  const link = path.join(root, 'link.txt');
  await writeFile(file, bytes);
  await symlink(file, link);
  await assert.rejects(readPinnedFile(link, pin, 'fixture/link.txt'), /not a regular file: fixture\/link\.txt/);
  await assert.rejects(readPinnedFile(file, { size: -1, sha256: pin.sha256 }, 'fixture/input.txt'), /invalid pin/);
});

test('final publication never replaces a concurrently created empty directory and checks the stage first', async (t) => {
  const root = await mkdtemp(path.join(os.tmpdir(), 'blr-publish-fixture-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const stage = path.join(root, 'stage');
  const output = path.join(root, 'out');
  await mkdir(stage);
  await writeFile(path.join(stage, 'artifact.txt'), 'ours');
  await mkdir(output);
  const claimed = await lstat(output);
  // rename(2) would silently replace this empty directory; publication must refuse it.
  await assert.rejects(publishDirectoryNoReplace(stage, output), { code: 'EEXIST' });
  assert.equal((await lstat(output)).ino, claimed.ino);
  assert.deepEqual(await readdir(output), []);
  assert.equal(await readFile(path.join(stage, 'artifact.txt'), 'utf8'), 'ours');
  await rm(output, { recursive: true });
  await symlink(path.join(stage, 'artifact.txt'), path.join(stage, 'alias.txt'));
  await assert.rejects(publishDirectoryNoReplace(stage, output), /staged output contains non-regular entry: alias\.txt/);
  await assert.rejects(lstat(output), { code: 'ENOENT' });
  await rm(path.join(stage, 'alias.txt'));
  await publishDirectoryNoReplace(stage, output);
  assert.equal(await readFile(path.join(output, 'artifact.txt'), 'utf8'), 'ours');
  await assert.rejects(lstat(stage), { code: 'ENOENT' });
});

function killPublisher(output, kill, faultLog) {
  // A real owner: this child stages an artifact, publishes it, and is killed before the kill-th
  // mutation, or before the first mutation named kill (for example 'rename').
  const script = `
    import { writeFile } from 'node:fs/promises';
    import path from 'node:path';
    import { createOwnedStage, publishOwnedStage } from ${JSON.stringify(buildLib)};
    const output = process.argv[1];
    const stage = await createOwnedStage(output);
    await writeFile(path.join(stage.artifact, 'artifact-manifest.json'), '{}', { flag: 'wx' });
    await publishOwnedStage(stage, output);
  `;
  const result = spawnSync(process.execPath, ['--import', faultInjection, '--input-type=module', '-e', script, output], {
    encoding: 'utf8',
    env: {
      ...process.env, BLR_FAULT_LOG: faultLog, BLR_FAULT_ARM_SUFFIX: `${path.sep}artifact-manifest.json`,
      ...(typeof kill === 'number' ? { BLR_FAULT_KILL_AT: String(kill) } : { BLR_FAULT_KILL_BEFORE: kill }),
    },
  });
  assert.equal(result.signal, 'SIGKILL', result.stderr);
}

test('stale staging recovery removes only dead owned stages and releases only their empty claim', async (t) => {
  const root = await mkdtemp(path.join(os.tmpdir(), 'blr-recovery-fixture-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const output = path.join(root, 'out');
  const stages = async (base = 'out') => (await readdir(root)).filter((name) => name.startsWith(`.${base}.assemble-`)).sort();
  // Killed before rename: a stage holding its recorded claim, and an empty output directory.
  killPublisher(output, 'rename', path.join(root, 'claimed.log'));
  const [claimed] = await stages();
  assert.deepEqual(await readdir(output), []);
  // Dead owners relabelled as another host, another PID namespace (for example a container sharing
  // the hostname and output mount), or without a recorded namespace: liveness is unprovable here.
  const relabelled = {};
  for (const [label, edit] of Object.entries({
    foreign: (owner) => ({ ...owner, hostname: `${owner.hostname}-other` }),
    namespaced: (owner) => ({ ...owner, pidNamespace: 'pid:[1]' }),
    unscoped: ({ pidNamespace, ...owner }) => owner,
  })) {
    const before = await stages();
    killPublisher(output, 1, path.join(root, `${label}.log`));
    const name = (await stages()).find((candidate) => !before.includes(candidate));
    const ownerFile = path.join(root, name, 'owner.json');
    const owner = JSON.parse(await readFile(ownerFile, 'utf8'));
    assert.equal(owner.pidNamespace, await readlink('/proc/self/ns/pid'));
    assert.equal(owner.uid, process.getuid());
    await writeFile(ownerFile, JSON.stringify(edit(owner)));
    relabelled[label] = path.join(root, name);
  }
  // A dead stage of a different output must not be touched by this output's recovery.
  killPublisher(path.join(root, 'other'), 1, path.join(root, 'other.log'));
  const [other] = await stages('other');
  // A live owner's stage, an unrecorded (older builder) directory and a symlink that only match the name pattern.
  const live = await createOwnedStage(output);
  const unrecorded = path.join(root, '.out.assemble-1-0123abc');
  await mkdir(unrecorded);
  await writeFile(path.join(unrecorded, 'keep.txt'), 'keep');
  const linked = path.join(root, '.out.assemble-2-0123456789abcdef');
  await mkdir(path.join(root, 'target'));
  await symlink(path.join(root, 'target'), linked);

  await assert.rejects(requireNewOutput(output), /refusing to overwrite existing output/);
  await requireNewOutput(output, { allowInterruptedClaim: true });
  const recovered = await recoverStaleStages(output);
  assert.deepEqual(recovered.removed, [path.join(root, claimed)]);
  assert.equal(recovered.releasedClaim, true);
  assert.deepEqual(recovered.retained.map(({ root: retainedRoot }) => retainedRoot).sort(), [
    ...Object.values(relabelled), live.root, unrecorded, linked,
  ].sort());
  const reason = (stageRoot) => recovered.retained.find((entry) => entry.root === stageRoot).reason;
  assert.match(reason(live.root), new RegExp(`owner process ${process.pid} is running`));
  assert.match(reason(relabelled.foreign), /^owner hostname ".*-other" differs$/);
  assert.equal(reason(relabelled.namespaced), 'owner pidNamespace "pid:[1]" differs');
  assert.equal(reason(relabelled.unscoped), 'owner liveness unknown: pidNamespace unavailable');
  await assert.rejects(lstat(output), { code: 'ENOENT' });
  await assert.rejects(lstat(path.join(root, claimed)), { code: 'ENOENT' });
  assert.equal(await readFile(path.join(unrecorded, 'keep.txt'), 'utf8'), 'keep');
  assert.equal(await readlink(linked), path.join(root, 'target'));
  for (const stageRoot of Object.values(relabelled)) await lstat(path.join(stageRoot, 'artifact', 'artifact-manifest.json'));
  await lstat(path.join(root, other, 'artifact', 'artifact-manifest.json'));
  await lstat(live.artifact);

  // An empty output without a recorded claim is someone else's: refuse it and leave it in place.
  await mkdir(output);
  await assert.rejects(requireNewOutput(output, { allowInterruptedClaim: true }), /refusing to overwrite existing output/);
  assert.equal((await recoverStaleStages(output)).releasedClaim, false);
  assert.deepEqual(await readdir(output), []);
});

// A real owner killed just before rename(2): its stage recorded the claim, and the output is that
// empty claim directory.
async function interruptedClaim(t) {
  const root = await mkdtemp(path.join(os.tmpdir(), 'blr-claim-fixture-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const output = path.join(root, 'out');
  const faultLog = path.join(root, 'fault.log');
  killPublisher(output, 'rename', faultLog);
  assert.match(await readFile(faultLog, 'utf8'), /^mutation (\d+) rename .*\nkilled before mutation \1$/m);
  const [name, ...others] = (await readdir(root)).filter((entry) => entry.startsWith('.out.assemble-'));
  assert.deepEqual(others, []);
  const stage = path.join(root, name);
  const { pid } = JSON.parse(await readFile(path.join(stage, 'owner.json'), 'utf8'));
  assert.deepEqual(await readdir(output), []);
  return { output, stage, pid, claimFile: path.join(stage, 'claim'), claimed: await lstat(output, { bigint: true }) };
}

const unprovenClaim = (output, stage, reason) => ({
  message: `refusing to overwrite existing output: ${output}; empty directory not proven to be the claim of ${stage}: ${reason}`,
});

test('stale recovery releases an empty output whose identity its dead stage recorded', async (t) => {
  const { output, stage, pid, claimFile, claimed } = await interruptedClaim(t);
  assert.deepEqual(JSON.parse(await readFile(claimFile, 'utf8')), {
    schema: 'blr-web-claim-v1', dev: String(claimed.dev), ino: String(claimed.ino), birthtimeNs: String(claimed.birthtimeNs),
  });
  // While a running owner also holds a claim it may be publishing, so even the proven claim is kept.
  const live = await createOwnedStage(output);
  await writeFile(path.join(live.root, 'claim'), '', { flag: 'wx' });
  const blocked = `owner process ${pid} is gone, but another staging directory holds an output claim`;
  await assert.rejects(requireNewOutput(output, { allowInterruptedClaim: true }), unprovenClaim(output, stage, blocked));
  assert.deepEqual(await recoverStaleStages(output), {
    removed: [], releasedClaim: false,
    retained: [{ root: live.root, reason: `owner process ${process.pid} is running` }, { root: stage, reason: blocked }]
      .sort((left, right) => (left.root < right.root ? -1 : 1)),
  });
  assert.deepEqual(await readdir(output), []);
  await rm(live.root, { recursive: true });
  await requireNewOutput(output, { allowInterruptedClaim: true });
  assert.deepEqual(await recoverStaleStages(output), { removed: [stage], releasedClaim: true, retained: [] });
  await assert.rejects(lstat(output), { code: 'ENOENT' });
  await assert.rejects(lstat(stage), { code: 'ENOENT' });
});

test('stale recovery keeps an empty output that replaced the claim its dead stage recorded', async (t) => {
  const { output, stage, pid, claimed } = await interruptedClaim(t);
  // Another process removes the claim and creates its own empty directory at the output path.
  await rmdir(output);
  await mkdir(output);
  const replaced = await lstat(output, { bigint: true });
  if (['dev', 'ino', 'birthtimeNs'].every((field) => replaced[field] === claimed[field])) {
    t.skip('the filesystem gave the replacement directory the claim\'s dev, ino and birth time, so no identity can tell them apart');
    return;
  }
  t.diagnostic(replaced.ino === claimed.ino ? 'the replacement reused the claim inode number; only its birth time differs' : 'the replacement has a new inode number');
  const reason = `owner process ${pid} is gone, but its recorded output claim differs from the empty output`;
  await assert.rejects(requireNewOutput(output, { allowInterruptedClaim: true }), unprovenClaim(output, stage, reason));
  assert.deepEqual(await recoverStaleStages(output), { removed: [], releasedClaim: false, retained: [{ root: stage, reason }] });
  const kept = await lstat(output, { bigint: true });
  assert.deepEqual([kept.dev, kept.ino, kept.birthtimeNs], [replaced.dev, replaced.ino, replaced.birthtimeNs]);
  assert.deepEqual(await readdir(output), []);
  await lstat(path.join(stage, 'artifact', 'artifact-manifest.json'));
  // Once that directory is gone, the dead stage claims nothing and recovery removes it.
  await rmdir(output);
  assert.deepEqual(await recoverStaleStages(output), { removed: [stage], releasedClaim: false, retained: [] });
});

test('stale recovery keeps an empty output whose dead stage recorded no readable claim identity', async (t) => {
  const { output, stage, pid, claimFile } = await interruptedClaim(t);
  for (const [record, problem] of [
    // Killed between mkdir(2) and the identity write, or staged by an older builder.
    ['', 'its output claim identity is not recorded'],
    ['{"schema":"blr-web-claim-v1","dev":"1"}\n', 'its output claim record is unreadable'],
  ]) {
    await writeFile(claimFile, record);
    const reason = `owner process ${pid} is gone, but ${problem}`;
    await assert.rejects(requireNewOutput(output, { allowInterruptedClaim: true }), unprovenClaim(output, stage, reason));
    assert.deepEqual(await recoverStaleStages(output), { removed: [], releasedClaim: false, retained: [{ root: stage, reason }] });
    assert.deepEqual(await readdir(output), []);
    assert.equal(await readFile(claimFile, 'utf8'), record);
  }
});
