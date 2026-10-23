import assert from 'node:assert/strict';
import { readdir, readFile } from 'node:fs/promises';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const webRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');

// The vendored shim is minified (`}from"./fd.js"`), so a closure that needs whitespace
// before `from` stops at its index and leaves the modules the browser loads unhashed.
test('authoring receipt hashes every browser-wasi-shim module the harness loads', async () => {
  const receipt = JSON.parse(await readFile(path.join(webRoot, 'guest/libblr.build.json'), 'utf8'));
  const hashed = new Set(receipt.harness.files.map((file) => file.path));
  const dist = 'site/compiler/browser-wasi-shim/dist';
  const modules = (await readdir(path.join(webRoot, dist))).filter((name) => name.endsWith('.js'));
  assert.ok(modules.length >= 8, `expected the vendored shim modules, found ${modules.length}`);
  const missing = modules.map((name) => `web/${dist}/${name}`).filter((name) => !hashed.has(name));
  assert.deepEqual(missing, []);
});
