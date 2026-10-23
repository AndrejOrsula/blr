import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';

// Emscripten reads only the Module keys named by -sINCOMING_MODULE_JS_API and silently ignores the
// rest; 6.0.13 dropped wasmBinary from the default list, so each frame's keys are pinned exactly.
const webRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const read = (relative) => readFile(path.join(webRoot, relative), 'utf8');

function frameModuleKeys(source) {
  const start = source.indexOf('    window.Module = {\n');
  assert.notEqual(start, -1, 'frame must assign one window.Module object literal');
  const end = source.indexOf('\n    };\n', start);
  assert.notEqual(end, -1, 'frame Module object literal must close');
  return [...source.slice(start, end).matchAll(/^ {6}([A-Za-z]+)\b/gm)].map((match) => match[1]).sort();
}

function declaredKeys(source) {
  const values = [...source.matchAll(/-sINCOMING_MODULE_JS_API=([A-Za-z,]+)/g)].map((match) => match[1]);
  assert.equal(values.length, 1, 'recipe must declare INCOMING_MODULE_JS_API exactly once');
  const keys = values[0].split(',');
  assert.deepEqual(keys, [...keys].sort(), 'declared keys must stay sorted');
  return keys;
}

for (const [frame, recipes] of [
  ['site/runtime-frame.js', ['runtime/configure-blender.sh', 'runtime/build-blender.sh']],
  ['site/gui-frame.js', ['runtime/gui/configure-gui.sh', 'runtime/gui/verify-toolchain.py']],
]) {
  test(`${frame} supplies exactly the Module keys its runtime link accepts`, async () => {
    const keys = frameModuleKeys(await read(frame));
    assert.ok(keys.includes('wasmBinary'), 'frame must pass the verified decompressed Wasm');
    for (const recipe of recipes) assert.deepEqual(declaredKeys(await read(recipe)), keys, recipe);
  });
}
