import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { access, chmod, mkdir, mkdtemp, readFile, readdir, rm, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const harness = path.dirname(fileURLToPath(import.meta.url));
const runner = path.join(harness, 'run.mjs');
const temporaryRoot = await mkdtemp(path.join(os.tmpdir(), 'blr-browser-preflight-'));
const artifact = path.join(temporaryRoot, 'artifact');
const source = path.join(temporaryRoot, 'source');
const modules = path.join(temporaryRoot, 'node_modules');
const fakeBin = path.join(temporaryRoot, 'bin');
const evidence = path.join(temporaryRoot, 'evidence');
const dockerMarker = path.join(temporaryRoot, 'docker-was-launched');

try {
  await Promise.all([mkdir(artifact), mkdir(source), mkdir(path.join(modules, 'playwright'), { recursive: true }), mkdir(fakeBin)]);
  const body = Buffer.from('actual bytes');
  await writeFile(path.join(artifact, 'index.html'), body);
  await writeFile(path.join(artifact, 'artifact-manifest.json'), JSON.stringify({
    schema: 'blr-web-artifact-v1',
    files: [{ path: 'index.html', size: body.length, sha256: createHash('sha256').update('different bytes').digest('hex') }],
  }));
  await writeFile(path.join(modules, 'playwright', 'index.mjs'), '');
  const fakeDocker = path.join(fakeBin, 'docker');
  await writeFile(fakeDocker, '#!/bin/sh\nprintf launched > "$DOCKER_MARKER"\nexit 0\n');
  await chmod(fakeDocker, 0o755);

  const result = spawnSync(process.execPath, [runner,
    '--artifact', artifact,
    '--source', source,
    '--node-modules', modules,
    '--evidence', evidence,
  ], {
    encoding: 'utf8',
    timeout: 5000,
    env: { ...process.env, PATH: `${fakeBin}${path.delimiter}${process.env.PATH}`, DOCKER_MARKER: dockerMarker },
  });
  assert.equal(result.status, 1);
  assert.match(result.stderr, /artifact file pin mismatch: index\.html/);
  await assert.rejects(access(dockerMarker));
  await assert.rejects(access(evidence));

  const validManifest = JSON.stringify({
    schema: 'blr-web-artifact-v1',
    files: [{ path: 'index.html', size: body.length, sha256: createHash('sha256').update(body).digest('hex') }],
  });
  await writeFile(path.join(artifact, 'artifact-manifest.json'), validManifest);
  const beforeNames = (await readdir(artifact)).sort();
  const resultWithOverlap = spawnSync(process.execPath, [runner,
    '--artifact', artifact,
    '--source', source,
    '--node-modules', modules,
    '--evidence', path.join(artifact, 'evidence'),
  ], {
    encoding: 'utf8',
    timeout: 5000,
    env: { ...process.env, PATH: `${fakeBin}${path.delimiter}${process.env.PATH}`, DOCKER_MARKER: dockerMarker },
  });
  assert.equal(resultWithOverlap.status, 1);
  assert.match(resultWithOverlap.stderr, /evidence path overlaps the artifact tree/);
  assert.deepEqual((await readdir(artifact)).sort(), beforeNames);
  assert.deepEqual(await readFile(path.join(artifact, 'index.html')), body);
  assert.equal(await readFile(path.join(artifact, 'artifact-manifest.json'), 'utf8'), validManifest);
  await assert.rejects(access(dockerMarker));

  // The evidence directory is private to the invoking user, and the container runs as that user.
  const launch = path.join(temporaryRoot, 'docker-launch.txt');
  await writeFile(fakeDocker, `#!/bin/sh
if [ "$1" = run ]; then
  user=; evidence=; previous=
  for argument in "$@"; do
    case "$previous" in --cidfile) printf '%064d' 0 > "$argument" ;; -v) case "$argument" in *:/evidence:rw) evidence=\${argument%:/evidence:rw} ;; esac ;; esac
    case "$argument" in --user=*) user=\${argument#--user=} ;; esac
    previous=$argument
  done
  printf '%s %s\\n' "$user" "$(stat -c %a "$evidence")" > "$DOCKER_LAUNCH"
fi
exit 0
`);
  const launched = spawnSync(process.execPath, [runner,
    '--artifact', artifact,
    '--source', source,
    '--node-modules', modules,
    '--evidence', evidence,
  ], {
    encoding: 'utf8',
    timeout: 20000,
    env: { ...process.env, PATH: `${fakeBin}${path.delimiter}${process.env.PATH}`, DOCKER_LAUNCH: launch },
  });
  assert.equal(launched.error, undefined);
  assert.equal(await readFile(launch, 'utf8'), `${process.getuid()}:${process.getgid()} 700\n`);
  process.stdout.write('browser runner preflight ordering: 12 assertions passed\n');
} finally {
  await rm(temporaryRoot, { recursive: true, force: true });
}
