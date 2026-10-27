import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { copyFile, mkdir, mkdtemp, readdir, readFile, rm, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const webRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const committedLibrary = Buffer.from('!<arch>\nfixture rlib bytes\n');
const committedReceipt = `${JSON.stringify({
  compiler: { version: 'rustc 1.83.0-dev', target: 'wasm32-wasip1' },
  args: ['rustc', '/web/guest/adapter.rs', '--target', 'wasm32-wasip1', '--edition=2021'],
}, null, 2)}\n`;

// Stands in for build_authoring_library.mjs: records its arguments, then follows fake.json.
const fakeBuilder = String.raw`
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
const here = path.dirname(fileURLToPath(import.meta.url));
const guest = path.resolve(here, '..');
const config = JSON.parse(fs.readFileSync(path.join(here, 'fake.json'), 'utf8'));
const args = process.argv.slice(2);
fs.appendFileSync(path.join(here, 'calls.log'), JSON.stringify({ args, playwrightModule: process.env.PLAYWRIGHT_MODULE ?? null }) + '\n');
if (args.includes('--check')) {
  if (config.checkFails) { process.stderr.write('receipt drift\n'); process.exit(1); }
  process.stdout.write('verified\n');
  process.exit(0);
}
if (config.compileError) {
  process.stderr.write('error[E0658]: ' + '\x60let\x60 expressions in this position are unstable\n');
  process.exit(1);
}
const out = args[args.indexOf('--out') + 1];
const library = config.library === undefined ? fs.readFileSync(path.join(guest, 'libblr.rlib')) : Buffer.from(config.library);
const receipt = config.receipt === undefined ? fs.readFileSync(path.join(guest, 'libblr.build.json'), 'utf8') : config.receipt;
if (config.symlinkOut) fs.symlinkSync(guest, out);
if (!config.omitOutputs) {
  fs.mkdirSync(out, { recursive: true });
  fs.writeFileSync(path.join(out, 'libblr.rlib'), library);
  fs.writeFileSync(path.join(out, 'libblr.build.json'), receipt);
}
if (config.touchCommitted) fs.appendFileSync(path.join(guest, 'libblr.rlib'), 'changed');
if (!config.omitReport) {
  const digest = createHash('sha256').update(library).digest('hex');
  process.stdout.write('built libblr.rlib: ' + library.byteLength + ' bytes sha256:' + digest + '\n');
  process.stdout.write('consumer exit 0; guest exit 0; stdout "BLR_SCENE_COMMANDS {\\"name\\":\\"BLR_PRIVATE_API_RLIB_MARKER\\"}"\n');
}
`;

async function fixture(t, config = {}, { receipt = committedReceipt } = {}) {
  const root = await mkdtemp(path.join(os.tmpdir(), 'blr-authoring-verifier-test-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  await mkdir(path.join(root, 'web/build'), { recursive: true });
  await mkdir(path.join(root, 'web/guest/tools'), { recursive: true });
  await mkdir(path.join(root, 'tmp'));
  for (const name of ['verify-authoring-library.mjs', 'lib.mjs']) {
    await copyFile(path.join(webRoot, 'build', name), path.join(root, 'web/build', name));
  }
  await writeFile(path.join(root, 'web/guest/libblr.rlib'), committedLibrary);
  await writeFile(path.join(root, 'web/guest/libblr.build.json'), receipt);
  await writeFile(path.join(root, 'web/guest/tools/build_authoring_library.mjs'), fakeBuilder);
  await writeFile(path.join(root, 'web/guest/tools/fake.json'), JSON.stringify(config));
  return root;
}

const requiredArgs = ['--compiler-cache', '/cache', '--node-modules', '/modules', '--chrome-executable', '/chrome'];

function verify(root, args = requiredArgs) {
  return spawnSync(process.execPath, [path.join(root, 'web/build/verify-authoring-library.mjs'), ...args], {
    encoding: 'utf8',
    env: { ...process.env, TMPDIR: path.join(root, 'tmp'), PLAYWRIGHT_MODULE: '/ambient/playwright.mjs' },
  });
}

async function calls(root) {
  try {
    return (await readFile(path.join(root, 'web/guest/tools/calls.log'), 'utf8')).trim().split('\n').map((line) => JSON.parse(line));
  } catch (error) {
    if (error.code === 'ENOENT') return [];
    throw error;
  }
}

async function assertFailure(root, result, message) {
  assert.equal(result.status, 1, result.stdout + result.stderr);
  assert.match(result.stderr, /^guest compiler gate: FAIL$/m);
  assert.ok(result.stderr.includes(message), result.stderr);
  assert.doesNotMatch(result.stdout, /guest compiler gate: PASS/);
  assert.deepEqual(await readdir(path.join(root, 'tmp')), [], 'scratch directory must be removed');
}

test('identical rebuild into a removed scratch directory passes', async (t) => {
  const root = await fixture(t);
  const result = verify(root);
  assert.equal(result.status, 0, result.stdout + result.stderr);
  assert.match(result.stdout, /^guest compiler gate: PASS \(rustc 1\.83\.0-dev, wasm32-wasip1, --edition=2021; web\/guest\/libblr\.rlib 27 bytes sha256:[a-f0-9]{64}; /m);
  const recorded = await calls(root);
  assert.equal(recorded.length, 2);
  const [build, check] = recorded;
  assert.deepEqual(build.args.slice(0, 6), requiredArgs);
  assert.equal(build.args[6], '--out');
  assert.ok(build.args[7].startsWith(path.join(root, 'tmp', 'blr-authoring-verify-')), build.args[7]);
  assert.equal(build.args.length, 8);
  assert.deepEqual(check.args, ['--check']);
  // An ambient PLAYWRIGHT_MODULE would silently replace the explicit --node-modules choice.
  assert.equal(build.playwrightModule, null);
  assert.deepEqual(await readdir(path.join(root, 'tmp')), []);
  assert.deepEqual(await readFile(path.join(root, 'web/guest/libblr.rlib')), committedLibrary);
});

test('a guest compiler error fails with the compiler diagnostic', async (t) => {
  const root = await fixture(t, { compileError: true });
  const result = verify(root);
  await assertFailure(root, result, 'pinned guest compiler build or consumer probe failed (exit 1)');
  assert.match(result.stderr, /error\[E0658\]/);
});

test('a rebuilt library that differs from the committed bytes is drift', async (t) => {
  const root = await fixture(t, { library: '!<arch>\nother bytes\n' });
  await assertFailure(root, verify(root), 'web/guest/libblr.rlib differs from the pinned guest compiler rebuild: committed 27 bytes');
});

test('a rebuilt receipt that differs from the committed bytes is drift', async (t) => {
  const root = await fixture(t, { receipt: `${committedReceipt} ` });
  await assertFailure(root, verify(root), 'web/guest/libblr.build.json differs from the pinned guest compiler rebuild');
});

test('a builder that exits 0 without outputs fails', async (t) => {
  const root = await fixture(t, { omitOutputs: true });
  await assertFailure(root, verify(root), 'rebuilt libblr.rlib is missing');
});

test('a builder that does not report the consumer probe fails', async (t) => {
  const root = await fixture(t, { omitReport: true });
  await assertFailure(root, verify(root), 'builder did not report exactly the rebuilt library it wrote');
});

test('a builder that modifies the committed outputs fails', async (t) => {
  const root = await fixture(t, { touchCommitted: true });
  await assertFailure(root, verify(root), 'builder modified committed web/guest/libblr.rlib');
});

test('a rebuild written through a symlinked output directory fails', async (t) => {
  const root = await fixture(t, { symlinkOut: true });
  await assertFailure(root, verify(root), 'is not a real directory inside the scratch root');
});

test('a failing receipt and hash check fails', async (t) => {
  const root = await fixture(t, { checkFails: true });
  await assertFailure(root, verify(root), 'committed receipt, source or compiler pin check failed (exit 1)');
});

test('a receipt without the pinned guest compiler identity fails', async (t) => {
  const receipt = committedReceipt.replace('--edition=2021', '--edition=2024');
  const root = await fixture(t, {}, { receipt });
  await assertFailure(root, verify(root), 'rebuilt receipt does not record rustc 1.83.0-dev, --target wasm32-wasip1 and --edition=2021');
});

test('missing or unknown arguments fail before the builder runs', async (t) => {
  const root = await fixture(t);
  for (const [args, message] of [
    [['--compiler-cache', '/cache'], 'missing --node-modules'],
    [[...requiredArgs, '--out', '/elsewhere'], 'unknown argument: --out'],
    [[...requiredArgs, '--check'], 'invalid argument: --check'],
  ]) {
    const result = verify(root, args);
    assert.equal(result.status, 1, result.stdout + result.stderr);
    assert.ok(result.stderr.includes(message), result.stderr);
  }
  assert.deepEqual(await calls(root), []);
});

test('authoring builder compiles and serves the captured bytes it hashes', async () => {
  const source = await readFile(path.join(webRoot, 'guest/tools/build_authoring_library.mjs'), 'utf8');
  const compileStart = source.indexOf('async function compileAndProbe(');
  const compileEnd = source.indexOf('\nasync function main()', compileStart);
  assert.notEqual(compileStart, -1);
  assert.notEqual(compileEnd, -1);
  const compile = source.slice(compileStart, compileEnd);
  assert.match(compile, /sourceBytes\.get\("web\/guest\/blr_demo\.rs"\)/);
  assert.match(compile, /harnessInputs\.buffers\.get\(`web\/site\/\$\{siteRelative\}`\)/);
  assert.match(compile, /cacheAssets\.get\(cacheNames\[pathname\]\)/);
  assert.doesNotMatch(compile, /fs\.readFile\(/);
  assert.match(source, /currentInputs\(pins\)[\s\S]*?bytesByPath\.set\(relativePath, bytes\)/);
  assert.match(source, /harnessModuleClosure\(\)[\s\S]*?discovered\.set\(relativePath, bytes\)/);
  assert.match(source, /buffers\.set\(relativePath, await fs\.readFile\(path\.join\(repoRoot, relativePath\)\)\)/);
  assert.match(source, /buffers\.get\("web\/site\/compiler\/cache-manifest\.json"\)/);
  assert.match(source, /compileAndProbe\(options, pinInfo, cacheAssets, capturedInputs\.bytesByPath, harnessInputs\)/);
});
