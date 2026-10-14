import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { waitForChild } from './child-deadline.mjs';

const child = spawn(process.execPath, [
  '-e', "process.on('SIGTERM', () => {}); setInterval(() => {}, 1000);",
], { detached: true, stdio: 'ignore' });
const started = Date.now();
const result = await waitForChild(child, { timeoutMs: 100, terminationGraceMs: 100, killGraceMs: 1000 });
const elapsed = Date.now() - started;

assert.equal(result.timedOut, true);
assert.equal(result.exited, true);
assert.equal(result.killed, true);
assert.equal(result.signal, 'SIGKILL');
assert.ok(elapsed < 5000, `bounded child cleanup took ${elapsed} ms`);
process.stdout.write(`browser child deadline: 5 assertions passed; ${elapsed} ms\n`);
