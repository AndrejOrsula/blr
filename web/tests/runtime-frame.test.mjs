import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'node:test';
import vm from 'node:vm';
import { webcrypto } from 'node:crypto';
import { gzipSync } from 'node:zlib';

const hex = bytes => Array.from(bytes, byte => byte.toString(16).padStart(2, '0')).join('');
const digest = async bytes => hex(new Uint8Array(await webcrypto.subtle.digest('SHA-256', bytes)));

async function startPythonRuntime(runId, query = '', expectRuntime = true) {
  const source = (await readFile(new URL('../site/runtime-frame.js', import.meta.url), 'utf8'))
    .replace("import { sceneProtocolLimits, validateSceneCommands } from './protocol/validate.js';", 'const sceneProtocolLimits = { objects: 64, vertices: 100000, triangles: 200000 }; const validateSceneCommands = value => value;');
  const loader = new TextEncoder().encode('loader');
  const wasm = new TextEncoder().encode('verified wasm payload');
  const compressed = gzipSync(wasm);
  const files = {};
  for (const [name, bytes] of [['blender.js', loader], ['blender.wasm.gz', compressed], ['blender.wasm', wasm]]) {
    files[name] = { size: bytes.byteLength, sha256: await digest(bytes) };
  }
  const manifest = new TextEncoder().encode(JSON.stringify({ files }));
  const progress = [];
  const messages = [];
  const fetched = [];
  const windowListeners = new Map();
  const status = { textContent: '' };
  const window = {
    parent: { postMessage(message) {
      messages.push(message);
      if (message.type === 'progress') progress.push(message.progress);
      if (message.type === 'ready') setTimeout(() => windowListeners.get('message')?.({
        source: window.parent,
        origin: 'https://blr.test',
        data: { channel: 'blr-scene-v1', runId, type: 'run', language: 'python', source: 'pass' },
      }), 0);
    } },
    blrIsolationReady: Promise.resolve(),
    DecompressionStream,
    addEventListener(type, callback) { windowListeners.set(type, callback); },
    removeEventListener(type) { windowListeners.delete(type); },
  };
  const document = {
    querySelector: () => status,
    createElement: () => ({}),
    head: { append() {} },
  };
  const fetch = async url => {
    const pathname = new URL(url).pathname;
    fetched.push(pathname);
    const bytes = pathname.endsWith('/runtime/manifest.json') ? manifest
      : pathname.endsWith('/runtime/blender.js') ? loader
        : pathname.endsWith('/runtime/blender.wasm.gz') ? compressed : null;
    if (!bytes) throw new Error(`unexpected fetch ${pathname}`);
    return new Response(bytes, { status: 200 });
  };
  const context = {
    window, document,
    location: { origin: 'https://blr.test', href: `https://blr.test/site/runtime-frame.html?run=${runId}${query}`, search: `?run=${runId}${query}` },
    URL, URLSearchParams, TextEncoder, TextDecoder, Uint8Array, Blob, Response, DecompressionStream,
    crypto: webcrypto, btoa, fetch, AbortController, setTimeout, clearTimeout,
    requestAnimationFrame() {}, console,
  };
  vm.runInNewContext(source, context, { filename: 'runtime-frame.js' });
  const deadline = Date.now() + (expectRuntime ? 1000 : 50);
  while (!window.Module && Date.now() < deadline) await new Promise(resolve => setTimeout(resolve, 10));
  if (expectRuntime) assert.ok(window.Module, JSON.stringify(messages));
  return { window, status, messages, progress, fetched };
}

test('headless frame accepts one application revision query before runtime startup', async () => {
  const revision = 'a'.repeat(64);
  const { window, messages, fetched } = await startPythonRuntime('revision', `&blr_app=${revision}`);
  assert.ok(window.Module);
  assert.ok(fetched.includes('/site/runtime/manifest.json'));
  assert.ok(messages.some(message => message.type === 'ready'));
});

test('headless frame rejects malformed, duplicate, empty, and unknown URL parameters before fetching', async () => {
  const cases = [
    ['&blr_app=', 'Blender runtime failed: invalid application revision'],
    [`&blr_app=${'A'.repeat(64)}`, 'Blender runtime failed: invalid application revision'],
    [`&blr_app=${'a'.repeat(63)}`, 'Blender runtime failed: invalid application revision'],
    [`&blr_app=${'a'.repeat(64)}&blr_app=${'b'.repeat(64)}`, 'Blender runtime failed: invalid application revision'],
    ['&unknown=1', 'Blender runtime failed: unsupported runtime URL parameter'],
  ];
  for (const [query, expectedStatus] of cases) {
    const { status, messages, fetched } = await startPythonRuntime('bad-revision', query, false);
    assert.equal(status.textContent, expectedStatus);
    assert.equal(fetched.length, 0);
    assert.ok(messages.some(message => message.type === 'error'));
  }
});

function pythonIdentity() {
  return {
    module: '_blr_browser_probe', origin: 'built-in', has_file: false, function_module: '_blr_browser_probe',
    blender_version: [5, 2, 0], python_version: '3.13.0', blender_build_hash: 'fbe6228777e7', inventory_unchanged: true,
  };
}

test('headless Python success accepts a null token and forwards the result', async () => {
  const { window, status, messages } = await startPythonRuntime('null-token');
  window.Module.onRuntimeInitialized();
  const record = {
    schema: 'blr-python-scene-v1', ok: true, scene: { schema: 'blr-scene-v1', objects: [] },
    lease_token: null, missing: [], stdout: 'success', stderr: '', traceback: null,
    identity: pythonIdentity(),
  };
  window.Module.print(`BLR_BROWSER_PYTHON_RESULT ${JSON.stringify(record)}`);
  window.Module.onExit(0);

  assert.deepEqual(messages.filter(message => message.type === 'error'), []);
  const result = messages.findLast(message => message.type === 'result');
  assert.ok(result, JSON.stringify(messages));
  assert.equal(result.ok, true);
  assert.equal(result.lease_token, null);
  assert.deepEqual(JSON.parse(JSON.stringify(result.scene)), { schema: 'blr-scene-v1', objects: [] });
  assert.equal(result.stdout, 'success');
  assert.equal(status.textContent, 'Blender demo complete');
});

test('headless Python success rejects non-null, absent, or malformed lease results', async () => {
  const cases = [
    ['non-null token', { lease_token: 'gui-only-token' }],
    ['malformed token', { lease_token: 42 }],
    ['absent token', { omit: 'lease_token' }],
    ['missing objects', { missing: ['Unowned'] }],
  ];
  for (const [label, change] of cases) {
    const { window, messages } = await startPythonRuntime(`bad-${label.replaceAll(' ', '-')}`);
    window.Module.onRuntimeInitialized();
    const record = {
      schema: 'blr-python-scene-v1', ok: true, scene: { schema: 'blr-scene-v1', objects: [] },
      lease_token: null, missing: [], stdout: '', stderr: '', traceback: null,
      identity: pythonIdentity(),
    };
    if (change.omit) delete record[change.omit];
    else Object.assign(record, change);
    window.Module.print(`BLR_BROWSER_PYTHON_RESULT ${JSON.stringify(record)}`);
    window.Module.onExit(0);
    assert.ok(messages.some(message => message.type === 'error'), `${label}: ${JSON.stringify(messages)}`);
    assert.equal(messages.some(message => message.type === 'result'), false, label);
  }
});

test('headless runtime reports streamed bytes and indeterminate unpack/initialize work', async () => {
  const source = (await readFile(new URL('../site/runtime-frame.js', import.meta.url), 'utf8'))
    .replace("import { sceneProtocolLimits, validateSceneCommands } from './protocol/validate.js';", 'const sceneProtocolLimits = { objects: 64, vertices: 100000, triangles: 200000 }; const validateSceneCommands = value => value;');
  const loader = new TextEncoder().encode('loader');
  const wasm = new TextEncoder().encode('verified wasm payload');
  const compressed = gzipSync(wasm);
  const files = {};
  for (const [name, bytes] of [['blender.js', loader], ['blender.wasm.gz', compressed], ['blender.wasm', wasm]]) {
    files[name] = { size: bytes.byteLength, sha256: await digest(bytes) };
  }
  const manifest = new TextEncoder().encode(JSON.stringify({ files }));
  const progress = [];
  const messages = [];
  const windowListeners = new Map();
  const status = { textContent: '' };
  let appendedScript;
  const window = {
    parent: { postMessage(message) {
      messages.push(message);
      if (message.type === 'progress') progress.push(message.progress);
      if (message.type === 'ready') setTimeout(() => windowListeners.get('message')?.({
        source: window.parent,
        origin: 'https://blr.test',
        data: { channel: 'blr-scene-v1', runId: 'test', type: 'run', language: 'rust', commandText: '{"schema":"blr-scene-commands-v1","objects":[]}' },
      }), 0);
    } },
    blrIsolationReady: Promise.resolve(),
    DecompressionStream,
    addEventListener(type, callback) { windowListeners.set(type, callback); },
    removeEventListener(type) { windowListeners.delete(type); },
  };
  const document = {
    querySelector: () => status,
    createElement: () => ({}),
    head: { append(script) { appendedScript = script; } },
  };
  const fetch = async url => {
    const pathname = new URL(url).pathname;
    const bytes = pathname.endsWith('/runtime/manifest.json') ? manifest
      : pathname.endsWith('/runtime/blender.js') ? loader
        : pathname.endsWith('/runtime/blender.wasm.gz') ? compressed : null;
    if (!bytes) throw new Error(`unexpected fetch ${pathname}`);
    return new Response(bytes, { status: 200 });
  };
  const context = {
    window,
    document,
    location: { origin: 'https://blr.test', href: 'https://blr.test/site/runtime-frame.html?run=test', search: '?run=test' },
    URL,
    URLSearchParams,
    TextEncoder,
    TextDecoder,
    Uint8Array,
    AbortController,
    Blob,
    Response,
    DecompressionStream,
    crypto: webcrypto,
    btoa,
    fetch,
    setTimeout,
    clearTimeout,
    requestAnimationFrame() {},
    console,
  };
  vm.runInNewContext(source, context, { filename: 'runtime-frame.js' });
  await new Promise(resolve => setTimeout(resolve, 30));
  assert.deepEqual(messages.filter(message => message.type === 'error'), []);
  assert.ok(appendedScript, JSON.stringify(messages));
  const manifestProgress = progress.find(item => item.asset === 'runtime/manifest.json' && item.state === 'update');
  assert.equal(manifestProgress.totalBytes, null);
  const loaderComplete = progress.find(item => item.phase === 'fetch' && item.asset === 'blender.js' && item.state === 'complete');
  assert.equal(loaderComplete.loadedBytes, loader.byteLength);
  assert.equal(loaderComplete.totalBytes, loader.byteLength);
  const gzipComplete = progress.find(item => item.phase === 'fetch' && item.asset === 'blender.wasm.gz' && item.state === 'complete');
  assert.equal(gzipComplete.loadedBytes, compressed.byteLength);
  assert.equal(gzipComplete.totalBytes, compressed.byteLength);
  const unpackComplete = progress.find(item => item.phase === 'unpack' && item.state === 'complete');
  assert.equal(unpackComplete.loadedBytes, wasm.byteLength);
  assert.equal(unpackComplete.totalBytes, wasm.byteLength);
  assert.ok(progress.some(item => item.phase === 'verify' && item.asset === 'blender.wasm' && item.state === 'complete'));
  assert.ok(progress.some(item => item.phase === 'initialize' && item.state === 'start'));
  window.Module.onRuntimeInitialized();
  assert.ok(progress.some(item => item.phase === 'initialize' && item.state === 'complete'));
  assert.ok(progress.some(item => item.phase === 'execute' && item.state === 'start'));
  assert.equal(status.textContent, 'running Blender 5.2');
});

test('headless Python failure reports bounded Unicode traceback and truthful status', async () => {
  const source = (await readFile(new URL('../site/runtime-frame.js', import.meta.url), 'utf8'))
    .replace("import { sceneProtocolLimits, validateSceneCommands } from './protocol/validate.js';", 'const sceneProtocolLimits = { objects: 64, vertices: 100000, triangles: 200000 }; const validateSceneCommands = value => value;');
  const loader = new TextEncoder().encode('loader');
  const wasm = new TextEncoder().encode('verified wasm payload');
  const compressed = gzipSync(wasm);
  const files = {};
  for (const [name, bytes] of [['blender.js', loader], ['blender.wasm.gz', compressed], ['blender.wasm', wasm]]) {
    files[name] = { size: bytes.byteLength, sha256: await digest(bytes) };
  }
  const manifest = new TextEncoder().encode(JSON.stringify({ files }));
  const progress = [];
  const messages = [];
  const windowListeners = new Map();
  const status = { textContent: '' };
  const window = {
    parent: { postMessage(message) {
      messages.push(message);
      if (message.type === 'progress') progress.push(message.progress);
      if (message.type === 'ready') setTimeout(() => windowListeners.get('message')?.({
        source: window.parent,
        origin: 'https://blr.test',
        data: { channel: 'blr-scene-v1', runId: 'unicode', type: 'run', language: 'python', source: 'raise ValueError("界")' },
      }), 0);
    } },
    blrIsolationReady: Promise.resolve(),
    DecompressionStream,
    addEventListener(type, callback) { windowListeners.set(type, callback); },
    removeEventListener(type) { windowListeners.delete(type); },
  };
  const document = {
    querySelector: () => status,
    createElement: () => ({}),
    head: { append() {} },
  };
  const fetch = async url => {
    const pathname = new URL(url).pathname;
    const bytes = pathname.endsWith('/runtime/manifest.json') ? manifest
      : pathname.endsWith('/runtime/blender.js') ? loader
        : pathname.endsWith('/runtime/blender.wasm.gz') ? compressed : null;
    if (!bytes) throw new Error(`unexpected fetch ${pathname}`);
    return new Response(bytes, { status: 200 });
  };
  const context = {
    window, document,
    location: { origin: 'https://blr.test', href: 'https://blr.test/site/runtime-frame.html?run=unicode', search: '?run=unicode' },
    URL, URLSearchParams, TextEncoder, TextDecoder, Uint8Array, Blob, Response, DecompressionStream,
    crypto: webcrypto, btoa, fetch, AbortController, setTimeout, clearTimeout,
    requestAnimationFrame() {}, console,
  };
  vm.runInNewContext(source, context, { filename: 'runtime-frame.js' });
  await new Promise(resolve => setTimeout(resolve, 30));
  assert.ok(window.Module, JSON.stringify(messages));
  window.Module.onRuntimeInitialized();
  const traceback = '界'.repeat(400);
  window.Module.print(`BLR_BROWSER_PYTHON_RESULT ${JSON.stringify({
    schema: 'blr-python-scene-v1', ok: false, scene: null, lease_token: null, missing: [],
    stdout: '', stderr: '', traceback,
    identity: {
      module: '_blr_browser_probe', origin: 'built-in', has_file: false, function_module: '_blr_browser_probe',
      blender_version: [5, 2, 0], python_version: '3.13.0', blender_build_hash: 'fbe6228777e7', inventory_unchanged: true,
    },
  })}`);
  window.Module.onExit(0);
  const executeFailure = progress.find(item => item.phase === 'execute' && item.state === 'error');
  assert.ok(executeFailure);
  assert.ok(new TextEncoder().encode(executeFailure.error).byteLength <= 512);
  assert.equal(status.textContent, 'Python execution failed');
  assert.equal(messages.at(-1)?.type, 'result');
  assert.equal(messages.at(-1)?.ok, false);
});
