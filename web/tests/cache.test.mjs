import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { runInNewContext } from 'node:vm';
import { mkdtemp, mkdir, readFile, rm, symlink, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import test from 'node:test';
import { generatedPins } from '../build/cache-pins.mjs';
import { ensureSafeDirectory } from '../build/lib.mjs';

function fixture() {
  const runtime = {
    'blender.js': { size: 10, sha256: '1'.repeat(64) },
    'blender.wasm': { size: 40, sha256: '2'.repeat(64) },
    'blender.wasm.gz': { size: 20, sha256: '3'.repeat(64) },
  };
  const manifest = {
    schema: 'blr-rust-compiler-assets-v1',
    assets: [{ file: 'compiler/assets/rustc.wasm.br', bytes: 30, sha256: '4'.repeat(64) }],
  };
  const lock = {
    inputs: { runtime },
    files: [{ target: 'compiler/cache-manifest.json', size: 5, sha256: '5'.repeat(64) },
      { target: 'compiler/assets/rustc.wasm.br', size: 30, sha256: '4'.repeat(64) }],
    cache: {
      maxRuntimeBytes: 100,
      maxCompilerBytes: 100,
      compilerManifest: { path: 'compiler/cache-manifest.json', size: 5, sha256: '5'.repeat(64) },
      compilerAssets: [
        { path: 'compiler/cache-manifest.json', size: 5, sha256: '5'.repeat(64) },
        { path: 'compiler/assets/rustc.wasm.br', size: 30, sha256: '4'.repeat(64) },
      ],
    },
  };
  return { lock, manifest };
}

test('generates finite service-worker lists from lock and compiler manifest', async () => {
  const { lock, manifest } = fixture();
  const generated = generatedPins(lock, manifest);
  assert.match(generated, /\$\{scopePath\}runtime\/blender\.js/);
  assert.match(generated, /\$\{scopePath\}runtime\/blender\.wasm\.gz/);
  assert.match(generated, /\$\{scopePath\}compiler\/cache-manifest\.json/);
  assert.match(generated, /\$\{scopePath\}compiler\/assets\/rustc\.wasm\.br/);
  assert.match(generated, /const maxRuntimeCacheBytes = 100;/);
  assert.match(generated, /const maxCompilerCacheBytes = 100;/);
  const template = await readFile(path.resolve(import.meta.dirname, '../site/coi-serviceworker.js'), 'utf8');
  assert.equal((template.match(/BLR_ASSET_PINS_BEGIN/g) ?? []).length, 1);
  assert.equal((template.match(/BLR_ASSET_PINS_END/g) ?? []).length, 1);
  assert.doesNotMatch(template, /sha256: "[a-f0-9]{64}"/);
});

test('fails on cache pin drift, unlisted assets, and budget overflow', () => {
  const { lock, manifest } = fixture();
  lock.cache.compilerAssets[1].sha256 = '0'.repeat(64);
  assert.throws(() => generatedPins(lock, manifest), /pins differ/);
  const second = fixture();
  second.lock.cache.maxCompilerBytes = 20;
  assert.throws(() => generatedPins(second.lock, second.manifest), /exceed configured byte budget/);
  const third = fixture();
  third.lock.files.pop();
  assert.throws(() => generatedPins(third.lock, third.manifest), /absent from artifact allowlist/);
});

test('service worker evicts corrupt runtime and compiler cache hits and refetches pinned bytes', async (t) => {
  const digest = (bytes) => createHash('sha256').update(bytes).digest('hex');
  const runtimeBytes = Buffer.from('runtime-pinned');
  const compilerBytes = Buffer.from('compiler-pinned');
  const runtimeAsset = { size: runtimeBytes.length, sha256: digest(runtimeBytes) };
  const compilerAsset = { file: 'compiler/cache-manifest.json', bytes: compilerBytes.length, sha256: digest(compilerBytes) };
  const compilerManifest = { assets: [] };
  const lock = {
    inputs: { runtime: { 'blender.js': runtimeAsset, 'blender.wasm.gz': runtimeAsset } },
    files: [{ target: compilerAsset.file, size: compilerAsset.bytes, sha256: compilerAsset.sha256 }],
    cache: {
      maxRuntimeBytes: 1024,
      maxCompilerBytes: 1024,
      compilerManifest: { path: compilerAsset.file, size: compilerAsset.bytes, sha256: compilerAsset.sha256 },
      compilerAssets: [{ path: compilerAsset.file, size: compilerAsset.bytes, sha256: compilerAsset.sha256 }],
    },
  };
  const pins = generatedPins(lock, compilerManifest);
  const template = await readFile(path.resolve(import.meta.dirname, '../site/coi-serviceworker.js'), 'utf8');
  const workerSource = template.replace(/\/\* BLR_ASSET_PINS_BEGIN \*\/[\s\S]*?\/\* BLR_ASSET_PINS_END \*\//, pins);
  const origin = 'https://example.test';
  const scope = `${origin}/blr/`;
  const cacheContents = new Map();
  const makeCache = (name) => {
    const contents = cacheContents.get(name) ?? new Map();
    cacheContents.set(name, contents);
    return {
      async keys() { return [...contents.keys()].map((url) => new Request(url)); },
      async match(key) { return contents.get(typeof key === 'string' ? key : key.url)?.clone(); },
      async delete(key) { return contents.delete(typeof key === 'string' ? key : key.url); },
      async put(key, response) { contents.set(typeof key === 'string' ? key : key.url, response.clone()); },
    };
  };
  const cacheObjects = new Map();
  const caches = { async open(name) {
    if (!cacheObjects.has(name)) cacheObjects.set(name, makeCache(name));
    return cacheObjects.get(name);
  } };
  const events = new Map();
  const self = {
    registration: { scope },
    location: { origin },
    addEventListener(name, callback) { events.set(name, callback); },
    skipWaiting: async () => {},
    clients: { claim: async () => {} },
  };
  let networkCalls = 0;
  const fetchStub = async (request) => {
    networkCalls += 1;
    const body = new URL(request.url).pathname.endsWith('blender.js') ? runtimeBytes : compilerBytes;
    return new Response(body, { headers: { 'content-length': String(body.length) } });
  };
  runInNewContext(workerSource, {
    self, caches, fetch: fetchStub, crypto: globalThis.crypto, URL, Headers, Request, Response,
    Uint8Array, Set, Map,
  });

  async function request(url) {
    let responsePromise;
    const pending = [];
    events.get('fetch')({
      request: new Request(url),
      respondWith(value) { responsePromise = value; },
      waitUntil(value) { pending.push(value); },
    });
    let timeout;
    try {
      const response = await Promise.race([
        responsePromise,
        new Promise((_, reject) => { timeout = setTimeout(() => reject(new Error('service worker request timed out')), 2000); }),
      ]);
      await Promise.all(pending);
      return response;
    } finally {
      clearTimeout(timeout);
    }
  }

  const runtimeUrl = `${origin}/blr/runtime/blender.js?v=${runtimeAsset.sha256}`;
  const compilerUrl = `${origin}/blr/${compilerAsset.file}`;
  const compilerCacheUrl = `${compilerUrl}?v=${compilerAsset.sha256}`;
  cacheContents.set('blr-runtime-assets:/blr/', new Map([[runtimeUrl, new Response('x'.repeat(runtimeBytes.length))]]));
  cacheContents.set('blr-compiler-assets:/blr/', new Map([[compilerCacheUrl, new Response('x'.repeat(compilerBytes.length))]]));
  assert.equal(await (await request(runtimeUrl)).text(), runtimeBytes.toString());
  assert.equal(await (await cacheObjects.get('blr-runtime-assets:/blr/').match(runtimeUrl)).text(), runtimeBytes.toString());
  assert.equal(await (await request(compilerUrl)).text(), compilerBytes.toString());
  assert.equal(networkCalls, 2);
  assert.equal(await (await cacheObjects.get('blr-compiler-assets:/blr/').match(compilerCacheUrl)).text(), compilerBytes.toString());
});

test('rejects nested cache roots redirected through symlinks', async (t) => {
  const root = await mkdtemp(path.join(os.tmpdir(), 'blr-cache-path-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const cache = path.join(root, 'cache');
  const outside = path.join(root, 'outside');
  await mkdir(cache);
  await mkdir(outside);
  await symlink(outside, path.join(cache, 'nested'));
  await assert.rejects(ensureSafeDirectory(cache, 'nested/assets'), /cache path is not a real directory/);
  assert.deepEqual(await import('node:fs/promises').then(({ readdir }) => readdir(outside)), []);
});

test('acquisition rejects aggregate over-budget pins before network access', async (t) => {
  const root = await mkdtemp(path.join(os.tmpdir(), 'blr-acquire-budget-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const lock = path.join(root, 'assets.lock.json');
  const downloads = [0, 1].map((index) => ({
    path: `assets/${index}.bin`, url: `https://assets.invalid/${index}.bin`,
    size: 60, sha256: 'a'.repeat(64),
  }));
  await writeFile(lock, JSON.stringify({ schema: 'blr-web-assets-v1', cache: { maxCompilerBytes: 100 }, downloads }));
  const acquire = path.resolve(import.meta.dirname, '../build/acquire.mjs');
  const result = spawnSync(process.execPath, [acquire, '--lock', lock, '--cache-root', path.join(root, 'cache')], { encoding: 'utf8' });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /exceed configured cache byte budget/);
});
