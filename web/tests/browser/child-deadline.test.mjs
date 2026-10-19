import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { waitForChild } from './child-deadline.mjs';

function killOwnedChild(child) {
  if (!Number.isInteger(child.pid)) return;
  try {
    process.kill(-child.pid, 'SIGKILL');
  } catch (error) {
    if (error.code !== 'ESRCH') child.kill('SIGKILL');
  }
}

function waitForExit(child, timeoutMs) {
  if (child.exitCode !== null || child.signalCode !== null || !Number.isInteger(child.pid)) {
    return Promise.resolve();
  }
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      child.removeListener('exit', onExit);
      reject(new Error(`child did not exit after cleanup within ${timeoutMs} ms`));
    }, timeoutMs);
    const onExit = () => {
      clearTimeout(timer);
      resolve();
    };
    child.once('exit', onExit);
  });
}

function waitForReady(child, timeoutMs) {
  return new Promise((resolve, reject) => {
    const cleanup = () => {
      clearTimeout(timer);
      child.removeListener('message', onMessage);
      child.removeListener('error', onError);
      child.removeListener('exit', onExit);
    };
    const finish = (error) => {
      cleanup();
      if (error) reject(error);
      else resolve();
    };
    const onMessage = (message) => {
      if (message === 'ready') finish();
    };
    const onError = (error) => finish(error);
    const onExit = (code, signal) => finish(new Error(`child exited before readiness (${code ?? signal})`));
    const timer = setTimeout(() => finish(new Error(`child did not become ready within ${timeoutMs} ms`)), timeoutMs);
    child.on('message', onMessage);
    child.once('error', onError);
    child.once('exit', onExit);
  });
}

const child = spawn(process.execPath, [
  '-e', "setTimeout(() => { process.on('SIGTERM', () => {}); process.send('ready'); setInterval(() => {}, 1000); }, 200);",
], { detached: true, stdio: ['ignore', 'ignore', 'ignore', 'ipc'] });
async function runOwnedChild(ownedChild, operation, readinessTimeoutMs = 5000) {
  let failure;
  let failed = false;
  try {
    await waitForReady(ownedChild, readinessTimeoutMs);
    await operation();
  } catch (error) {
    failure = error;
    failed = true;
  } finally {
    if (ownedChild.exitCode === null && ownedChild.signalCode === null) {
      try {
        killOwnedChild(ownedChild);
        await waitForExit(ownedChild, 1000);
      } catch (cleanupError) {
        failure = failed
          ? new AggregateError([failure, cleanupError], 'child deadline test and child cleanup both failed')
          : cleanupError;
        failed = true;
      }
    }
  }
  if (failed) throw failure;
}

await runOwnedChild(child, async () => {
  const started = Date.now();
  const result = await waitForChild(child, { timeoutMs: 100, terminationGraceMs: 100, killGraceMs: 1000 });
  const elapsed = Date.now() - started;

  assert.equal(result.timedOut, true);
  assert.equal(result.exited, true);
  assert.equal(result.killed, true);
  assert.equal(result.signal, 'SIGKILL');
  assert.ok(elapsed < 5000, `bounded child cleanup took ${elapsed} ms`);
  process.stdout.write(`browser child deadline: 5 assertions passed; ${elapsed} ms\n`);
});

const readinessFailure = spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000);'], {
  detached: true,
  stdio: ['ignore', 'ignore', 'ignore', 'ipc'],
});
await assert.rejects(runOwnedChild(readinessFailure, async () => {}, 50), /did not become ready/);
assert.equal(readinessFailure.signalCode, 'SIGKILL');

const assertionFailure = spawn(process.execPath, [
  '-e', "setTimeout(() => { process.send('ready'); setInterval(() => {}, 1000); }, 100);",
], { detached: true, stdio: ['ignore', 'ignore', 'ignore', 'ipc'] });
await assert.rejects(runOwnedChild(assertionFailure, async () => {
  assert.fail('forced assertion failure probe');
}), /forced assertion failure probe/);
assert.equal(assertionFailure.signalCode, 'SIGKILL');
process.stdout.write('browser child deadline: readiness and assertion failure cleanup passed\n');
