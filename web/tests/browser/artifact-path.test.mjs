import assert from 'node:assert/strict';
import { mkdtemp, mkdir, realpath, rm, symlink, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { resolveArtifactFile } from './artifact-path.mjs';

const temporaryRoot = await mkdtemp(path.join(os.tmpdir(), 'blr-browser-path-'));
try {
  const artifact = path.join(temporaryRoot, 'artifact');
  const outside = path.join(temporaryRoot, 'outside');
  await mkdir(artifact);
  await mkdir(outside);
  await writeFile(path.join(artifact, 'index.html'), 'inside');
  await writeFile(path.join(outside, 'secret.txt'), 'outside');
  await symlink(outside, path.join(artifact, 'escaped-directory'));
  await symlink(path.join(outside, 'secret.txt'), path.join(artifact, 'escaped-file'));

  assert.equal(await resolveArtifactFile(artifact, 'index.html'), path.join(await realpath(artifact), 'index.html'));
  assert.equal(await resolveArtifactFile(artifact, '../outside/secret.txt'), null);
  assert.equal(await resolveArtifactFile(artifact, 'escaped-directory/secret.txt'), null);
  assert.equal(await resolveArtifactFile(artifact, 'escaped-file'), null);
  assert.equal(await resolveArtifactFile(artifact, 'missing.txt'), null);
  assert.equal(await resolveArtifactFile(artifact, ''), path.join(await realpath(artifact), 'index.html'));
  process.stdout.write('artifact path containment: 6 assertions passed\n');
} finally {
  await rm(temporaryRoot, { recursive: true, force: true });
}
