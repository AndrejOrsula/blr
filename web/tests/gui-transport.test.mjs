import assert from 'node:assert/strict';
import { test } from 'node:test';
import vm from 'node:vm';

const identity = {
  module: '_blr_browser_probe',
  origin: 'built-in',
  has_file: false,
  function_module: '_blr_browser_probe',
  blender_version: [5, 2, 2],
  blender_build_hash: 'd13f752e3b9c',
  gpu_backend: 'WEBGPU',
};

class MemoryFS {
  files = new Map();
  onRequest = null;
  foreignReads = false;

  writeFile(path, value) {
    this.files.set(path, typeof value === 'string' ? new TextEncoder().encode(value) : new Uint8Array(value));
  }

  rename(from, to) {
    const value = this.files.get(from);
    if (!value) throw new Error(`ENOENT: ${from}`);
    this.files.delete(from);
    this.files.set(to, value);
    const match = /^\/blr_gui\/requests\/(\d+)\.json$/.exec(to);
    if (match && this.onRequest) this.onRequest(JSON.parse(new TextDecoder().decode(value)), Number(match[1]));
  }

  analyzePath(path) { return { exists: this.files.has(path) }; }
  stat(path) {
    const value = this.files.get(path);
    if (!value) throw new Error(`ENOENT: ${path}`);
    return { size: value.byteLength };
  }
  readFile(path) {
    const value = this.files.get(path);
    if (!value) throw new Error(`ENOENT: ${path}`);
    const bytes = new Uint8Array(value);
    return this.foreignReads ? vm.runInNewContext('new Uint8Array(value)', { value: bytes }) : bytes;
  }
  unlink(path) {
    if (!this.files.delete(path)) throw new Error(`ENOENT: ${path}`);
  }
}

class FakeElement {
  listeners = new Map();
  style = {};
  attributes = new Map();
  removed = false;
  setAttribute(key, value) { this.attributes.set(key, value); }
  addEventListener(type, callback) { this.listeners.set(type, callback); }
  removeEventListener(type) { this.listeners.delete(type); }
  remove() { this.removed = true; }
}

function installBrowser(t) {
  const previous = new Map(['window', 'document', 'location'].map(key => [key, globalThis[key]]));
  const listeners = new Map();
  const fs = new MemoryFS();
  const frame = new FakeElement();
  frame.contentWindow = { Module: { FS: fs } };
  const window = {
    isSecureContext: true,
    crossOriginIsolated: true,
    addEventListener(type, callback) { listeners.set(type, callback); },
    removeEventListener(type) { listeners.delete(type); },
    dispatchMessage(message) { listeners.get('message')?.(message); },
  };
  const document = { createElement: () => frame };
  const location = { origin: 'https://blr.test', href: 'https://blr.test/' };
  globalThis.window = window;
  globalThis.document = document;
  globalThis.location = location;
  const host = {
    append(element) {
      assert.equal(element, frame);
      fs.writeFile('/blr_gui/ready.json', JSON.stringify({ schema: 'blr-gui-transport-ready-v1', identity }));
      setTimeout(() => window.dispatchMessage({
        source: frame.contentWindow,
        origin: location.origin,
        data: { channel: 'blr-gui-transport-v1', runId: new URL(frame.src).searchParams.get('run'), type: 'initialized' },
      }), 0);
    },
  };
  t.after(() => {
    for (const [key, value] of previous) {
      if (value === undefined) delete globalThis[key];
      else globalThis[key] = value;
    }
  });
  return { fs, frame, window, location, host };
}

// The data: URL module cannot resolve the transport's relative import, so point that one import
// at the production validator's absolute file URL. Every create request crosses the real validator.
const VALIDATOR_IMPORT = "import { validateSceneCommands } from './protocol/validate.js';";
const validatorUrl = new URL('../site/protocol/validate.js', import.meta.url).href;

async function loadTransport({ moduleUrl = 'https://blr.test/site/gui-transport.js', graphRevision } = {}) {
  const { readFile } = await import('node:fs/promises');
  const { fileURLToPath } = await import('node:url');
  const path = fileURLToPath(new URL('../site/gui-transport.js', import.meta.url));
  const original = await readFile(path, 'utf8');
  assert.equal(original.split(VALIDATOR_IMPORT).length, 2, 'GUI transport imports the shared validator exactly once');
  const source = original.replaceAll('import.meta.url', JSON.stringify(moduleUrl)).replace(
    VALIDATOR_IMPORT,
    () => `import { validateSceneCommands } from ${JSON.stringify(validatorUrl)};`,
  );
  const graphSource = graphRevision
    ? source.replace("'./gui-frame.html'", `"./gui-frame.html?blr_app=${graphRevision}"`)
    : source;
  return import(`data:text/javascript;base64,${Buffer.from(graphSource).toString('base64')}`);
}

test('GUI frame run query coexists with the application graph revision', async t => {
  const browser = installBrowser(t);
  const { createBlenderGui } = await loadTransport({ graphRevision: 'revision-1' });
  const controller = createBlenderGui({ host: browser.host });
  t.after(() => controller.dispose());
  await controller.start();
  const frameUrl = new URL(browser.frame.src);
  assert.equal(frameUrl.searchParams.get('blr_app'), 'revision-1');
  assert.match(frameUrl.searchParams.get('run'), /^[0-9a-f]{48}$/);
  assert.equal([...frameUrl.searchParams.keys()].length, 2);
});

test('queued GUI lifecycle events keep exactly one poll timer', async t => {
  const browser = installBrowser(t);
  const previousSetTimeout = globalThis.setTimeout;
  const previousClearTimeout = globalThis.clearTimeout;
  let nextTimer = 1;
  const timers = new Map();
  globalThis.setTimeout = callback => {
    const id = nextTimer++;
    timers.set(id, callback);
    return id;
  };
  globalThis.clearTimeout = id => timers.delete(id);
  t.after(() => {
    globalThis.setTimeout = previousSetTimeout;
    globalThis.clearTimeout = previousClearTimeout;
    timers.clear();
  });
  const { createBlenderGui } = await loadTransport();
  const host = { append(element) {
    browser.fs.writeFile('/blr_gui/ready.json', JSON.stringify({ schema: 'blr-gui-transport-ready-v1', identity }));
    browser.window.dispatchMessage({ source: element.contentWindow, origin: browser.location.origin,
      data: { channel: 'blr-gui-transport-v1', runId: new URL(element.src).searchParams.get('run'), type: 'initialized' } });
  } };
  for (let id = 1; id <= 40; id += 1) browser.fs.writeFile(`/blr_gui/events/${id}.json`, JSON.stringify({ id, type: 'document-invalidated' }));
  const controller = createBlenderGui({ host });
  t.after(() => controller.dispose());
  await controller.start();
  assert.equal(timers.size, 1, 'event backlog has one scheduled poll');
});

function sceneResult(leaseToken = 'lease-1', relinquished = 0) {
  return {
    schema: 'blr-gui-scene-v2',
    lease_token: leaseToken,
    scene: { schema: 'blr-scene-v1', objects: [] },
    missing: [],
    relinquished,
  };
}

function snapshotResult(leaseToken = 'lease-1') {
  return {
    schema: 'blr-gui-scene-v1',
    lease_token: leaseToken,
    scene: { schema: 'blr-scene-v1', objects: [] },
    missing: [],
  };
}

function resetResult(leaseToken, relinquished = 0) {
  return { schema: 'blr-gui-reset-v2', lease_token: leaseToken, removed: 1, missing: 0, relinquished };
}

function pythonResult({ ok = true, leaseToken = 'lease-python', stdout = 'hello', relinquished = 0 } = {}) {
  return {
    schema: 'blr-python-scene-v2', ok,
    scene: ok ? { schema: 'blr-scene-v1', objects: [] } : null,
    lease_token: leaseToken, missing: [], stdout, stderr: '',
    traceback: ok ? null : 'Traceback (most recent call last):\nValueError: bad',
    relinquished,
  };
}

function respond(fs, id, result, { responseId = id, identityRecord = identity, fatal = false } = {}) {
  fs.writeFile(`/blr_gui/results/${id}.json`, JSON.stringify({ id: responseId, ok: true, fatal, result, identity: identityRecord }));
}

function respondFailure(fs, id, error, { fatal = false } = {}) {
  fs.writeFile(`/blr_gui/results/${id}.json`, JSON.stringify({ id, ok: false, fatal, error, identity }));
}

async function waitFor(predicate, message) {
  const deadline = Date.now() + 1000;
  while (!predicate()) {
    if (Date.now() > deadline) throw new Error(message);
    await new Promise(resolve => setTimeout(resolve, 5));
  }
}

test('startup and response bytes from the iframe MEMFS realm are accepted', async t => {
  const browser = installBrowser(t);
  browser.fs.foreignReads = true;
  const { createBlenderGui } = await loadTransport();
  const controller = createBlenderGui({ host: browser.host });
  t.after(() => controller.dispose());
  await controller.start();
  assert.equal(controller.ready, true);

  browser.fs.onRequest = (_request, id) => respond(browser.fs, id, sceneResult());
  const result = await controller.createScene('{"schema":"blr-scene-commands-v1","objects":[]}');
  assert.equal(result.leaseToken, 'lease-1');
  assert.equal(controller.ready, true);
});

test('malformed scene commands fail at the shared validator before any request is enqueued', async t => {
  const browser = installBrowser(t);
  const { createBlenderGui } = await loadTransport();
  const states = [];
  const controller = createBlenderGui({ host: browser.host, onState: state => states.push(state.state) });
  t.after(() => controller.dispose());
  await controller.start();
  const requests = [];
  browser.fs.onRequest = (request, id) => {
    requests.push({ request, id });
    respond(browser.fs, id, sceneResult());
  };
  const queuedFiles = () => [...browser.fs.files.keys()].filter(path => /^\/blr_gui\/(?:requests|commands)\//.test(path));
  const statesBefore = states.length;
  const cases = [
    ['unknown kind', '{"schema":"blr-scene-commands-v1","objects":[{"kind":"monkey","name":"A"}]}', 'invalid primitive command'],
    ['torus radius order', '{"schema":"blr-scene-commands-v1","objects":[{"kind":"torus","name":"T","minor_radius":2}]}',
      'torus minor radius must be smaller than major radius'],
    ['duplicate key', '{"schema":"blr-scene-commands-v1","objects":[{"kind":"cube","name":"A","na\\u006de":"B"}]}',
      'scene commands contain a duplicate JSON object field'],
    ['command bytes', `{"schema":"blr-scene-commands-v1","objects":[]}${' '.repeat(256 * 1024)}`, 'scene commands exceed the 256 KiB limit'],
    ['missing text', undefined, 'scene command text is missing'],
  ];
  for (const [label, commands, message] of cases) {
    await assert.rejects(controller.createScene(commands), { message }, label);
    assert.deepEqual(requests, [], `${label}: no request reached the runtime`);
    assert.deepEqual(queuedFiles(), [], `${label}: no request or command file was written`);
    assert.equal(controller.busy, false, label);
    assert.equal(controller.ready, true, label);
    assert.equal(controller.lease, null, label);
  }
  assert.equal(states.length, statesBefore, 'rejected commands emit no transport state change');

  const valid = '{"schema":"blr-scene-commands-v1","objects":[{"kind":"cube","name":"A"}]}';
  const result = await controller.createScene(valid);
  assert.equal(result.leaseToken, 'lease-1');
  assert.equal(requests.length, 1);
  assert.equal(requests[0].id, 1, 'rejected commands did not consume a request id');
  assert.equal(requests[0].request.operation, 'create');
});

test('GUI progress callback receives only validated records and callback errors stay advisory', async t => {
  const browser = installBrowser(t);
  const { createBlenderGui } = await loadTransport();
  const progress = [];
  const controller = createBlenderGui({ host: browser.host, onProgress(record) {
    progress.push(record);
    throw new Error('progress display failure');
  } });
  t.after(() => controller.dispose());
  await controller.start();
  const record = {
    phase: 'fetch', asset: 'blender.wasm.gz', state: 'update', loadedBytes: 10,
    totalBytes: 20, source: 'network-or-cache', error: null,
  };
  browser.window.dispatchMessage({
    source: browser.frame.contentWindow,
    origin: browser.location.origin,
    data: { channel: 'blr-gui-transport-v1', runId: new URL(browser.frame.src).searchParams.get('run'), type: 'progress', progress: record },
  });
  assert.deepEqual(progress, [record]);
  assert.equal(controller.ready, true);
});

test('Unicode progress error from GUI frame remains bounded and passes transport validation', async t => {
  const { readFile } = await import('node:fs/promises');
  const source = await readFile(new URL('../site/gui-frame.js', import.meta.url), 'utf8');
  const emitted = [];
  const status = { hidden: true, textContent: '' };
  const canvas = { getBoundingClientRect: () => ({ width: 320, height: 240 }), addEventListener() {} };
  const frameWindow = {
    parent: { postMessage(message) { emitted.push(message); } },
    isSecureContext: true,
    crossOriginIsolated: true,
    devicePixelRatio: 1,
    DecompressionStream: class {},
    addEventListener() {},
    dispatchEvent() {},
    matchMedia: () => ({ addEventListener() {}, removeEventListener() {} }),
  };
  const frameDocument = {
    querySelector(selector) { return selector === '#canvas' ? canvas : status; },
    createElement: () => ({}),
    head: { append() {} },
  };
  vm.runInNewContext(source, {
    window: frameWindow,
    document: frameDocument,
    location: { origin: 'https://blr.test', href: 'https://blr.test/site/gui-frame.html?run=unicode', search: '?run=unicode' },
    URL, URLSearchParams, Event, DOMException, SharedArrayBuffer, AbortController,
    navigator: { gpu: { requestAdapter: async () => ({}) } },
    ResizeObserver: undefined,
    crypto: { subtle: {} },
    DecompressionStream: class {},
    fetch: async () => { throw new Error('界'.repeat(300)); },
    TextEncoder, TextDecoder, Uint8Array, Blob, setTimeout, clearTimeout,
    requestAnimationFrame() {}, console,
  }, { filename: 'gui-frame.js' });
  await new Promise(resolve => setTimeout(resolve, 0));
  const record = emitted.find(message => message.type === 'progress' && message.progress.state === 'error')?.progress;
  assert.ok(record, JSON.stringify(emitted));
  assert.ok(new TextEncoder().encode(record.error).byteLength <= 512);

  const browser = installBrowser(t);
  const { createBlenderGui } = await loadTransport();
  const received = [];
  const controller = createBlenderGui({ host: browser.host, onProgress: value => received.push(value) });
  t.after(() => controller.dispose());
  await controller.start();
  browser.window.dispatchMessage({
    source: browser.frame.contentWindow,
    origin: browser.location.origin,
    data: { channel: 'blr-gui-transport-v1', runId: new URL(browser.frame.src).searchParams.get('run'), type: 'progress', progress: record },
  });
  assert.deepEqual(received, [record]);
  assert.equal(controller.ready, true);
});

test('create abort after dispatch retains late lease and reset remains callable', async t => {
  const browser = installBrowser(t);
  const { createBlenderGui } = await loadTransport();
  const controller = createBlenderGui({ host: browser.host });
  t.after(() => controller.dispose());
  const startup = controller.start();
  await startup;
  assert.equal(controller.ready, true);

  let dispatched;
  browser.fs.onRequest = (request, id) => {
    if (request.operation === 'create') dispatched = { request, id };
    else if (request.operation === 'reset') respond(browser.fs, id, resetResult(request.lease_token));
  };
  const abort = new AbortController();
  const pendingCreate = controller.createScene('{"schema":"blr-scene-commands-v1","objects":[]}', { signal: abort.signal });
  await waitFor(() => dispatched, 'create request was not dispatched');
  abort.abort();
  await assert.rejects(pendingCreate, error => error.name === 'AbortError');

  respond(browser.fs, dispatched.id, sceneResult());
  await waitFor(() => controller.lease === 'lease-1' && !controller.busy, 'late create reply did not retain its lease');
  assert.equal(controller.lastSnapshot.source, 'create');
  assert.equal(controller.lastSnapshotStale, false);
  const reset = await controller.reset();
  assert.deepEqual(reset, { reset: true, leaseToken: 'lease-1', removed: 1, missing: 0, relinquished: 0, identity });
  assert.equal(controller.lease, null);
});

test('queued Rust creates replace the current generated lease in order', async t => {
  const browser = installBrowser(t);
  const { createBlenderGui } = await loadTransport();
  const controller = createBlenderGui({ host: browser.host });
  t.after(() => controller.dispose());
  await controller.start();
  const requests = [];
  browser.fs.onRequest = (request, id) => {
    requests.push(request);
    setTimeout(() => respond(browser.fs, id, sceneResult(`lease-${requests.length}`)), 10);
  };
  const first = controller.createScene('{"schema":"blr-scene-commands-v1","objects":[]}');
  const second = controller.createScene('{"schema":"blr-scene-commands-v1","objects":[]}');
  await Promise.all([first, second]);
  assert.equal(requests.length, 2);
  assert.equal(controller.lease, 'lease-2');
});

test('Python request is bounded, serialized, and adopts replacement lease plus captured output', async t => {
  const browser = installBrowser(t);
  const { createBlenderGui } = await loadTransport();
  const controller = createBlenderGui({ host: browser.host });
  t.after(() => controller.dispose());
  await controller.start();
  browser.fs.onRequest = (request, id) => {
    if (request.operation === 'create') respond(browser.fs, id, sceneResult('lease-old'));
    else {
      assert.equal(request.operation, 'run_python');
      assert.equal(Object.keys(request).sort().join(','), 'id,operation');
      assert.equal(new TextDecoder().decode(browser.fs.readFile(`/blr_gui/commands/${id}.json`)), "print('hi')");
      respond(browser.fs, id, pythonResult());
    }
  };
  await controller.createScene('{"schema":"blr-scene-commands-v1","objects":[]}');
  const result = await controller.runPython("print('hi')");
  assert.equal(result.python, true);
  assert.equal(result.ok, true);
  assert.equal(result.stdout, 'hello');
  assert.equal(result.leaseToken, 'lease-python');
  assert.equal(controller.lease, 'lease-python');
  assert.equal(controller.lastSnapshot.source, 'run_python');
  await assert.rejects(controller.runPython('x'.repeat(256 * 1024 + 1)), /exceeds 256 KiB/);
});

test('Python exception result preserves current lease and exposes traceback', async t => {
  const browser = installBrowser(t);
  const { createBlenderGui } = await loadTransport();
  const controller = createBlenderGui({ host: browser.host });
  t.after(() => controller.dispose());
  await controller.start();
  browser.fs.onRequest = (request, id) => {
    if (request.operation === 'create') respond(browser.fs, id, sceneResult('lease-old'));
    else respond(browser.fs, id, pythonResult({ ok: false, leaseToken: 'lease-old', stdout: 'before error' }));
  };
  await controller.createScene('{"schema":"blr-scene-commands-v1","objects":[]}');
  const result = await controller.runPython('raise ValueError("bad")');
  assert.equal(result.ok, false);
  assert.equal(result.scene, null);
  assert.match(result.traceback, /ValueError/);
  assert.equal(result.stdout, 'before error');
  assert.equal(controller.lease, 'lease-old');
  assert.equal(controller.lastSnapshot.source, 'create');
});

test('dispatched Python remains busy after signal abort until explicit close releases the runtime', async t => {
  const browser = installBrowser(t);
  const { createBlenderGui } = await loadTransport();
  const progress = [];
  const controller = createBlenderGui({ host: browser.host, onProgress: record => progress.push(record) });
  t.after(() => controller.dispose());
  await controller.start();
  let requestId;
  browser.fs.onRequest = (_request, id) => { requestId = id; };
  const abort = new AbortController();
  const pending = controller.runPython('while True: pass', { signal: abort.signal });
  await waitFor(() => requestId, 'Python request was not dispatched');
  browser.window.dispatchMessage({
    source: browser.frame.contentWindow,
    origin: browser.location.origin,
    data: {
      channel: 'blr-gui-transport-v1',
      runId: new URL(browser.frame.src).searchParams.get('run'),
      type: 'progress',
      progress: { phase: 'execute', asset: 'python', state: 'start', loadedBytes: null, totalBytes: null, source: 'work', error: null },
    },
  });
  abort.abort();
  await assert.rejects(pending, error => error.name === 'AbortError');
  assert.equal(controller.busy, true);
  assert.equal(controller.ready, true);
  controller.close();
  assert.equal(browser.frame.removed, true);
  assert.equal(controller.busy, false);
  assert.equal(controller.ready, false);
  assert.equal(progress.at(-1).state, 'cancelled');
  assert.equal(progress.at(-1).phase, 'execute');
});

test('late Python success after signal abort adopts replacement lease', async t => {
  const browser = installBrowser(t);
  const { createBlenderGui } = await loadTransport();
  const controller = createBlenderGui({ host: browser.host });
  t.after(() => controller.dispose());
  await controller.start();
  let requestId;
  browser.fs.onRequest = (_request, id) => { requestId = id; };
  const abort = new AbortController();
  const pending = controller.runPython('while True: pass', { signal: abort.signal });
  await waitFor(() => requestId, 'Python request was not dispatched');
  abort.abort();
  await assert.rejects(pending, error => error.name === 'AbortError');
  assert.equal(controller.busy, true);
  respond(browser.fs, requestId, pythonResult({ leaseToken: 'lease-late-python' }));
  await waitFor(() => controller.lease === 'lease-late-python' && !controller.busy,
    'late Python success did not adopt its replacement lease');
  assert.equal(controller.lastSnapshot.source, 'run_python');
  assert.equal(controller.lastSnapshotStale, false);
});

test('queued cancellation removes a request before MEMFS publication', async t => {
  const browser = installBrowser(t);
  const { createBlenderGui } = await loadTransport();
  const controller = createBlenderGui({ host: browser.host });
  t.after(() => controller.dispose());
  await controller.start();
  let firstDispatch;
  let requestCount = 0;
  browser.fs.onRequest = (request, id) => {
    requestCount += 1;
    if (requestCount === 1) firstDispatch = id;
  };
  const first = controller.createScene('{"schema":"blr-scene-commands-v1","objects":[]}');
  await waitFor(() => firstDispatch, 'first create was not dispatched');
  const abort = new AbortController();
  const queued = controller.createScene('{"schema":"blr-scene-commands-v1","objects":[]}', { signal: abort.signal });
  abort.abort();
  await assert.rejects(queued, error => error.name === 'AbortError');
  respond(browser.fs, firstDispatch, sceneResult());
  await first;
  await new Promise(resolve => setTimeout(resolve, 80));
  assert.equal(requestCount, 1);
  assert.equal(browser.fs.analyzePath('/blr_gui/requests/2.json').exists, false);
});

test('mismatched correlation fails closed and invalidates pending work', async t => {
  const browser = installBrowser(t);
  const { createBlenderGui } = await loadTransport();
  const states = [];
  const controller = createBlenderGui({ host: browser.host, onState: state => states.push(state.state) });
  t.after(() => controller.dispose());
  await controller.start();
  browser.fs.onRequest = (_request, id) => respond(browser.fs, id, sceneResult(), { responseId: id + 1 });
  await assert.rejects(controller.createScene('{"schema":"blr-scene-commands-v1","objects":[]}'), /correlation or shape/);
  assert.equal(controller.ready, false);
  assert.equal(states.includes('fatal'), true);
});

test('fatal reset poison clears the lease and preserves a stale last snapshot', async t => {
  const browser = installBrowser(t);
  const { createBlenderGui } = await loadTransport();
  const states = [];
  let fatalDetail;
  const controller = createBlenderGui({ host: browser.host, onState: state => {
    states.push(state.state);
    if (state.fatal) fatalDetail = state;
  } });
  t.after(() => controller.dispose());
  await controller.start();
  browser.fs.onRequest = (request, id) => {
    if (request.operation === 'create') respond(browser.fs, id, sceneResult());
    else respondFailure(browser.fs, id, 'GUI scene cleanup may be uncertain', { fatal: true });
  };
  await controller.createScene('{"schema":"blr-scene-commands-v1","objects":[]}');
  await assert.rejects(controller.reset(), /cleanup may be uncertain/);
  assert.equal(controller.fatal, true);
  assert.equal(controller.ready, false);
  assert.equal(controller.lease, null);
  assert.equal(controller.lastSnapshotStale, true);
  assert.equal(fatalDetail.state, 'fatal');
  assert.equal(fatalDetail.busy, false);
  assert.equal(fatalDetail.leaseToken, null);
  assert.equal(fatalDetail.lastSnapshot.source, 'create');
  assert.equal(states.includes('fatal'), true);
  await assert.rejects(controller.snapshot(), /not ready/);
});

test('recoverable reset preflight keeps the active lease and controller ready', async t => {
  const browser = installBrowser(t);
  const { createBlenderGui } = await loadTransport();
  const controller = createBlenderGui({ host: browser.host });
  t.after(() => controller.dispose());
  await controller.start();
  browser.fs.onRequest = (request, id) => {
    if (request.operation === 'create') respond(browser.fs, id, sceneResult());
    else if (request.operation === 'reset') respondFailure(browser.fs, id, 'reset requires Object Mode');
    else respond(browser.fs, id, snapshotResult(request.lease_token));
  };
  await controller.createScene('{"schema":"blr-scene-commands-v1","objects":[]}');
  await assert.rejects(controller.reset(), /requires Object Mode/);
  assert.equal(controller.ready, true);
  assert.equal(controller.fatal, false);
  assert.equal(controller.lease, 'lease-1');
  const snapshot = await controller.snapshot();
  assert.equal(snapshot.leaseToken, 'lease-1');
  assert.equal(controller.lastSnapshot.source, 'snapshot');
  assert.equal(controller.lastSnapshotStale, false);
});

test('replacement and reset results report relinquished shared datablocks without poisoning', async t => {
  const browser = installBrowser(t);
  const { createBlenderGui } = await loadTransport();
  const controller = createBlenderGui({ host: browser.host });
  t.after(() => controller.dispose());
  await controller.start();
  let creates = 0;
  browser.fs.onRequest = (request, id) => {
    if (request.operation === 'create') {
      creates += 1;
      respond(browser.fs, id, sceneResult(`lease-${creates}`, creates === 1 ? 0 : 2));
    } else if (request.operation === 'run_python') respond(browser.fs, id, pythonResult({ relinquished: 3 }));
    else if (request.operation === 'reset') respond(browser.fs, id, resetResult(request.lease_token, 2));
  };
  assert.equal((await controller.createScene('{"schema":"blr-scene-commands-v1","objects":[]}')).relinquished, 0);
  const replaced = await controller.createScene('{"schema":"blr-scene-commands-v1","objects":[]}');
  assert.equal(replaced.relinquished, 2);
  assert.equal(controller.lease, 'lease-2');
  const python = await controller.runPython('pass');
  assert.equal(python.relinquished, 3);
  assert.equal(controller.lease, 'lease-python');
  const reset = await controller.reset();
  assert.deepEqual(reset, { reset: true, leaseToken: 'lease-python', removed: 1, missing: 0, relinquished: 2, identity });
  assert.equal(controller.fatal, false);
  assert.equal(controller.ready, true);
  assert.equal(controller.lease, null);
  assert.equal((await controller.createScene('{"schema":"blr-scene-commands-v1","objects":[]}')).leaseToken, 'lease-3');
});

for (const [name, operation, result] of [
  ['v1 reset envelope', 'reset', { schema: 'blr-gui-reset-v1', lease_token: 'lease-1', removed: 1, missing: 0 }],
  ['reset without relinquished', 'reset', { schema: 'blr-gui-reset-v2', lease_token: 'lease-1', removed: 1, missing: 0 }],
  ['negative relinquished reset', 'reset', resetResult('lease-1', -1)],
  ['boolean relinquished reset', 'reset', resetResult('lease-1', true)],
  ['oversized relinquished reset', 'reset', resetResult('lease-1', 4097)],
  ['v1 create envelope', 'create', snapshotResult('lease-2')],
  ['fractional relinquished create', 'create', sceneResult('lease-2', 1.5)],
  ['v1 Python envelope', 'run_python', (({ relinquished: _ignored, ...rest }) => ({ ...rest, schema: 'blr-python-scene-v1' }))(pythonResult())],
]) {
  test(`${name} is rejected as an untrusted result`, async t => {
    const browser = installBrowser(t);
    const { createBlenderGui } = await loadTransport();
    const controller = createBlenderGui({ host: browser.host });
    t.after(() => controller.dispose());
    await controller.start();
    let created = false;
    browser.fs.onRequest = (request, id) => {
      if (request.operation === 'create' && !created) {
        created = true;
        respond(browser.fs, id, sceneResult('lease-1'));
      } else respond(browser.fs, id, result);
    };
    await controller.createScene('{"schema":"blr-scene-commands-v1","objects":[]}');
    const call = operation === 'reset'
      ? controller.reset()
      : operation === 'create'
        ? controller.createScene('{"schema":"blr-scene-commands-v1","objects":[]}')
        : controller.runPython('pass');
    await assert.rejects(call, /unsupported shape/);
    assert.equal(controller.fatal, true);
  });
}

test('invalid successful create response fails closed without inventing a lease', async t => {
  const browser = installBrowser(t);
  const { createBlenderGui } = await loadTransport();
  const controller = createBlenderGui({ host: browser.host });
  t.after(() => controller.dispose());
  await controller.start();
  browser.fs.onRequest = (_request, id) => respond(browser.fs, id, { schema: 'blr-gui-scene-v2', lease_token: 'unknown', scene: { schema: 'bad', objects: [] }, missing: [], relinquished: 0 });
  await assert.rejects(controller.createScene('{"schema":"blr-scene-commands-v1","objects":[]}'), /unsupported scene schema/);
  assert.equal(controller.fatal, true);
  assert.equal(controller.lease, null);
  assert.equal(controller.ready, false);
});

test('duplicate JSON keys in a correlated response fail closed', async t => {
  const browser = installBrowser(t);
  const { createBlenderGui } = await loadTransport();
  const controller = createBlenderGui({ host: browser.host });
  t.after(() => controller.dispose());
  await controller.start();
  browser.fs.onRequest = (_request, id) => browser.fs.writeFile(
    `/blr_gui/results/${id}.json`,
    '{"id":1,"\\u0069d":1,"ok":false,"error":"duplicate"}',
  );
  await assert.rejects(controller.createScene('{"schema":"blr-scene-commands-v1","objects":[]}'), /invalid JSON/);
  assert.equal(controller.ready, false);
});

test('document invalidation discards delayed old-generation reply', async t => {
  const browser = installBrowser(t);
  const { createBlenderGui } = await loadTransport();
  const controller = createBlenderGui({ host: browser.host });
  t.after(() => controller.dispose());
  await controller.start();
  let dispatched;
  browser.fs.onRequest = (request, id) => { dispatched = { request, id }; };
  const pending = controller.createScene('{"schema":"blr-scene-commands-v1","objects":[]}');
  await waitFor(() => dispatched, 'create request was not dispatched');
  browser.fs.writeFile('/blr_gui/events/1.json', JSON.stringify({ id: 1, type: 'document-invalidated' }));
  respond(browser.fs, dispatched.id, sceneResult());
  await assert.rejects(pending, /previous document/);
  await waitFor(() => !controller.busy, 'stale response kept transport busy');
  assert.equal(controller.lease, null);
  assert.equal(controller.ready, false);
  browser.fs.writeFile('/blr_gui/events/2.json', JSON.stringify({ id: 2, type: 'document-ready', identity, lease_active: false }));
  await waitFor(() => controller.ready, 'document-ready did not resume the transport');
});

test('document recovery drains old in-flight work before dispatching a new-document create', async t => {
  const browser = installBrowser(t);
  const { createBlenderGui } = await loadTransport();
  const states = [];
  const controller = createBlenderGui({ host: browser.host, onState: detail => states.push(detail.state) });
  t.after(() => controller.dispose());
  await controller.start();
  let oldSnapshotRequest;
  const requests = [];
  browser.fs.onRequest = (request, id) => {
    requests.push({ request, id });
    if (request.operation === 'create' && id === 1) respond(browser.fs, id, sceneResult('lease-1'));
    else if (request.operation === 'snapshot') oldSnapshotRequest = { request, id };
    else if (request.operation === 'create') respond(browser.fs, id, sceneResult('lease-2'));
  };
  await controller.createScene('{"schema":"blr-scene-commands-v1","objects":[]}');
  const staleSnapshot = controller.snapshot();
  await waitFor(() => oldSnapshotRequest, 'old-document snapshot was not dispatched');
  browser.fs.writeFile('/blr_gui/events/1.json', JSON.stringify({ id: 1, type: 'document-invalidated' }));
  await assert.rejects(staleSnapshot, /previous document/);
  await waitFor(() => !controller.ready, 'document invalidation did not block controller calls');
  assert.equal(controller.lease, null);
  await assert.rejects(controller.createScene('{"schema":"blr-scene-commands-v1","objects":[]}'), /not ready/);

  browser.fs.writeFile('/blr_gui/events/2.json', JSON.stringify({ id: 2, type: 'document-ready', identity, lease_active: false }));
  await waitFor(() => controller.ready, 'document-ready did not restore controller readiness');
  const newDocumentCreate = controller.createScene('{"schema":"blr-scene-commands-v1","objects":[]}');
  await new Promise(resolve => setTimeout(resolve, 70));
  assert.equal(requests.length, 2, 'new request must wait for old correlation to drain');
  respond(browser.fs, oldSnapshotRequest.id, snapshotResult('lease-1'));
  const result = await newDocumentCreate;
  assert.equal(result.leaseToken, 'lease-2');
  assert.equal(requests.length, 3);
  const invalidatedIndex = states.lastIndexOf('invalidated');
  assert.notEqual(invalidatedIndex, -1);
  assert.ok(states.indexOf('ready', invalidatedIndex + 1) > invalidatedIndex);
});

test('corrupt and oversized response bytes fail before JSON decoding', async t => {
  const browser = installBrowser(t);
  const { createBlenderGui } = await loadTransport();
  const controller = createBlenderGui({ host: browser.host });
  t.after(() => controller.dispose());
  await controller.start();
  browser.fs.onRequest = (_request, id) => browser.fs.writeFile(`/blr_gui/results/${id}.json`, new Uint8Array(33 * 1024 * 1024));
  await assert.rejects(controller.createScene('{"schema":"blr-scene-commands-v1","objects":[]}'), /exceeds its byte limit/);
  assert.equal(controller.ready, false);
});

async function settlement(promise, ms = 100) {
  const outcome = promise.then(value => ({ value }), error => ({ error }));
  return Promise.race([outcome, new Promise(resolve => setTimeout(() => resolve('pending'), ms))]);
}

test('dispose before the frame initializes rejects the pending start promise once', async t => {
  const browser = installBrowser(t);
  const { createBlenderGui } = await loadTransport();
  const states = [];
  const controller = createBlenderGui({ host: browser.host, onState: detail => states.push(detail.state) });
  const startup = controller.start();
  controller.dispose();
  const settled = await settlement(startup);
  assert.notEqual(settled, 'pending', 'start() must settle when the runtime is disposed during startup');
  assert.equal(settled.error?.message, 'Blender GUI transport: runtime was disposed');
  assert.equal(controller.start(), startup, 'a later start() returns the same settled promise');
  assert.equal(browser.frame.removed, true);
  assert.deepEqual(states, ['starting', 'disposed']);
  controller.dispose();
  assert.deepEqual(states, ['starting', 'disposed'], 'a repeated dispose is a no-op');
});

test('dispose while waiting for the startup record rejects start and stops polling', async t => {
  const browser = installBrowser(t);
  const { createBlenderGui } = await loadTransport();
  let initialized = false;
  const host = {
    append(element) {
      setTimeout(() => {
        browser.window.dispatchMessage({
          source: element.contentWindow,
          origin: browser.location.origin,
          data: { channel: 'blr-gui-transport-v1', runId: new URL(element.src).searchParams.get('run'), type: 'initialized' },
        });
        initialized = true;
      }, 0);
    },
  };
  const statuses = [];
  const controller = createBlenderGui({ host, onStatus: text => statuses.push(text) });
  const startup = controller.start();
  await waitFor(() => initialized, 'frame did not report initialization');
  assert.ok(statuses.includes('Blender GUI initialized; waiting for owner-thread transport'));
  controller.dispose();
  const settled = await settlement(startup);
  assert.notEqual(settled, 'pending', 'start() must settle when the runtime is disposed before the ready record');
  assert.equal(settled.error?.message, 'Blender GUI transport: runtime was disposed');
  assert.equal(controller.ready, false);
  // A late ready record after dispose is never read and cannot resolve the settled promise.
  browser.fs.writeFile('/blr_gui/ready.json', JSON.stringify({ schema: 'blr-gui-transport-ready-v1', identity }));
  await new Promise(resolve => setTimeout(resolve, 60));
  assert.equal(controller.ready, false);
  assert.equal(browser.fs.files.has('/blr_gui/ready.json'), true, 'polling stopped at dispose');
});
