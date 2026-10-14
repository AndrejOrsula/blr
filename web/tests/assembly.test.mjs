import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { lstat, mkdtemp, mkdir, readFile, readlink, readdir, rm, symlink, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import test from 'node:test';
import { gzipSync } from 'node:zlib';
import { atomicDownload, publishDirectoryNoReplace } from '../build/lib.mjs';

const buildRoot = path.resolve(import.meta.dirname, '../build');
const assemble = path.join(buildRoot, 'assemble.mjs');
const verifyLock = path.join(buildRoot, 'verify-lock.mjs');
const showcase = path.resolve(import.meta.dirname, '../site/showcase/index.html');
const showcaseCss = path.resolve(import.meta.dirname, '../site/site.css');
const sha = (data) => createHash('sha256').update(data).digest('hex');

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

async function fixture({ gui = false } = {}) {
  const root = await mkdtemp(path.join(os.tmpdir(), 'blr-assembly-fixture-'));
  const paths = Object.fromEntries(['site', 'guest', 'protocol', 'notices', 'compiler', 'runtime', 'guiRuntime'].map((name) => [name, path.join(root, name)]));
  for (const dir of Object.values(paths)) await mkdir(dir, { recursive: true });
  const compilerManifestText = JSON.stringify({ schema: 'blr-rust-compiler-assets-v1', assets: [
    { file: 'compiler/assets/compiler.wasm.br', bytes: Buffer.byteLength('compiler-payload'), sha256: sha('compiler-payload') },
  ] });
  const demoKitFiles = ['Inter4.woff2', 'favicon.svg', 'local-font.css', 'theme.js', 'tokens.css'];
  const content = {
    'site/index.html': '<!doctype html><link rel="icon" href="./demo-kit/favicon.svg"><link rel="stylesheet" href="./app.css"><link rel="stylesheet" href="./demo-kit/tokens.css"><link rel="stylesheet" href="./demo-kit/local-font.css"><script src="./demo-kit/theme.js"></script><script type="module" src="./main.js"></script>',
    'site/showcase/index.html': '<!doctype html><title>Showcase moved</title><a href="../#playground">Open the runnable playground</a>',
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
    } },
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
      schema: 'blr-blender-gui-build-v1', source_revision: 'fixture-revision',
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
      build_script_sha256: sha('build-script'), build_log: { size_bytes: 1, sha256: sha('log') },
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
  const args = ['--lock', lockPath, '--site-root', paths.site, '--guest-root', paths.guest,
    '--protocol-root', paths.protocol, '--notices-root', paths.notices,
    '--compiler-input', paths.compiler, '--runtime-input', paths.runtime];
  if (gui) args.push('--gui-runtime-input', paths.guiRuntime, '--gui-build-receipt', `${paths.guiRuntime}.build-receipt.json`);
  args.push('--out', output);
  const run = () => spawnSync(process.execPath, [assemble, ...args], { encoding: 'utf8' });
  const lockArgs = ['--lock', lockPath, '--site-root', paths.site, '--guest-root', paths.guest,
    '--protocol-root', paths.protocol, '--notices-root', paths.notices];
  const runLock = () => spawnSync(process.execPath, [verifyLock, ...lockArgs], { encoding: 'utf8' });
  return { root, paths, content, lock, lockPath, output, args, run, runLock, gui };
}

test('showcase route offers an accessible playground link without static gallery content', async () => {
  const [html, css] = await Promise.all([readFile(showcase, 'utf8'), readFile(showcaseCss, 'utf8')]);
  assert.match(html, /<html lang="en">/);
  assert.match(html, /<h1>The showcase moved<\/h1>/);
  assert.match(html, /<a href="\.\.\/#playground">Open the runnable playground<\/a>/);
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
  assert.equal(assemblyEvidence.applicationGraph.nodes.length, 10);
  assert.ok(assemblyEvidence.applicationGraph.nodes.some((node) => node.path === 'demo-kit/Inter4.woff2'));
  assert.ok(assemblyEvidence.applicationGraph.nodes.some((node) => node.path === 'demo-kit/favicon.svg'));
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
  assert.ok(manifest.files.some((entry) => entry.path === 'demo-kit/favicon.svg'));
  assert.ok(!manifest.files.some((entry) => /^(?:gallery(?:\/|\.json$)|build-provenance\.json|gallery\.js$)/.test(entry.path)));
  assert.equal(await readFile(path.join(f.output, 'showcase/index.html'), 'utf8').then((html) => html.includes('href="../#playground"')), true);
  const secondOutput = path.join(f.root, 'out-repeat');
  const repeated = spawnSync(process.execPath, [assemble, ...f.args.slice(0, -1), secondOutput], { encoding: 'utf8' });
  assert.equal(repeated.status, 0, repeated.stderr);
  assert.deepEqual(JSON.parse(repeated.stdout).applicationGraph, assemblyEvidence.applicationGraph);
  const repeatedManifest = await readFile(path.join(secondOutput, 'artifact-manifest.json'));
  assert.deepEqual(repeatedManifest, await readFile(path.join(f.output, 'artifact-manifest.json')));
  for (const record of manifest.files) {
    assert.deepEqual(await readFile(path.join(secondOutput, record.path)), await readFile(path.join(f.output, record.path)));
  }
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

test('assembly fails closed on a missing locked application module edge', async (t) => {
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

test('assembles a separate GUI runtime without publishing its raw Wasm or receipt', async (t) => {
  const f = await fixture({ gui: true });
  t.after(() => rm(f.root, { recursive: true, force: true }));
  const result = f.run();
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

test('GUI assembly fails closed on changed, missing, or extra runtime inputs and on receipt or compression drift', async (t) => {
  const f = await fixture({ gui: true });
  t.after(() => rm(f.root, { recursive: true, force: true }));
  const jsPath = path.join(f.paths.guiRuntime, 'blender.js');
  const originalJs = await readFile(jsPath);
  await writeFile(jsPath, Buffer.from('changed-loader-payload'));
  assert.match(f.run().stderr, /input inventory mismatch|pin mismatch/);
  await writeFile(jsPath, originalJs);
  await rm(path.join(f.paths.guiRuntime, 'blender.wasm.gz'));
  assert.match(f.run().stderr, /input inventory mismatch/);
  await writeFile(path.join(f.paths.guiRuntime, 'blender.wasm.gz'), f.lock.inputs.guiRuntime['blender.wasm.gz'].sha256);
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
