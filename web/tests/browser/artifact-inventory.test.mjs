import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtemp, mkdir, readFile, rm, symlink, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { assertArtifactEvidenceDisjoint, assertServedArtifactBytes, loadArtifactInventory } from './artifact-inventory.mjs';

const temporaryRoot = await mkdtemp(path.join(os.tmpdir(), 'blr-browser-inventory-'));
const artifact = path.join(temporaryRoot, 'artifact');
const bytes = Buffer.from('accepted artifact bytes\n');
const sha256 = createHash('sha256').update(bytes).digest('hex');

async function writeManifest(files) {
  await writeFile(path.join(artifact, 'artifact-manifest.json'), JSON.stringify({ schema: 'blr-web-artifact-v1', files }));
}

try {
  await mkdir(artifact);
  await writeFile(path.join(artifact, 'index.html'), bytes);
  await writeManifest([{ path: 'index.html', size: bytes.length, sha256 }]);

  await assert.rejects(assertArtifactEvidenceDisjoint(artifact, path.join(artifact, 'evidence', 'future')),
    /evidence path overlaps/);
  await assert.rejects(assertArtifactEvidenceDisjoint(artifact, temporaryRoot), /evidence path overlaps/);
  const artifactAlias = path.join(temporaryRoot, 'artifact-alias');
  await symlink(artifact, artifactAlias, 'dir');
  await assert.rejects(assertArtifactEvidenceDisjoint(artifact, path.join(artifactAlias, 'nested')),
    /evidence path overlaps/);
  assert.deepEqual((await loadArtifactInventory(artifact)).files.map((entry) => entry.path), ['index.html']);

  const inventory = await loadArtifactInventory(artifact);
  assert.deepEqual(assertServedArtifactBytes(inventory, 'index.html', bytes), { size: bytes.length, sha256 });
  assert.throws(() => assertServedArtifactBytes(inventory, 'index.html', Buffer.from('different bytes')), /do not match inventory/);

  await writeFile(path.join(artifact, 'index.html'), 'tampered artifact bytes\n');
  await assert.rejects(loadArtifactInventory(artifact), /artifact file pin mismatch: index\.html/);
  await writeFile(path.join(artifact, 'index.html'), bytes);

  await writeFile(path.join(artifact, 'unlisted.txt'), 'extra');
  await assert.rejects(loadArtifactInventory(artifact), /artifact inventory mismatch; extra=unlisted\.txt/);
  await rm(path.join(artifact, 'unlisted.txt'));

  await writeManifest([
    { path: 'index.html', size: bytes.length, sha256 },
    { path: 'index.html', size: bytes.length, sha256 },
  ]);
  await assert.rejects(loadArtifactInventory(artifact), /duplicate path: index\.html/);

  for (const alias of ['./index.html', 'folder//file', 'folder/../index.html', '../index.html', '/index.html', 'folder\\index.html', 'encoded%2fpath', 'query?path', 'fragment#path']) {
    await writeManifest([{ path: alias, size: bytes.length, sha256 }]);
    await assert.rejects(loadArtifactInventory(artifact), /invalid artifact path|unsafe artifact path/);
  }

  await writeManifest([{ path: 'index.html', size: bytes.length, sha256 }]);
  const expectedManifestSha256 = createHash('sha256').update(await readFile(path.join(artifact, 'artifact-manifest.json'))).digest('hex');
  await assert.rejects(loadArtifactInventory(artifact, { verifyFiles: false, expectedManifestSha256: '0'.repeat(64) }), /changed after runner preflight/);
  assert.equal((await loadArtifactInventory(artifact, { verifyFiles: false, expectedManifestSha256 })).manifestSha256, expectedManifestSha256);

  process.stdout.write('browser artifact inventory: 20 assertions passed\n');
} finally {
  await rm(temporaryRoot, { recursive: true, force: true });
}
