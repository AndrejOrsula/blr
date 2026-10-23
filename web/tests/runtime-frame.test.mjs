import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'node:test';
import vm from 'node:vm';
import { webcrypto } from 'node:crypto';
import { gzipSync } from 'node:zlib';

const hex = bytes => Array.from(bytes, byte => byte.toString(16).padStart(2, '0')).join('');
const digest = async bytes => hex(new Uint8Array(await webcrypto.subtle.digest('SHA-256', bytes)));

// The frame runs as a classic script in a VM context, so inline the production validator module in
// place of its one import. Its own export statement supplies both imported bindings unchanged.
const FRAME_VALIDATOR_IMPORT = "import { sceneProtocolLimits, validateSceneCommands } from './protocol/validate.js';";
const VALIDATOR_EXPORT = 'export { validateSceneCommands, LIMITS as sceneProtocolLimits };';
const validatorSource = await readFile(new URL('../site/protocol/validate.js', import.meta.url), 'utf8');

async function runtimeFrameSource(maxSceneOutput = 32 * 1024 * 1024) {
  const frame = await readFile(new URL('../site/runtime-frame.js', import.meta.url), 'utf8');
  assert.equal(frame.split(FRAME_VALIDATOR_IMPORT).length, 2, 'runtime frame imports the shared validator exactly once');
  assert.equal(validatorSource.split(VALIDATOR_EXPORT).length, 2, 'validator exports its public bindings exactly once');
  const validator = validatorSource.replace(VALIDATOR_EXPORT, () => 'return { validateSceneCommands, sceneProtocolLimits: LIMITS };');
  return frame.replace(FRAME_VALIDATOR_IMPORT, () => `const { sceneProtocolLimits, validateSceneCommands } = (() => {\n${validator}\n})();`)
    .replace('const MAX_SCENE_OUTPUT = 32 * 1024 * 1024;', `const MAX_SCENE_OUTPUT = ${maxSceneOutput};`);
}

async function startPythonRuntime(runId, query = '', expectRuntime = true, input = { language: 'python', source: 'pass' }, maxSceneOutput) {
  const source = await runtimeFrameSource(maxSceneOutput);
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
        data: { channel: 'blr-scene-v1', runId, type: 'run', ...input },
      }), 0);
    } },
    blrIsolationReady: Promise.resolve(),
    DecompressionStream,
    addEventListener(type, callback) { windowListeners.set(type, callback); },
    removeEventListener(type) { windowListeners.delete(type); },
  };
  const appended = [];
  const document = {
    querySelector: () => status,
    createElement: () => ({}),
    head: { append(script) { appended.push(script); } },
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
  return { window, status, messages, progress, fetched, appended };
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

test('headless frame rejects malformed Rust commands at the shared validator before runtime startup', async () => {
  const cases = [
    ['unknown-kind', '{"schema":"blr-scene-commands-v1","objects":[{"kind":"monkey","name":"A"}]}', 'invalid primitive command'],
    ['color-channel', '{"schema":"blr-scene-commands-v1","objects":[{"kind":"cube","name":"A","color":[1,1,1.5,1]}]}', 'invalid RGBA color'],
    ['duplicate-key', '{"schema":"blr-scene-commands-v1","objects":[{"kind":"cube","name":"A","na\\u006de":"B"}]}',
      'scene commands contain a duplicate JSON object field'],
    ['not-json', '{"schema":', 'scene commands are not valid JSON'],
  ];
  for (const [label, commandText, message] of cases) {
    const { window, status, messages, fetched, appended } = await startPythonRuntime(`bad-rust-${label}`, '', false, { language: 'rust', commandText });
    const deadline = Date.now() + 1000;
    while (!messages.some(item => item.type === 'error') && Date.now() < deadline) await new Promise(resolve => setTimeout(resolve, 5));
    assert.deepEqual(messages.filter(item => item.type === 'error').map(item => item.message), [message], label);
    assert.equal(status.textContent, `Blender runtime failed: ${message}`, label);
    assert.deepEqual(fetched, [], `${label}: no runtime asset was requested`);
    assert.deepEqual(appended, [], `${label}: no runtime loader was started`);
    assert.equal(window.Module, undefined, label);
  }
});

function pythonIdentity() {
  return {
    module: '_blr_browser_probe', origin: 'built-in', has_file: false, function_module: '_blr_browser_probe',
    blender_version: [5, 2, 2], python_version: '3.13.0', blender_build_hash: 'd13f752e3b9c', inventory_unchanged: true,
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

test('headless runtime accepts only its own result prefix', async () => {
  const cases = [
    ['python', { language: 'python', source: 'pass' }, '', 'BLR_BROWSER_SCENE_RESULT ', {
      scene: { schema: 'blr-scene-v1', objects: [] }, identity: pythonIdentity(),
    }],
    ['scene', { language: 'rust', commandText: '{"schema":"blr-scene-commands-v1","objects":[]}' }, '', 'BLR_BROWSER_PYTHON_RESULT ', {
      schema: 'blr-python-scene-v1', ok: true, scene: { schema: 'blr-scene-v1', objects: [] },
      lease_token: null, missing: [], stdout: '', stderr: '', traceback: null, identity: pythonIdentity(),
    }],
    ['cube', undefined, '&size=1', 'BLR_BROWSER_PYTHON_RESULT ', {
      schema: 'blr-python-scene-v1', ok: true, scene: { schema: 'blr-scene-v1', objects: [] },
      lease_token: null, missing: [], stdout: '', stderr: '', traceback: null, identity: pythonIdentity(),
    }],
  ];
  for (const [kind, input, query, prefix, record] of cases) {
    const { window, messages } = await startPythonRuntime(`wrong-result-prefix-${kind}`, query, true, input);
    window.Module.print(`${prefix}${JSON.stringify(record)}`);
    window.Module.onExit(0);
    assert.equal(messages.some(message => message.type === 'result'), false, kind);
    assert.deepEqual(messages.filter(message => message.type === 'error').map(message => message.message), [
      'Blender emitted a result for the wrong runtime mode',
    ], kind);
  }
});

test('headless Python result line budget includes JSON escaping for byte-bounded diagnostics', async () => {
  const { window, messages } = await startPythonRuntime('escaped-diagnostics', '', true, undefined, 1024);
  window.Module.onRuntimeInitialized();
  window.Module.print(`BLR_BROWSER_PYTHON_RESULT ${JSON.stringify({
    schema: 'blr-python-scene-v1', ok: false, scene: null, lease_token: null, missing: [],
    stdout: '\x01'.repeat(64 * 1024), stderr: '界'.repeat(21_845), traceback: null,
    identity: pythonIdentity(),
  })}`);
  window.Module.onExit(0);
  assert.deepEqual(messages.filter(message => message.type === 'error'), []);
  assert.equal(messages.findLast(message => message.type === 'result')?.stdout, '\x01'.repeat(64 * 1024));
});

test('headless Python success rejects non-null, absent, or malformed lease results', async () => {
  const cases = [
    ['non-null token', { lease_token: 'gui-only-token' }, 'successful headless Python result must not carry a GUI lease'],
    ['malformed token', { lease_token: 42 }, 'Python result envelope is malformed'],
    ['absent token', { omit: 'lease_token' }, 'Python result envelope is malformed'],
    ['missing objects', { missing: ['Unowned'] }, 'successful headless Python result must not carry a GUI lease'],
  ];
  for (const [label, change, expectedError] of cases) {
    const { window, status, messages } = await startPythonRuntime(`bad-${label.replaceAll(' ', '-')}`);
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
    assert.deepEqual(messages.filter(message => message.type === 'error').map(message => message.message), [expectedError], label);
    assert.equal(status.textContent, `Blender runtime failed: ${expectedError}`, label);
    assert.equal(messages.some(message => message.type === 'result'), false, label);
  }
});

test('headless runtime reports streamed bytes and indeterminate unpack/initialize work', async () => {
  const source = await runtimeFrameSource();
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
  // Startup fetches, inflates and hashes before appending the loader; wait for that, bounded.
  const scriptDeadline = Date.now() + 5000;
  while (!appendedScript && !messages.some(message => message.type === 'error') && Date.now() < scriptDeadline) {
    await new Promise(resolve => setTimeout(resolve, 5));
  }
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
  const source = await runtimeFrameSource();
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
  const moduleDeadline = Date.now() + 5000;
  while (!window.Module && Date.now() < moduleDeadline) await new Promise(resolve => setTimeout(resolve, 5));
  assert.ok(window.Module, JSON.stringify(messages));
  window.Module.onRuntimeInitialized();
  const traceback = '界'.repeat(400);
  window.Module.print(`BLR_BROWSER_PYTHON_RESULT ${JSON.stringify({
    schema: 'blr-python-scene-v1', ok: false, scene: null, lease_token: null, missing: [],
    stdout: '', stderr: '', traceback,
    identity: {
      module: '_blr_browser_probe', origin: 'built-in', has_file: false, function_module: '_blr_browser_probe',
      blender_version: [5, 2, 2], python_version: '3.13.0', blender_build_hash: 'd13f752e3b9c', inventory_unchanged: true,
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
