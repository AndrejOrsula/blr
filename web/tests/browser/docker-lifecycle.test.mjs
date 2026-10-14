import assert from 'node:assert/strict';
import { boundedSpawnSync, primaryExitCode, runOwnedContainer } from './docker-lifecycle.mjs';

const id = 'a'.repeat(64);
const runId = 'run-fixture';

function fakeDocker({ remove = { status: 0 }, inspect = { status: 0 }, remains = { status: 0, stdout: '' } } = {}) {
  const calls = [];
  const spawn = (command, args, options) => {
    calls.push({ command, args, options });
    if (args[0] === 'run') return { status: null, stdout: '', stderr: '', error: Object.assign(new Error('deadline'), { code: 'ETIMEDOUT' }) };
    if (args[0] === 'inspect' && inspect.status !== undefined && inspect.status !== 0) return inspect;
    if (args[0] === 'inspect') return inspect.stdout === undefined
      ? { ...inspect, stdout: `${id} ${runId}\n` }
      : inspect;
    if (args[0] === 'rm') return remove;
    if (args[0] === 'ps') return remains;
    throw new Error(`unexpected Docker command: ${args[0]}`);
  };
  return { calls, spawn };
}

{
  const docker = fakeDocker({ inspect: { status: null, stdout: '', error: Object.assign(new Error('inspect deadline'), { code: 'ETIMEDOUT' }) } });
  const result = await runOwnedContainer({
    args: ['run'], cidfile: '/private/container.cid', runId, readCid: async () => id, spawn: docker.spawn,
  });
  assert.equal(result.cleanup.inspectSucceeded, false);
  assert.equal(result.cleanup.attempted, true);
  assert.deepEqual(docker.calls.find(({ args }) => args[0] === 'rm').args, ['rm', '-f', id]);
  assert.equal(result.cleanup.absent, true);
}

{
  const docker = fakeDocker();
  const result = await runOwnedContainer({
    args: ['run', '--cidfile', '/private/container.cid'], cidfile: '/private/container.cid', runId,
    readCid: async () => `${id}\n`, spawn: docker.spawn, containerTimeoutMs: 75, commandTimeoutMs: 25,
  });
  assert.equal(primaryExitCode(result.run), 124);
  assert.equal(result.cleanup.attempted, true);
  assert.equal(result.cleanup.cleanupSucceeded, true);
  assert.deepEqual(docker.calls.map(({ args }) => args[0]), ['run', 'inspect', 'rm', 'ps']);
  assert.deepEqual(docker.calls.find(({ args }) => args[0] === 'rm').args, ['rm', '-f', id]);
  assert.ok(docker.calls.every(({ options }) => options.timeout > 0));
}

{
  const docker = fakeDocker({ remove: { status: 1 }, remains: { status: 0, stdout: `${id}\n` } });
  const result = await runOwnedContainer({
    args: ['run'], cidfile: '/private/container.cid', runId, readCid: async () => id, spawn: docker.spawn,
  });
  assert.equal(result.cleanup.attempted, true);
  assert.equal(result.cleanup.exitCode, 1);
  assert.equal(result.cleanup.absent, false);
  assert.equal(result.cleanup.cleanupSucceeded, false);
  assert.deepEqual(docker.calls.find(({ args }) => args[0] === 'rm').args, ['rm', '-f', id]);
}

{
  const docker = fakeDocker({ inspect: { status: 0, stdout: `${id} another-run\n` } });
  const result = await runOwnedContainer({
    args: ['run'], cidfile: '/private/container.cid', runId, readCid: async () => id, spawn: docker.spawn,
  });
  assert.equal(result.cleanup.ownershipVerified, false);
  assert.equal(result.cleanup.attempted, false);
  assert.equal(docker.calls.some(({ args }) => args[0] === 'rm'), false);
}

{
  const docker = fakeDocker();
  const result = await runOwnedContainer({
    args: ['run'], cidfile: '/private/container.cid', runId, readCid: async () => '', spawn: docker.spawn,
    cidfileResolutionTimeoutMs: 5, cidfilePollIntervalMs: 1,
  });
  assert.equal(result.cleanup.cidfileIdValid, false);
  assert.equal(result.cleanup.attempted, false);
  assert.equal(docker.calls.some(({ args }) => args[0] === 'rm'), false);
}

{
  const docker = fakeDocker();
  let reads = 0;
  const result = await runOwnedContainer({
    args: ['run'], cidfile: '/private/container.cid', runId,
    readCid: async () => {
      reads += 1;
      if (reads < 3) throw Object.assign(new Error('cidfile not ready'), { code: 'ENOENT' });
      return `${id}\n`;
    },
    spawn: docker.spawn, cidfileResolutionTimeoutMs: 100, cidfilePollIntervalMs: 1,
  });
  assert.ok(reads >= 3);
  assert.equal(primaryExitCode(result.run), 124);
  assert.equal(result.cleanup.identityResolution, 'resolved');
  assert.deepEqual(docker.calls.map(({ args }) => args[0]), ['run', 'inspect', 'rm', 'ps']);
  assert.deepEqual(docker.calls.find(({ args }) => args[0] === 'rm').args, ['rm', '-f', id]);
  assert.equal(result.cleanup.absenceStatus, 'verified-absent');
  assert.equal(result.cleanup.cleanupSucceeded, true);
}

{
  const docker = fakeDocker();
  let reads = 0;
  const started = Date.now();
  const result = await runOwnedContainer({
    args: ['run'], cidfile: '/private/container.cid', runId,
    readCid: async () => { reads += 1; throw Object.assign(new Error('cidfile absent'), { code: 'ENOENT' }); },
    spawn: docker.spawn, cidfileResolutionTimeoutMs: 15, cidfilePollIntervalMs: 2,
  });
  assert.ok(Date.now() - started < 1000, `CID resolution took ${Date.now() - started} ms`);
  assert.equal(primaryExitCode(result.run), 124);
  assert.equal(result.cleanup.identityResolution, 'unresolved');
  assert.equal(result.cleanup.creationState, 'unknown');
  assert.equal(result.cleanup.absenceStatus, 'unverified');
  assert.equal(result.cleanup.absent, false);
  assert.equal(result.cleanup.cleanupSucceeded, false);
  assert.ok(reads > 1);
  assert.deepEqual(docker.calls.map(({ args }) => args[0]), ['run']);
  assert.equal(result.cleanup.ownershipVerified, false);
  assert.equal(result.cleanup.cidfileError, 'ENOENT: cidfile absent');
}

{
  const started = Date.now();
  const result = boundedSpawnSync(process.execPath, ['-e', 'setInterval(() => {}, 1000)'], { timeout: 100, encoding: 'utf8' });
  assert.equal(result.error?.code, 'ETIMEDOUT');
  assert.ok(Date.now() - started < 5000, `subprocess deadline took ${Date.now() - started} ms`);
}

process.stdout.write('browser Docker lifecycle: 40 assertions passed\n');
