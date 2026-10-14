import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { spawn } from 'node:child_process';
import { createServer } from 'node:net';
import { mkdtemp, mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { waitForChild } from './child-deadline.mjs';

const harness = path.dirname(fileURLToPath(import.meta.url));
const temporaryRoot = await mkdtemp(path.join(os.tmpdir(), 'blr-browser-server-'));
const artifact = path.join(temporaryRoot, 'artifact');
const page = Buffer.from('pinned response bytes\n');
const pageSha256 = createHash('sha256').update(page).digest('hex');
const manifestBytes = Buffer.from(JSON.stringify({ schema: 'blr-web-artifact-v1', files: [{ path: 'index.html', size: page.length, sha256: pageSha256 }] }));
const manifestSha256 = createHash('sha256').update(manifestBytes).digest('hex');
const requestLog = path.join(temporaryRoot, 'requests.jsonl');

async function unusedPort() {
  const probe = createServer();
  await new Promise((resolve, reject) => probe.once('error', reject).listen(0, '127.0.0.1', resolve));
  const { port } = probe.address();
  await new Promise((resolve, reject) => probe.close((error) => error ? reject(error) : resolve()));
  return port;
}

async function readLogUntil(count) {
  const deadline = Date.now() + 2000;
  while (Date.now() < deadline) {
    try {
      const lines = (await readFile(requestLog, 'utf8')).trim().split('\n').filter(Boolean);
      if (lines.length >= count) return lines.map((line) => JSON.parse(line));
    } catch {}
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
  throw new Error(`server request log did not reach ${count} records`);
}

try {
  await mkdir(artifact);
  await writeFile(path.join(artifact, 'index.html'), page);
  await writeFile(path.join(artifact, 'artifact-manifest.json'), manifestBytes);
  const port = await unusedPort();
  const server = spawn(process.execPath, [path.join(harness, 'server.mjs')], {
    detached: true,
    stdio: 'inherit',
    env: {
      ...process.env,
      ARTIFACT_ROOT: artifact,
      ARTIFACT_SERVER_PORT: String(port),
      ARTIFACT_MANIFEST_SHA256: manifestSha256,
      SERVER_REQUEST_LOG: requestLog,
    },
  });
  try {
    const url = `http://127.0.0.1:${port}/blr/index.html`;
    const readyDeadline = Date.now() + 2000;
    let response;
    while (Date.now() < readyDeadline) {
      try { response = await fetch(url); break; }
      catch { await new Promise((resolve) => setTimeout(resolve, 20)); }
    }
    assert.equal(response?.status, 200);
    assert.deepEqual(Buffer.from(await response.arrayBuffer()), page);

    await writeFile(path.join(artifact, 'index.html'), 'changed after preflight');
    response = await fetch(url);
    assert.equal(response.status, 500);
    assert.equal(await response.text(), 'artifact integrity failure');

    await writeFile(path.join(artifact, 'index.html'), page);
    response = await fetch(url);
    assert.equal(response.status, 200);
    assert.deepEqual(Buffer.from(await response.arrayBuffer()), page);

    const records = await readLogUntil(3);
    assert.deepEqual(records.map((record) => record.inventoryMatch), [true, false, true]);
    assert.deepEqual(records.map((record) => record.sha256), [pageSha256, createHash('sha256').update('changed after preflight').digest('hex'), pageSha256]);
    assert.equal(records.every((record) => record.complete), true);
    process.stdout.write('browser served-byte integrity: 9 assertions passed\n');
  } finally {
    const stopped = await waitForChild(server, { timeoutMs: 1000, terminationGraceMs: 1000, killGraceMs: 1000 });
    assert.equal(stopped.exited, true, 'fixture server process group must exit');
  }
} finally {
  await rm(temporaryRoot, { recursive: true, force: true });
}
