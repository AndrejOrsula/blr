import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'node:test';
import vm from 'node:vm';
import { webcrypto } from 'node:crypto';
import { gzipSync } from 'node:zlib';

const hex = bytes => Array.from(bytes, byte => byte.toString(16).padStart(2, '0')).join('');
const digest = async bytes => hex(new Uint8Array(await webcrypto.subtle.digest('SHA-256', bytes)));

test('GUI canvas resize notifies the owner after offscreen transfer without writing HTML dimensions', async () => {
  const source = await readFile(new URL('../site/gui-frame.js', import.meta.url), 'utf8');
  const windowListeners = new Map();
  let resizeObserverCallback;
  let dprChange;
  let dispatchCount = 0;
  let transferred = false;
  let width = 300;
  let height = 150;
  let bounds = { width: 320, height: 240 };
  let devicePixelRatio = 1;
  let wheelListener;
  let wheelOptions;
  const dimensionWrites = [];
  const canvas = {
    getBoundingClientRect: () => bounds,
    addEventListener(type, callback, options) {
      if (type === 'wheel') {
        wheelListener = callback;
        wheelOptions = options;
      }
    },
    transferControlToOffscreen() {
      assert.equal(transferred, false);
      transferred = true;
      return { width, height };
    },
    get width() { return width; },
    set width(value) {
      if (transferred) throw new DOMException('canvas was transferred', 'InvalidStateError');
      dimensionWrites.push(['width', value]);
      width = value;
    },
    get height() { return height; },
    set height(value) {
      if (transferred) throw new DOMException('canvas was transferred', 'InvalidStateError');
      dimensionWrites.push(['height', value]);
      height = value;
    },
  };
  const status = { hidden: false, textContent: '' };
  const script = { set src(_value) {}, set integrity(_value) {}, set crossOrigin(_value) {}, set onerror(_value) {} };
  const window = {
    parent: { postMessage() {} },
    devicePixelRatio,
    DecompressionStream: class {},
    isSecureContext: true,
    crossOriginIsolated: true,
    addEventListener(type, callback) {
      const callbacks = windowListeners.get(type) || [];
      callbacks.push(callback);
      windowListeners.set(type, callbacks);
    },
    dispatchEvent(event) {
      dispatchCount += 1;
      for (const callback of windowListeners.get(event.type) || []) callback(event);
      return true;
    },
    matchMedia() {
      return {
        addEventListener(_type, callback) { dprChange = callback; },
        removeEventListener() {},
      };
    },
  };
  const document = {
    querySelector(selector) { return selector === '#canvas' ? canvas : status; },
    createElement: () => script,
    head: { append() {} },
  };
  const context = {
    window,
    document,
    location: { origin: 'https://blr.test', href: 'https://blr.test/gui-frame.html?run=test', search: '?run=test' },
    URL,
    URLSearchParams,
    Event,
    DOMException,
    SharedArrayBuffer,
    AbortController,
    navigator: { gpu: { requestAdapter() { assert.fail('the frame must not create a parent-realm device'); } } },
    ResizeObserver: class {
      constructor(callback) { resizeObserverCallback = callback; }
      observe() {}
    },
    crypto: { subtle: {} },
    DecompressionStream: class {},
    fetch: async () => ({ ok: false, status: 404 }),
    Blob,
    TextEncoder,
    TextDecoder,
    Uint8Array,
    setTimeout,
    clearTimeout,
    requestAnimationFrame() {},
    console,
  };

  vm.runInNewContext(source, context, { filename: 'gui-frame.js' });
  await new Promise(resolve => setTimeout(resolve, 0));
  assert.equal(typeof wheelListener, 'function');
  assert.equal(wheelOptions?.passive, false);
  let prevented = false;
  wheelListener({ cancelable: true, preventDefault() { prevented = true; } });
  assert.equal(prevented, true);
  prevented = false;
  wheelListener({ cancelable: false, preventDefault() { prevented = true; } });
  assert.equal(prevented, false);
  assert.deepEqual(dimensionWrites, [['width', 320], ['height', 240]]);
  const initialDispatchCount = dispatchCount;
  canvas.transferControlToOffscreen();
  assert.equal(transferred, true);

  bounds = { width: 320.1, height: 240.1 };
  assert.doesNotThrow(() => resizeObserverCallback([{ target: canvas }]));
  assert.equal(dispatchCount, initialDispatchCount + 1);
  assert.deepEqual(dimensionWrites, [['width', 320], ['height', 240]]);

  devicePixelRatio = 1.0005;
  window.devicePixelRatio = devicePixelRatio;
  assert.doesNotThrow(() => dprChange());
  assert.equal(dispatchCount, initialDispatchCount + 2);
  assert.deepEqual(dimensionWrites, [['width', 320], ['height', 240]]);

  bounds = { width: 640, height: 480 };
  assert.doesNotThrow(() => resizeObserverCallback([{ target: canvas }]));
  assert.equal(dispatchCount, initialDispatchCount + 3);
  assert.deepEqual(dimensionWrites, [['width', 320], ['height', 240]]);

  devicePixelRatio = 2;
  window.devicePixelRatio = devicePixelRatio;
  assert.doesNotThrow(() => dprChange());
  assert.equal(dispatchCount, initialDispatchCount + 4);
  assert.deepEqual(dimensionWrites, [['width', 320], ['height', 240]]);
});

test('GUI frame reports missing WebGPU before loading runtime assets', async () => {
  const source = await readFile(new URL('../site/gui-frame.js', import.meta.url), 'utf8');
  const searches = [`?run=test&blr_app=${'a'.repeat(64)}`, '?run=test'];
  for (const search of searches) {
    const status = { hidden: true, textContent: '' };
    const canvas = { getBoundingClientRect: () => ({ width: 320, height: 240 }), addEventListener() {} };
    const posted = [];
    let fetchCount = 0;
    const window = {
      parent: { postMessage(message) { posted.push(message); } },
      isSecureContext: true,
      crossOriginIsolated: true,
      devicePixelRatio: 1,
      addEventListener() {},
      dispatchEvent() {},
      matchMedia: () => ({ addEventListener() {}, removeEventListener() {} }),
    };
    const document = {
      querySelector(selector) { return selector === '#canvas' ? canvas : status; },
      createElement: () => ({}),
      head: { append() {} },
    };
    const context = {
      window,
      document,
      navigator: { gpu: undefined },
      location: { origin: 'https://blr.test', href: `https://blr.test/gui-frame.html${search}`, search },
      URL,
      URLSearchParams,
      Event,
      SharedArrayBuffer,
      AbortController,
      ResizeObserver: undefined,
      crypto: { subtle: {} },
      DecompressionStream: class {},
      fetch: async () => { fetchCount += 1; throw new Error('fetch must not run'); },
      setTimeout,
      clearTimeout,
      requestAnimationFrame() {},
      console,
    };
    vm.runInNewContext(source, context, { filename: 'gui-frame.js' });
    await new Promise(resolve => setTimeout(resolve, 0));
    assert.equal(fetchCount, 0);
    assert.equal(status.hidden, false);
    assert.match(status.textContent, /WebGPU is unavailable/);
    assert.equal(posted.at(-1)?.type, 'error');
    assert.match(posted.at(-1)?.message, /WebGPU is unavailable/);
  }
});

test('GUI frame rejects malformed, duplicate, empty, and unknown URL parameters before runtime loading', async () => {
  const source = await readFile(new URL('../site/gui-frame.js', import.meta.url), 'utf8');
  const cases = [
    '&blr_app=',
    `&blr_app=${'A'.repeat(64)}`,
    `&blr_app=${'a'.repeat(63)}`,
    `&blr_app=${'a'.repeat(64)}&blr_app=${'b'.repeat(64)}`,
    '&unknown=1',
  ];
  for (const query of cases) {
    const status = { hidden: true, textContent: '' };
    const canvas = { getBoundingClientRect: () => ({ width: 320, height: 240 }), addEventListener() {} };
    const posted = [];
    let fetchCount = 0;
    const window = {
      parent: { postMessage(message) { posted.push(message); } },
      isSecureContext: true,
      crossOriginIsolated: true,
      devicePixelRatio: 1,
      addEventListener() {},
      dispatchEvent() {},
      dispatchEvent() {},
      matchMedia: () => ({ addEventListener() {}, removeEventListener() {} }),
    };
    const document = {
      querySelector(selector) { return selector === '#canvas' ? canvas : status; },
      createElement: () => ({}),
      head: { append() {} },
    };
    const search = `?run=test${query}`;
    const context = {
      window,
      document,
      navigator: { gpu: undefined },
      location: { origin: 'https://blr.test', href: `https://blr.test/gui-frame.html${search}`, search },
      URL,
      URLSearchParams,
      Event,
      SharedArrayBuffer,
      AbortController,
      ResizeObserver: undefined,
      crypto: { subtle: {} },
      DecompressionStream: class {},
      fetch: async () => { fetchCount += 1; throw new Error('fetch must not run'); },
      setTimeout,
      clearTimeout,
      requestAnimationFrame() {},
      console,
    };
    vm.runInNewContext(source, context, { filename: 'gui-frame.js' });
    await new Promise(resolve => setTimeout(resolve, 0));
    assert.equal(fetchCount, 0);
    assert.equal(status.hidden, false);
    assert.equal(status.textContent, 'Blender GUI failed: invalid GUI frame URL');
    assert.equal(posted.at(-1)?.type, 'error');
  }
});

test('GUI frame reports real response bytes, unpack work, and initialization progress', async () => {
  const source = await readFile(new URL('../site/gui-frame.js', import.meta.url), 'utf8');
  const loader = new TextEncoder().encode('gui loader');
  const wasm = new TextEncoder().encode('gui wasm');
  const compressed = gzipSync(wasm);
  const files = {};
  for (const [name, bytes] of [['blender.js', loader], ['blender.wasm.gz', compressed], ['blender.wasm', wasm]]) {
    files[name] = { size: bytes.byteLength, sha256: await digest(bytes) };
  }
  const manifest = new TextEncoder().encode(JSON.stringify({ files }));
  const posted = [];
  let resolveInitializationStarted;
  const initializationStarted = new Promise((resolve, reject) => {
    const timeout = setTimeout(() => reject(new Error('GUI frame did not report initialization start within 5 seconds')), 5000);
    resolveInitializationStarted = message => {
      clearTimeout(timeout);
      resolve(message);
    };
  });
  let script;
  const canvas = {
    addEventListener() {},
    getBoundingClientRect: () => ({ width: 320, height: 240 }),
  };
  const status = { hidden: true, textContent: '' };
  const window = {
    parent: {
      postMessage(message) {
        posted.push(message);
        if (message.type === 'progress' && message.progress?.phase === 'initialize' && message.progress.state === 'start') {
          resolveInitializationStarted(message);
        }
      },
    },
    isSecureContext: true,
    crossOriginIsolated: true,
    devicePixelRatio: 1,
    DecompressionStream,
    addEventListener() {},
    dispatchEvent() {},
    matchMedia: () => ({ addEventListener() {}, removeEventListener() {} }),
  };
  const document = {
    querySelector(selector) { return selector === '#canvas' ? canvas : status; },
    createElement: () => (script = {}),
    head: { append(value) { script = value; } },
  };
  const fetch = async url => {
    await new Promise(resolve => setImmediate(resolve));
    const pathname = new URL(url).pathname;
    const bytes = pathname.endsWith('/runtime/gui/manifest.json') ? manifest
      : pathname.endsWith('/runtime/gui/blender.js') ? loader
        : pathname.endsWith('/runtime/gui/blender.wasm.gz') ? compressed : null;
    if (!bytes) throw new Error(`unexpected fetch ${pathname}`);
    return new Response(bytes, { status: 200 });
  };
  const context = {
    window, document,
    location: { origin: 'https://blr.test', href: 'https://blr.test/site/gui-frame.html?run=test', search: '?run=test' },
    URL, URLSearchParams, Event, DOMException, SharedArrayBuffer,
    AbortController,
    navigator: { gpu: { requestAdapter: async () => ({}) } },
    crypto: webcrypto, DecompressionStream, Blob, Response, TextEncoder, TextDecoder, Uint8Array,
    fetch, btoa, setTimeout, clearTimeout, requestAnimationFrame() {}, console,
  };
  vm.runInNewContext(source, context, { filename: 'gui-frame.js' });
  await initializationStarted;
  assert.ok(script);
  assert.deepEqual(Array.from(window.Module.arguments), [
    '--factory-startup',
    '--gpu-backend', 'webgpu',
    '--env-system-datafiles', '/assets/5.2/datafiles',
    '--env-system-scripts', '/assets/5.2/scripts',
    '--python-expr', "import bpy; bpy.context.preferences.filepaths.file_preview_type = 'NONE'",
    '--python', '/assets/gui/session_driver.py',
  ]);
  const progress = posted.filter(message => message.type === 'progress').map(message => message.progress);
  const loaderFetch = progress.find(item => item.phase === 'fetch' && item.asset === 'blender.js' && item.state === 'complete');
  assert.equal(loaderFetch.loadedBytes, loader.byteLength);
  assert.equal(loaderFetch.totalBytes, loader.byteLength);
  const wasmFetch = progress.find(item => item.phase === 'fetch' && item.asset === 'blender.wasm.gz' && item.state === 'complete');
  assert.equal(wasmFetch.loadedBytes, compressed.byteLength);
  assert.equal(wasmFetch.totalBytes, compressed.byteLength);
  const unpack = progress.find(item => item.phase === 'unpack' && item.state === 'complete');
  assert.equal(unpack.loadedBytes, wasm.byteLength);
  assert.equal(unpack.totalBytes, wasm.byteLength);
  assert.ok(progress.some(item => item.phase === 'initialize' && item.state === 'start'));
  window.Module.onRuntimeInitialized();
  assert.ok(posted.some(message => message.type === 'progress'
    && message.progress.phase === 'initialize' && message.progress.state === 'complete'));
});
