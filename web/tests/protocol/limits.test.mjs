import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';
import {
  BEGIN_MARKER, END_MARKER, SPEC_PATH, TARGETS, rewriteRegion, syncProtocolLimits,
} from '../../build/protocol-limits.mjs';
import { sceneProtocolLimits } from '../../site/protocol/validate.js';

const repoRoot = fileURLToPath(new URL('../../..', import.meta.url));
const generator = path.join(repoRoot, 'web/build/protocol-limits.mjs');
const spec = JSON.parse(await readFile(path.join(repoRoot, SPEC_PATH), 'utf8'));

function runGenerator(root, ...args) {
  const result = spawnSync(process.execPath, [generator, ...args, '--root', root], { encoding: 'utf8' });
  if (result.error) throw result.error;
  return result;
}

async function copyTargets(t) {
  const root = await mkdtemp(path.join(os.tmpdir(), 'blr-protocol-limits-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  for (const file of [SPEC_PATH, ...TARGETS.map(target => target.file)]) {
    await mkdir(path.dirname(path.join(root, file)), { recursive: true });
    await writeFile(path.join(root, file), await readFile(path.join(repoRoot, file)));
  }
  return root;
}

async function edit(root, file, from, to) {
  const filename = path.join(root, file);
  const text = await readFile(filename, 'utf8');
  assert.equal(text.split(from).length, 2, `${file}: edit anchor ${JSON.stringify(from)} is unique`);
  await writeFile(filename, text.replace(from, to));
}

test('every generated protocol-limit region matches web/protocol/spec.json', async () => {
  const result = await syncProtocolLimits({ root: repoRoot });
  assert.deepEqual(result, { problems: [], stale: [], targets: TARGETS.length });
  assert.deepEqual(sceneProtocolLimits, spec.limits);
  assert.deepEqual(TARGETS.map(target => target.file), [
    'web/site/protocol/validate.js', 'web/site/app.js', 'web/site/gui-transport.js', 'web/site/blender-runner.js',
    'web/site/scene-viewer.js', 'web/guest/blr_demo.rs', 'web/bridge/src/lib.rs', 'web/guest/tests/check_examples.py',
    'web/runtime/gui/session_driver.py',
  ]);
});

test('region rewriting replaces only marked lines and rejects missing, duplicated or altered markers', () => {
  const begin = `// ${BEGIN_MARKER}`;
  const end = `// ${END_MARKER}`;
  const text = ['head', begin, 'const OLD = 1;', end, 'tail', ''].join('\n');
  const next = rewriteRegion(text, '//', ['const NEW = 2;'], 'a.js');
  assert.equal(next, ['head', begin, 'const NEW = 2;', end, 'tail', ''].join('\n'));
  assert.equal(rewriteRegion(next, '//', ['const NEW = 2;'], 'a.js'), next);
  assert.throws(() => rewriteRegion('head\n', '//', [], 'a.js'), /^Error: a\.js: expected exactly one begin marker, found 0$/);
  assert.throws(() => rewriteRegion([begin, begin, end].join('\n'), '//', [], 'b.js'), /b\.js: expected exactly one begin marker, found 2/);
  assert.throws(() => rewriteRegion([begin, end, end].join('\n'), '//', [], 'c.js'), /c\.js: expected exactly one end marker, found 2/);
  assert.throws(() => rewriteRegion([end, begin].join('\n'), '//', [], 'd.js'), /d\.js: end marker precedes begin marker/);
  assert.throws(() => rewriteRegion([`  ${begin}`, end].join('\n'), '//', [], 'e.js'), /e\.js:1: generated-region marker must be exactly/);
  assert.throws(() => rewriteRegion([`# ${BEGIN_MARKER}`, end].join('\n'), '//', [], 'f.py'), /f\.py:1: generated-region marker must be exactly/);
  assert.throws(() => rewriteRegion([begin, end].join('\r\n'), '//', [], 'g.js'), /g\.js: carriage returns are not supported/);
});

test('--check names stale or malformed files without writing; --write refuses to write past a malformed file', async t => {
  const root = await copyTargets(t);
  const appFile = path.join(root, 'web/site/app.js');
  const bridgeFile = path.join(root, 'web/bridge/src/lib.rs');
  assert.equal(runGenerator(root, '--check').status, 0);

  await edit(root, 'web/site/app.js', 'const MAX_COMMAND_BYTES = 262_144;', 'const MAX_COMMAND_BYTES = 256 * 1024;');
  await edit(root, 'web/bridge/src/lib.rs', `// ${END_MARKER}\n`, '');
  const staleApp = await readFile(appFile, 'utf8');
  const brokenBridge = await readFile(bridgeFile, 'utf8');
  const check = runGenerator(root, '--check');
  assert.equal(check.status, 1);
  assert.match(check.stderr, /protocol limits: web\/bridge\/src\/lib\.rs: expected exactly one end marker, found 0/);
  assert.equal(await readFile(appFile, 'utf8'), staleApp, '--check never writes');

  const blocked = runGenerator(root, '--write');
  assert.equal(blocked.status, 1);
  assert.match(blocked.stderr, /nothing written/);
  assert.equal(await readFile(appFile, 'utf8'), staleApp, 'a malformed target blocks every write');
  assert.equal(await readFile(bridgeFile, 'utf8'), brokenBridge);

  await writeFile(bridgeFile, await readFile(path.join(repoRoot, 'web/bridge/src/lib.rs')));
  const stale = runGenerator(root, '--check');
  assert.equal(stale.status, 1);
  assert.equal(stale.stderr, 'protocol limits: stale generated region: web/site/app.js\n'
    + 'protocol limits: run node web/build/protocol-limits.mjs --write\n');
  const write = runGenerator(root, '--write');
  assert.equal(write.status, 0, write.stderr);
  assert.match(write.stdout, /^protocol limits: updated web\/site\/app\.js\n/);
  assert.equal(await readFile(appFile, 'utf8'), await readFile(path.join(repoRoot, 'web/site/app.js'), 'utf8'));
  assert.equal(runGenerator(root, '--check').status, 0);
  assert.equal(runGenerator(root).status, 2, 'a mode is required');
});

test('a spec change reaches every consumer with stable number formatting', async t => {
  const root = await copyTargets(t);
  await edit(root, SPEC_PATH, '"objects": 64,', '"objects": 12345,');
  const check = runGenerator(root, '--check');
  assert.equal(check.status, 1);
  const named = [...check.stderr.matchAll(/stale generated region: (\S+)/g)].map(match => match[1]);
  assert.deepEqual(named, TARGETS.map(target => target.file).filter(file => file !== 'web/site/app.js'));
  assert.equal(runGenerator(root, '--write').status, 0);
  for (const file of named) {
    const text = await readFile(path.join(root, file), 'utf8');
    assert.match(text, /12_345/, `${file} carries the new object limit`);
    assert.doesNotMatch(text.slice(text.indexOf(BEGIN_MARKER), text.indexOf(END_MARKER)), /\b64\b/, `${file}: no stale object limit`);
  }
  assert.equal(runGenerator(root, '--check').status, 0);
});
