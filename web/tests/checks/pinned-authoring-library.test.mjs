import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { constants as fsConstants } from 'node:fs';
import { mkdir, mkdtemp, open, rm, symlink, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

import { readPinnedAuthoringLibrary } from '../../build/lib.mjs';

const webRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
// Rejecting a FIFO needs one open(2) and one fstat(2); a blocked open never returns on its own.
const PROMPT_MS = 2000;
const library = Buffer.from('!<arch>\nfixture rlib bytes\n');
const pin = { size: library.length, sha256: createHash('sha256').update(library).digest('hex') };

async function fixtureRoot(t) {
  const root = await mkdtemp(path.join(os.tmpdir(), 'blr-rlib-fifo-fixture-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  return root;
}

function mkfifo(file) {
  execFileSync('mkfifo', ['-m', '600', file]);
}

// A writer releases a reader blocked in open(2), so a regression fails the test instead of
// leaving a libuv worker blocked; ENXIO means no reader holds the FIFO open.
async function releaseBlockedReader(fifo) {
  try {
    const writer = await open(fifo, fsConstants.O_WRONLY | fsConstants.O_NONBLOCK);
    await writer.close();
  } catch (error) {
    if (error.code !== 'ENXIO') throw error;
  }
}

test('pinned authoring library read rejects a FIFO promptly and still reads a regular file', { timeout: 10_000 }, async (t) => {
  const root = await fixtureRoot(t);
  const fifo = path.join(root, 'libblr.rlib');
  mkfifo(fifo);
  let timer;
  const outcome = await Promise.race([
    readPinnedAuthoringLibrary(fifo, pin, 'fixture/fifo').then(() => ({ resolved: true }), (error) => ({ error })),
    new Promise((resolve) => { timer = setTimeout(() => resolve({ blocked: true }), PROMPT_MS); }),
  ]);
  clearTimeout(timer);
  if (outcome.blocked) await releaseBlockedReader(fifo);
  assert.equal(outcome.blocked, undefined, `readPinnedAuthoringLibrary blocked on a FIFO for ${PROMPT_MS} ms`);
  assert.match(outcome.error?.message ?? '', /not a regular file: fixture\/fifo/);

  const file = path.join(root, 'regular.rlib');
  await writeFile(file, library);
  assert.deepEqual(await readPinnedAuthoringLibrary(file, pin, 'fixture/regular'), { bytes: library, ...pin });
  const link = path.join(root, 'link.rlib');
  await symlink(file, link);
  await assert.rejects(readPinnedAuthoringLibrary(link, pin, 'fixture/link'), /not a regular file: fixture\/link/);
});

test('verify-lock rejects a FIFO at the pinned authoring library path promptly', { timeout: 15_000 }, async (t) => {
  const root = await fixtureRoot(t);
  const roots = Object.fromEntries(['site', 'guest', 'protocol', 'notices'].map((kind) => [kind, path.join(root, kind)]));
  await Promise.all(Object.values(roots).map((directory) => mkdir(directory)));
  mkfifo(path.join(roots.guest, 'libblr.rlib'));
  const lockPath = path.join(root, 'assets.lock.json');
  await writeFile(lockPath, `${JSON.stringify({
    schema: 'blr-web-assets-v1',
    files: [{ source: 'guest:libblr.rlib', target: 'libblr.rlib', publicAuthoringLibrary: true, ...pin }],
    downloads: [],
  })}\n`);
  const result = spawnSync(process.execPath, [path.join(webRoot, 'build/verify-lock.mjs'), '--lock', lockPath,
    '--site-root', roots.site, '--guest-root', roots.guest, '--protocol-root', roots.protocol, '--notices-root', roots.notices],
  { encoding: 'utf8', timeout: 5 * PROMPT_MS, killSignal: 'SIGKILL' });
  assert.equal(result.error?.code, undefined, `verify-lock did not finish within ${5 * PROMPT_MS} ms`);
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stderr, /not a regular file: guest:libblr\.rlib/);
});
