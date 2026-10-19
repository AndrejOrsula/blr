import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import test from 'node:test';
import {
  comparePublishedDemoKitManifest, demoKitManifestBytes, validateDemoKitRecord, validateLockDemoKit,
} from '../build/demo-kit.mjs';

const webRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const lockPath = path.join(webRoot, 'assets.lock.json');
const lock = JSON.parse(await readFile(lockPath, 'utf8'));
const record = lock.inputs.demoKit;
const clone = (value) => structuredClone(value);

test('the recorded demo-kit manifest reproduces its bytes and matches the vendored files', async () => {
  assert.deepEqual(validateLockDemoKit(lock), { contractVersion: 1, files: 2 });
  for (const name of ['theme.js', 'tokens.css']) {
    const bytes = await readFile(path.join(webRoot, 'site', 'demo-kit', name));
    assert.equal(bytes.length, record.manifest.files[name].bytes, name);
  }
  assert.deepEqual(comparePublishedDemoKitManifest(record, demoKitManifestBytes(record.manifest)),
    { manifestSha256: record.manifestSha256, bytes: 305 });
});

test('a demo-kit record that drifts from the manifest or the vendored files is rejected', () => {
  const cases = [
    ['contract version', (r) => { r.manifest.contract_version = 2; }, /unsupported demo-kit contract version: 2/],
    ['extra manifest file', (r) => { r.manifest.files['extra.css'] = { bytes: 1, sha256: '0'.repeat(64) }; },
      /file set mismatch/],
    ['manifest pin edited', (r) => { r.manifest.files['theme.js'].bytes += 1; }, /does not reproduce its recorded SHA-256/],
    ['reordered keys', (r) => { r.manifest = { files: r.manifest.files, contract_version: 1 }; },
      /does not reproduce its recorded SHA-256/],
    ['manifest URL', (r) => { r.manifestUrl = 'https://example.invalid/MANIFEST.json'; }, /manifest URL mismatch/],
    ['short commit', (r) => { r.sourceCommit = r.sourceCommit.slice(0, 7); }, /full SHA-1/],
    ['unknown field', (r) => { r.note = 'x'; }, /record fields mismatch/],
  ];
  for (const [label, mutate, expected] of cases) {
    const changed = clone(record);
    mutate(changed);
    assert.throws(() => validateDemoKitRecord(changed, lock.files), expected, label);
  }
  const files = clone(lock.files);
  files.find((entry) => entry.source === 'site:demo-kit/tokens.css').sha256 = 'f'.repeat(64);
  assert.throws(() => validateDemoKitRecord(record, files), /differs from the recorded manifest: tokens.css/);
  const unrecorded = clone(lock);
  delete unrecorded.inputs.demoKit;
  assert.throws(() => validateLockDemoKit(unrecorded), /vendored demo kit has no recorded manifest/);
  assert.equal(validateLockDemoKit({ files: [], inputs: {} }), null);
});

test('the published-manifest check accepts only the recorded bytes', async (t) => {
  const changed = Buffer.from(demoKitManifestBytes(record.manifest).toString('utf8').replace('"bytes": 3858', '"bytes": 3859'));
  assert.throws(() => comparePublishedDemoKitManifest(record, changed), /published demo-kit manifest changed/);
  const scratch = await mkdtemp(path.join(tmpdir(), 'blr-demo-kit-'));
  t.after(() => rm(scratch, { recursive: true, force: true }));
  const cli = path.join(webRoot, 'build', 'demo-kit-manifest.mjs');
  const same = path.join(scratch, 'same.json');
  const other = path.join(scratch, 'other.json');
  await writeFile(same, demoKitManifestBytes(record.manifest));
  await writeFile(other, changed);
  const oversized = path.join(scratch, 'oversized.json');
  await writeFile(oversized, Buffer.alloc(64 * 1024 + 1, 0x20));
  const { stdout } = await promisify(execFile)(process.execPath, [cli, '--lock', lockPath, '--manifest', same]);
  assert.equal(JSON.parse(stdout).ok, true);
  await assert.rejects(promisify(execFile)(process.execPath, [cli, '--lock', lockPath, '--manifest', other]),
    (error) => error.code === 1 && /published demo-kit manifest changed/.test(error.stderr));
  await assert.rejects(promisify(execFile)(process.execPath, [cli, '--lock', lockPath, '--manifest', oversized]),
    (error) => error.code === 1 && /demo-kit manifest exceeds 65536 bytes/.test(error.stderr));
  await assert.rejects(promisify(execFile)(process.execPath, [cli, '--lock', lockPath]),
    (error) => error.code === 1 && /usage:/.test(error.stderr));
});
