import assert from 'node:assert/strict';
import { test } from 'node:test';

const identity = {
  module: '_blr_browser_probe',
  origin: 'built-in',
  has_file: false,
  function_module: '_blr_browser_probe',
  blender_version: [5, 2, 0],
  python_version: '3.13.7',
  blender_build_hash: 'fbe6228777e7',
  inventory_unchanged: true,
};

async function waitFor(predicate) {
  const deadline = Date.now() + 1000;
  while (!predicate()) {
    if (Date.now() > deadline) throw new Error('timed out waiting for fake runtime');
    await new Promise(resolve => setTimeout(resolve, 5));
  }
}

test('runPythonScene sends bounded Python source, forwards advisory progress, and preserves traceback', async t => {
  const previous = new Map(['window', 'document', 'location'].map(key => [key, globalThis[key]]));
  const listeners = new Map();
  let frame;
  const window = {
    isSecureContext: true,
    crossOriginIsolated: true,
    blrIsolationReady: Promise.resolve(),
    addEventListener(type, listener) { listeners.set(type, listener); },
    removeEventListener(type) { listeners.delete(type); },
    send(data) { listeners.get('message')?.({ source: frame.contentWindow, origin: location.origin, data }); },
  };
  const document = {
    createElement(tag) {
      assert.equal(tag, 'iframe');
      frame = {
        listeners: new Map(),
        sent: [],
        setAttribute() {},
        addEventListener(type, listener) { this.listeners.set(type, listener); },
        removeEventListener(type) { this.listeners.delete(type); },
        remove() { this.removed = true; },
        contentWindow: {
          postMessage(message) { frame.sent.push(message); },
        },
      };
      return frame;
    },
    body: {
      append(element) {
        assert.equal(element, frame);
        setTimeout(() => window.send({
          channel: 'blr-scene-v1',
          runId: new URL(frame.src).searchParams.get('run'),
          type: 'ready',
        }), 0);
      },
    },
  };
  globalThis.window = window;
  globalThis.document = document;
  globalThis.location = { origin: 'https://blr.test' };
  t.after(() => {
    for (const [key, value] of previous) {
      if (value === undefined) delete globalThis[key];
      else globalThis[key] = value;
    }
  });

  const { runPythonScene } = await import('../site/blender-runner.js');
  const progress = [];
  const pending = runPythonScene("raise ValueError('bad')", {
    onProgress(record) { progress.push(record); throw new Error('advisory callback failure'); },
  });
  await waitFor(() => frame?.sent.length === 1);
  assert.equal(frame.sent.length, 1);
  assert.equal(frame.sent[0].language, 'python');
  assert.equal(frame.sent[0].source, "raise ValueError('bad')");
  const runId = frame.sent[0].runId;
  window.send({
    channel: 'blr-scene-v1', runId, type: 'progress',
    progress: { phase: 'execute', asset: 'python', state: 'start', loadedBytes: null, totalBytes: null, source: 'work', error: null },
  });
  const pythonRecord = {
    schema: 'blr-python-scene-v1',
    ok: false,
    scene: null,
    lease_token: null,
    missing: [],
    stdout: 'before failure',
    stderr: '',
    traceback: 'Traceback (most recent call last):\nValueError: bad',
    identity,
  };
  window.send({ channel: 'blr-scene-v1', runId, type: 'result', ...pythonRecord });
  window.send({ channel: 'blr-scene-v1', runId, type: 'exit', status: 0 });
  const result = await pending;
  assert.equal(result.python, true);
  assert.equal(result.ok, false);
  assert.equal(result.scene, null);
  assert.equal(result.stdout, 'before failure');
  assert.match(result.traceback, /ValueError/);
  assert.equal(progress.length, 1);
  assert.equal(frame.removed, true);
});

test('runPythonScene rejects source above the UTF-8 byte bound', async () => {
  const { runPythonScene } = await import('../site/blender-runner.js');
  await assert.rejects(runPythonScene('x'.repeat(256 * 1024 + 1)), /exceeds 256 KiB/);
});
