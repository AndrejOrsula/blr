import assert from 'node:assert/strict';
import { test } from 'node:test';

const identity = {
  module: '_blr_browser_probe',
  origin: 'built-in',
  has_file: false,
  function_module: '_blr_browser_probe',
  blender_version: [5, 2, 2],
  python_version: '3.13.7',
  blender_build_hash: 'd13f752e3b9c',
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

test('runPythonScene accepts byte-bounded controls and non-ASCII stderr', async t => {
  const runtime = installRunner(t);
  const { runPythonScene } = await import('../site/blender-runner.js');
  const pending = runPythonScene('pass');
  await settle(() => runtime.frame()?.sent.length === 1, 'Python run was not dispatched');
  const stdout = '\x01'.repeat(64 * 1024);
  const stderr = '界'.repeat(21_845);
  runtime.send({ channel: CHANNEL, runId: runtime.runId(), type: 'result',
    schema: 'blr-python-scene-v1', ok: true, scene: validScene, lease_token: null, missing: [],
    stdout, stderr, traceback: null, identity });
  runtime.send({ channel: CHANNEL, runId: runtime.runId(), type: 'exit', status: 0 });
  const result = await pending;
  assert.equal(result.stdout, stdout);
  assert.equal(result.stderr, stderr);
});

const ORIGIN = 'https://blr.test';
const CHANNEL = 'blr-scene-v1';
const validCommands = '{"schema":"blr-scene-commands-v1","objects":[{"kind":"cube","name":"Cube"}]}';
const validScene = {
  schema: 'blr-scene-v1',
  objects: [{ name: 'Cube', positions: [[0, 0, 0], [1, 0, 0], [0, 1, 0]], triangles: [[0, 1, 2]], color: [1, 1, 1, 1] }],
};

// setImmediate stays real when a test mocks setTimeout, so this wait never depends on mocked time.
async function settle(predicate, message) {
  for (let turn = 0; turn < 1000; turn += 1) {
    if (predicate()) return;
    await new Promise(resolve => setImmediate(resolve));
  }
  throw new Error(message);
}

function installRunner(t, { autoReady = true, isolation = Promise.resolve() } = {}) {
  const previous = new Map(['window', 'document', 'location'].map(key => [key, globalThis[key]]));
  const listeners = new Map();
  const frames = [];
  const appended = [];
  const statuses = [];
  const window = {
    isSecureContext: true,
    crossOriginIsolated: true,
    blrIsolationReady: isolation,
    addEventListener(type, listener) {
      assert.equal(listeners.has(type), false, `one ${type} listener at a time`);
      listeners.set(type, listener);
    },
    removeEventListener(type, listener) {
      if (listeners.get(type) === listener) listeners.delete(type);
    },
  };
  const frame = () => frames.at(-1);
  const runId = () => new URL(frame().src).searchParams.get('run');
  const send = (data, { source = frame().contentWindow, origin = ORIGIN } = {}) => {
    listeners.get('message')?.({ source, origin, data });
  };
  const ready = () => send({ channel: CHANNEL, runId: runId(), type: 'ready' });
  const document = {
    createElement(tag) {
      assert.equal(tag, 'iframe');
      const element = {
        listeners: new Map(),
        attributes: new Map(),
        sent: [],
        removed: false,
        setAttribute(key, value) { this.attributes.set(key, value); },
        addEventListener(type, listener) { this.listeners.set(type, listener); },
        removeEventListener(type, listener) { if (this.listeners.get(type) === listener) this.listeners.delete(type); },
        remove() { this.removed = true; },
        contentWindow: { postMessage(message, targetOrigin) { element.sent.push({ message, targetOrigin }); } },
      };
      frames.push(element);
      return element;
    },
    body: {
      append(element) {
        appended.push(element);
        if (autoReady) setImmediate(ready);
      },
    },
  };
  globalThis.window = window;
  globalThis.document = document;
  globalThis.location = { origin: ORIGIN };
  t.after(() => {
    for (const [key, value] of previous) {
      if (value === undefined) delete globalThis[key];
      else globalThis[key] = value;
    }
  });
  return { listeners, frames, appended, statuses, frame, runId, send, ready };
}

function trackedSignal() {
  const controller = new AbortController();
  const { signal } = controller;
  const active = new Set();
  const add = signal.addEventListener.bind(signal);
  const remove = signal.removeEventListener.bind(signal);
  signal.addEventListener = (type, listener, options) => {
    if (type === 'abort') active.add(listener);
    add(type, listener, options);
  };
  signal.removeEventListener = (type, listener, options) => {
    if (type === 'abort') active.delete(listener);
    remove(type, listener, options);
  };
  return { controller, signal, active };
}

function track(promise) {
  const state = { settled: false };
  promise.then(() => { state.settled = true; }, () => { state.settled = true; });
  return state;
}

function assertCleanedUp(runtime, label) {
  const element = runtime.frame();
  assert.equal(element.removed, true, `${label}: runtime frame removed`);
  assert.equal(element.listeners.has('error'), false, `${label}: frame error listener removed`);
  assert.equal(runtime.listeners.has('message'), false, `${label}: window message listener removed`);
}

const rejected = message => ({ message: `Blender scene runtime: ${message}` });

// Waits a bounded number of event-loop turns for a run that must already have failed, then aborts
// it, so a regression fails at once instead of waiting for a real runtime deadline.
async function rejectsPromptly(promise, controller, expected, label) {
  const state = track(promise);
  try {
    await settle(() => state.settled, `${label}: run did not settle promptly`);
  } finally {
    controller.abort();
  }
  await assert.rejects(promise, expected, label);
}

test('runBlenderScene dispatches validated commands after the ready handshake and resolves the verified scene', async t => {
  const runtime = installRunner(t);
  const { runBlenderScene } = await import('../site/blender-runner.js');
  const { signal, active } = trackedSignal();
  const pending = runBlenderScene(validCommands, { signal, onStatus: status => runtime.statuses.push(status) });
  await settle(() => runtime.frame()?.sent.length === 1, 'commands were not dispatched');

  const element = runtime.frame();
  assert.equal(runtime.frames.length, 1);
  assert.deepEqual(runtime.appended, [element]);
  assert.equal(element.hidden, true);
  assert.equal(element.attributes.get('aria-hidden'), 'true');
  const frameUrl = new URL(element.src);
  assert.match(frameUrl.pathname, /\/site\/runtime-frame\.html$/);
  assert.deepEqual([...frameUrl.searchParams.keys()], ['run']);
  assert.match(runtime.runId(), /^[0-9a-f]{64}$/);
  assert.deepEqual(element.sent, [{
    message: { channel: CHANNEL, runId: runtime.runId(), type: 'run', language: 'rust', commandText: validCommands },
    targetOrigin: ORIGIN,
  }]);

  runtime.send({ channel: CHANNEL, runId: runtime.runId(), type: 'result', scene: validScene, identity });
  runtime.send({ channel: CHANNEL, runId: runtime.runId(), type: 'exit', status: 0 });
  assert.deepEqual(await pending, { scene: validScene, identity });
  assert.deepEqual(runtime.statuses, ['Preparing browser isolation', 'Starting isolated Blender runtime', 'Blender runtime ready']);
  assertCleanedUp(runtime, 'success');
  assert.equal(active.size, 0, 'abort listeners removed');
});

test('runBlenderScene rejects malformed commands with the shared validator before creating a runtime frame', async t => {
  const runtime = installRunner(t);
  const { runBlenderScene } = await import('../site/blender-runner.js');
  const cases = [
    ['unknown kind', '{"schema":"blr-scene-commands-v1","objects":[{"kind":"monkey","name":"A"}]}', 'invalid primitive command'],
    ['torus radius order', '{"schema":"blr-scene-commands-v1","objects":[{"kind":"torus","name":"T","minor_radius":2}]}',
      'torus minor radius must be smaller than major radius'],
    ['dimension bound', '{"schema":"blr-scene-commands-v1","objects":[{"kind":"uv_sphere","name":"S","radius":1000.5}]}',
      'invalid radius dimension'],
    ['command bytes', ' '.repeat(256 * 1024 + 1), 'scene commands exceed the 256 KiB limit'],
    ['missing text', undefined, 'scene command text is missing'],
  ];
  for (const [label, commands, message] of cases) {
    const controller = new AbortController();
    await rejectsPromptly(runBlenderScene(commands, { signal: controller.signal }), controller, { message }, label);
  }
  assert.equal(runtime.frames.length, 0, 'no runtime frame was created');
  assert.equal(runtime.listeners.size, 0, 'no window listener was installed');
});

test('runBlenderScene ignores messages from other sources, origins, channels and runs', async t => {
  const runtime = installRunner(t, { autoReady: false });
  const { runBlenderScene } = await import('../site/blender-runner.js');
  const pending = runBlenderScene(validCommands);
  await settle(() => runtime.appended.length === 1, 'runtime frame was not appended');
  const foreign = () => [
    [{ channel: CHANNEL, runId: runtime.runId(), type: 'ready' }, { source: {} }],
    [{ channel: CHANNEL, runId: runtime.runId(), type: 'ready' }, { origin: 'https://evil.test' }],
    [{ channel: 'blr-demo', runId: runtime.runId(), type: 'ready' }, {}],
    [{ channel: CHANNEL, runId: 'other-run', type: 'result', scene: validScene, identity }, {}],
    [{ channel: CHANNEL, runId: runtime.runId(), type: 7 }, {}],
    [null, {}],
  ];
  for (const [data, source] of foreign()) runtime.send(data, source);
  assert.equal(runtime.frame().sent.length, 0, 'ignored messages did not complete the handshake');

  runtime.ready();
  assert.equal(runtime.frame().sent.length, 1);
  for (const [data, source] of foreign()) runtime.send(data, source);
  runtime.send({ channel: CHANNEL, runId: runtime.runId(), type: 'result', scene: validScene, identity });
  runtime.send({ channel: CHANNEL, runId: runtime.runId(), type: 'exit', status: 0 });
  assert.deepEqual(await pending, { scene: validScene, identity });
  assert.equal(runtime.frame().sent.length, 1);
  assertCleanedUp(runtime, 'ignored messages');
});

test('runBlenderScene fails closed on protocol violations from its own runtime frame', async t => {
  const runtime = installRunner(t, { autoReady: false });
  const { runBlenderScene } = await import('../site/blender-runner.js');
  const message = (type, values = {}) => ({ channel: CHANNEL, runId: runtime.runId(), type, ...values });
  const result = (values = {}) => message('result', { scene: validScene, identity, ...values });
  const cases = [
    ['data before ready', [() => message('status', { status: 'early' })], 'runtime sent data before the ready handshake'],
    ['error before ready', [() => message('error', { message: 'runtime isolation failed' })], 'runtime isolation failed'],
    ['duplicate ready', [() => message('ready'), () => message('ready')], 'runtime sent duplicate ready messages'],
    ['second result', [() => message('ready'), () => result(), () => result()], 'runtime sent more than one scene result'],
    ['invalid exit', [() => message('ready'), () => message('exit', { status: 'zero' })], 'runtime sent an invalid exit status'],
    ['nonzero exit', [() => message('ready'), () => result(), () => message('exit', { status: 3 })], 'Blender exited with status 3'],
    ['inventory not proven', [() => message('ready'), () => result({ identity: { ...identity, inventory_unchanged: false } })],
      'Blender did not prove scene inventory preservation'],
    ['malformed geometry', [() => message('ready'),
      () => result({ scene: { ...validScene, objects: [{ ...validScene.objects[0], triangles: [[0, 1, 3]] }] } })],
    'Blender returned an invalid triangle index'],
    ['runtime error', [() => message('ready'), () => message('error', { message: 'invalid primitive command' })], 'invalid primitive command'],
  ];
  for (const [label, sequence, expected] of cases) {
    const controller = new AbortController();
    const pending = runBlenderScene(validCommands, { signal: controller.signal });
    await settle(() => runtime.appended.length === runtime.frames.length && runtime.frames.length > 0
      && runtime.listeners.has('message'), `${label}: runtime frame was not appended`);
    for (const next of sequence) runtime.send(next());
    await rejectsPromptly(pending, controller, rejected(expected), label);
    assertCleanedUp(runtime, label);
  }
});

test('runBlenderScene abort before dispatch, during isolation and during a run cleans up', async t => {
  let releaseIsolation;
  const runtime = installRunner(t, { isolation: new Promise(resolve => { releaseIsolation = resolve; }) });
  const { runBlenderScene } = await import('../site/blender-runner.js');

  const preAborted = trackedSignal();
  preAborted.controller.abort();
  await assert.rejects(runBlenderScene(validCommands, { signal: preAborted.signal }), { name: 'AbortError' });
  assert.equal(preAborted.active.size, 0);

  const isolating = trackedSignal();
  const waiting = runBlenderScene(validCommands, { signal: isolating.signal });
  await settle(() => isolating.active.size === 1, 'isolation wait did not observe the signal');
  isolating.controller.abort();
  await assert.rejects(waiting, { name: 'AbortError' });
  assert.equal(isolating.active.size, 0, 'isolation wait removed its abort listener');
  assert.equal(runtime.frames.length, 0, 'aborted isolation created no runtime frame');

  // The status callback runs before the isolation wait registers its listener, so its abort
  // dispatches no event the wait could observe; the still-pending isolation must not hide it.
  const fromStatus = trackedSignal();
  const statusAbort = runBlenderScene(validCommands, {
    signal: fromStatus.signal,
    onStatus: () => fromStatus.controller.abort(),
  });
  const statusState = track(statusAbort);
  await settle(() => statusState.settled, 'abort raised by onStatus did not settle the run');
  await assert.rejects(statusAbort, { name: 'AbortError' });
  assert.equal(fromStatus.active.size, 0, 'status abort left an abort listener');
  assert.equal(runtime.frames.length, 0, 'status abort created no runtime frame');

  releaseIsolation();
  const running = trackedSignal();
  const progress = [];
  const pending = runBlenderScene(validCommands, { signal: running.signal, onProgress: record => progress.push(record) });
  await settle(() => runtime.frame()?.sent.length === 1, 'commands were not dispatched');
  const started = { phase: 'execute', asset: 'scene', state: 'start', loadedBytes: null, totalBytes: null, source: 'work', error: null };
  runtime.send({ channel: CHANNEL, runId: runtime.runId(), type: 'progress', progress: started });
  running.controller.abort();
  await assert.rejects(pending, { name: 'AbortError', message: 'Blender scene run canceled' });
  assert.deepEqual(progress, [started, { ...started, state: 'cancelled', error: null }]);
  assertCleanedUp(runtime, 'abort');
  assert.equal(running.active.size, 0, 'run removed its abort listener');
  runtime.send({ channel: CHANNEL, runId: runtime.runId(), type: 'result', scene: validScene, identity });
  assert.equal(progress.length, 2, 'late messages after abort are not observed');
});

test('runBlenderScene times out the ready handshake and the run, then cleans up', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const runtime = installRunner(t, { autoReady: false });
  const { runBlenderScene } = await import('../site/blender-runner.js');

  const handshake = runBlenderScene(validCommands);
  const handshakeState = track(handshake);
  await settle(() => runtime.appended.length === 1, 'runtime frame was not appended');
  t.mock.timers.tick(29_999);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(handshakeState.settled, false, 'handshake is still pending before 30 seconds');
  t.mock.timers.tick(1);
  await settle(() => handshakeState.settled, 'handshake did not time out at 30 seconds');
  await assert.rejects(handshake, rejected('runtime ready handshake timed out'));
  assertCleanedUp(runtime, 'handshake timeout');

  const run = runBlenderScene(validCommands);
  const runState = track(run);
  await settle(() => runtime.appended.length === 2, 'second runtime frame was not appended');
  runtime.ready();
  assert.equal(runtime.frame().sent.length, 1);
  t.mock.timers.tick(30_000);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(runState.settled, false, 'ready replaced the handshake deadline with the run deadline');
  t.mock.timers.tick(149_999);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(runState.settled, false, 'run is still pending before 180 seconds');
  t.mock.timers.tick(1);
  await settle(() => runState.settled, 'run did not time out at 180 seconds');
  await assert.rejects(run, rejected('Blender run exceeded 180 seconds'));
  assertCleanedUp(runtime, 'run timeout');
});
