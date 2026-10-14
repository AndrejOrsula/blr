import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';
import vm from 'node:vm';
import { checkBlenderCapability } from '../site/gui-capability.js';

const workerSource = await readFile(new URL('../site/gui-capability-worker.js', import.meta.url), 'utf8');

class FakeWorker {
  constructor(_url, _options) {
    this.listeners = new Map();
    this.terminated = false;
    this.cancelled = false;
    FakeWorker.instances.push(this);
  }
  addEventListener(type, listener) {
    const listeners = this.listeners.get(type) ?? [];
    listeners.push(listener);
    this.listeners.set(type, listeners);
  }
  removeEventListener(type, listener) {
    this.listeners.set(type, (this.listeners.get(type) ?? []).filter(value => value !== listener));
  }
  emit(type, data) {
    for (const listener of this.listeners.get(type) ?? []) listener(data);
  }
  postMessage(message) {
    if (message.type === 'cancel') this.cancelled = true;
    if (message.type === 'probe' && FakeWorker.respond) setImmediate(() => this.emit('message', { data: FakeWorker.respond }));
  }
  terminate() { this.terminated = true; }
}
FakeWorker.instances = [];
FakeWorker.respond = { type: 'result', supported: true, code: 'available', reason: 'device available' };

function installPage({ gpu = { requestAdapter() {} }, secure = true, isolated = true, canvasTransfer = true } = {}) {
  const names = ['Worker', 'OffscreenCanvas', 'HTMLCanvasElement', 'navigator', 'isSecureContext', 'crossOriginIsolated'];
  const previous = new Map(names.map(name => [name, Object.getOwnPropertyDescriptor(globalThis, name)]));
  FakeWorker.instances = [];
  FakeWorker.respond = { type: 'result', supported: true, code: 'available', reason: 'device available' };
  Object.defineProperties(globalThis, {
    Worker: { configurable: true, value: FakeWorker },
    OffscreenCanvas: { configurable: true, value: class OffscreenCanvas {} },
    HTMLCanvasElement: { configurable: true, value: class HTMLCanvasElement {} },
    navigator: { configurable: true, value: { gpu } },
    isSecureContext: { configurable: true, value: secure },
    crossOriginIsolated: { configurable: true, value: isolated },
  });
  if (canvasTransfer) globalThis.HTMLCanvasElement.prototype.transferControlToOffscreen = function transfer() {};
  return () => {
    for (const [name, descriptor] of previous) {
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else delete globalThis[name];
    }
  };
}

function runWorker(gpu) {
  const posted = [];
  const self = { navigator: { gpu }, postMessage: value => posted.push(value) };
  vm.runInNewContext(workerSource, { self, setTimeout, clearTimeout, Promise, Error, String }, { filename: 'gui-capability-worker.js' });
  self.onmessage({ data: { type: 'probe' } });
  return { self, posted };
}

async function waitFor(predicate) {
  for (let attempt = 0; attempt < 50 && !predicate(); attempt += 1) {
    await new Promise(resolve => setTimeout(resolve, 1));
  }
  assert.equal(predicate(), true, 'worker should post a result');
}

test('page prerequisites fail clearly without creating a worker', async t => {
  const cases = [
    { setup: { gpu: null }, code: 'webgpu_unavailable' },
    { setup: { secure: false }, code: 'insecure_context' },
    { setup: { isolated: false }, code: 'isolation_unavailable' },
    { setup: { canvasTransfer: false }, code: 'offscreen_canvas_unavailable' },
  ];
  for (const item of cases) {
    const restore = installPage(item.setup);
    const result = await checkBlenderCapability();
    restore();
    assert.equal(result.supported, false);
    assert.equal(result.code, item.code);
    assert.equal(FakeWorker.instances.length, 0);
  }

  const restore = installPage();
  Object.defineProperty(globalThis, 'Worker', { configurable: true, value: undefined });
  const noWorker = await checkBlenderCapability();
  restore();
  assert.equal(noWorker.supported, false);
  assert.equal(noWorker.code, 'worker_unavailable');
  assert.equal(FakeWorker.instances.length, 0);
});

test('probe result closes and terminates its disposable worker', async t => {
  const restore = installPage();
  t.after(restore);
  const result = await checkBlenderCapability();
  assert.deepEqual(result, FakeWorker.respond && { supported: true, code: 'available', reason: 'device available' });
  assert.equal(FakeWorker.instances[0].terminated, true);
});

test('timeout and cancellation terminate the worker and return explicit results', async t => {
  const restore = installPage();
  t.after(restore);
  FakeWorker.respond = null;
  const timeout = await checkBlenderCapability({ timeoutMs: 5 });
  assert.equal(timeout.code, 'timeout');
  assert.equal(FakeWorker.instances[0].terminated, true);

  const controller = new AbortController();
  const pending = checkBlenderCapability({ signal: controller.signal, timeoutMs: 1_000 });
  controller.abort();
  const cancelled = await pending;
  assert.equal(cancelled.code, 'cancelled');
  assert.equal(FakeWorker.instances[1].cancelled, true);
  assert.equal(FakeWorker.instances[1].terminated, true);
});

test('worker reports missing adapter, rejected requests, and immediate device loss', async () => {
  const noAdapter = runWorker({ requestAdapter: async () => null });
  await waitFor(() => noAdapter.posted.length > 0);
  assert.equal(noAdapter.posted[0].code, 'adapter_unavailable');

  const adapterFailure = runWorker({ requestAdapter: async () => { throw new Error('adapter blocked'); } });
  await waitFor(() => adapterFailure.posted.length > 0);
  assert.equal(adapterFailure.posted[0].code, 'adapter_rejected');
  assert.match(adapterFailure.posted[0].reason, /adapter blocked/);

  const deviceFailure = runWorker({ requestAdapter: async () => ({ requestDevice: async () => { throw new Error('device denied'); } }) });
  await waitFor(() => deviceFailure.posted.length > 0);
  assert.equal(deviceFailure.posted[0].code, 'device_rejected');
  assert.match(deviceFailure.posted[0].reason, /device denied/);

  const lost = runWorker({ requestAdapter: async () => ({ requestDevice: async () => ({ lost: Promise.resolve({ message: 'device lost' }), destroy() {} }) }) });
  await waitFor(() => lost.posted.length > 0);
  assert.equal(lost.posted[0].code, 'device_lost');
  assert.match(lost.posted[0].reason, /device lost/);
});

test('worker destroys an acquired device before reporting capability', async () => {
  let destroyed = 0;
  let adapterRequests = 0;
  let deviceRequests = 0;
  const gpu = {
    async requestAdapter() { adapterRequests += 1; return { async requestDevice() { deviceRequests += 1; return { lost: new Promise(() => {}), destroy() { destroyed += 1; } }; } }; },
  };
  const probe = runWorker(gpu);
  await waitFor(() => probe.posted.length > 0);
  assert.equal(probe.posted[0].supported, true);
  assert.equal(probe.posted[0].code, 'available');
  assert.equal(adapterRequests, 1);
  assert.equal(deviceRequests, 1);
  assert.equal(destroyed, 1);
  assert.match(probe.posted[0].reason, /rendering support has not been tested/);
});

test('worker destroys a device that resolves after cancellation', async () => {
  let resolveDevice;
  let destroyed = 0;
  let deviceRequested;
  const requestStarted = new Promise(resolve => { deviceRequested = resolve; });
  const gpu = {
    async requestAdapter() {
      return { requestDevice() { deviceRequested(); return new Promise(resolve => { resolveDevice = resolve; }); } };
    },
  };
  const probe = runWorker(gpu);
  await requestStarted;
  probe.self.onmessage({ data: { type: 'cancel' } });
  resolveDevice({ lost: new Promise(() => {}), destroy() { destroyed += 1; } });
  await new Promise(resolve => setTimeout(resolve, 0));
  assert.equal(destroyed, 1);
  assert.equal(probe.posted.length, 0);
});
