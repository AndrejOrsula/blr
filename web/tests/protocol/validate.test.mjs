import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';
import { validateSceneCommands } from '../../site/protocol/validate.js';

const fixturePath = new URL('../../protocol/fixtures.json', import.meta.url);
const fixtures = JSON.parse(await readFile(fixturePath, 'utf8'));

function expand(commandText, repeat) {
  if (!repeat) return commandText;
  const first = commandText.indexOf(repeat.token);
  assert.notEqual(first, -1, 'repeat token exists');
  assert.equal(commandText.indexOf(repeat.token, first + repeat.token.length), -1, 'repeat token is unique');
  return commandText.slice(0, first) + repeat.token.repeat(repeat.count) + commandText.slice(first + repeat.token.length);
}

test('browser validator matches every shared raw-JSON acceptance fixture', () => {
  assert.equal(fixtures.schema, 'blr-scene-protocol-fixtures-v1');
  assert.ok(fixtures.cases.length >= 20);
  for (const fixture of fixtures.cases) {
    const rawText = expand(fixture.commandText, fixture.repeat);
    if (fixture.bridgeAccept) {
      assert.equal(validateSceneCommands(rawText), rawText, fixture.id);
    } else {
      assert.throws(() => validateSceneCommands(rawText), Error, fixture.id);
    }
    if (fixture.helper?.constructible) {
      assert.equal(fixture.helper.addAccept, fixture.bridgeAccept, fixture.id);
      assert.equal(typeof fixture.helper.expression, 'string', fixture.id);
    }
  }
});

// The shared fixture inventory preserves boundary cases both validators consume, including the
// spec's integer-lexeme and nesting-depth rules; a count floor alone lets one disappear unnoticed.
test('shared protocol fixtures cover the boundary inventory', () => {
  const required = {
    'valid-transform-boundaries': true,
    'invalid-location-above-transform-limit': false,
    'invalid-rotation-below-transform-limit': false,
    'invalid-scale-above-transform-limit': false,
    'invalid-zero-scale-component': false,
    'valid-color-boundaries': true,
    'invalid-color-above-one': false,
    'invalid-negative-color': false,
    'valid-dimension-upper-boundaries': true,
    'invalid-dimension-above-limit': false,
    'invalid-negative-dimension': false,
    'valid-cone-radius2-upper-boundary': true,
    'invalid-radius2-above-limit': false,
    'invalid-negative-radius2': false,
    'valid-count-boundaries': true,
    'invalid-low-count': false,
    'invalid-cylinder-count-above-limit': false,
    'invalid-torus-count-above-limit': false,
    'invalid-float-count': false,
    'invalid-exponent-count': false,
    'invalid-negative-exponent-count': false,
    'invalid-string-count': false,
    'invalid-json-depth-over-limit': false,
    'valid-torus-minor-below-major': true,
    'invalid-torus-equal-radii': false,
    'invalid-torus-minor-above-major': false,
    'invalid-unknown-kind': false,
    'invalid-kind-wrong-case': false,
  };
  const byId = new Map(fixtures.cases.map(fixture => [fixture.id, fixture]));
  assert.equal(byId.size, fixtures.cases.length, 'fixture ids are unique');
  for (const [id, bridgeAccept] of Object.entries(required)) {
    const fixture = byId.get(id);
    assert.ok(fixture, `shared fixture ${id} is present`);
    assert.equal(fixture.bridgeAccept, bridgeAccept, id);
    const rawText = expand(fixture.commandText, fixture.repeat);
    if (bridgeAccept) assert.equal(validateSceneCommands(rawText), rawText, id);
    else assert.throws(() => validateSceneCommands(rawText), Error, id);
  }
});

test('duplicate JSON keys reject even when escaped spellings are equal', () => {
  for (const rawText of [
    '{"schema":"blr-scene-commands-v1","schema":"blr-scene-commands-v1","objects":[]}',
    '{"schema":"blr-scene-commands-v1","\\u0073chema":"blr-scene-commands-v1","objects":[]}',
    '{"schema":"blr-scene-commands-v1","objects":[{"kind":"cube","name":"A","name":"A"}]}',
    '{"schema":"blr-scene-commands-v1","objects":[{"kind":"cube","name":"A","na\\u006de":"B"}]}',
  ]) assert.throws(() => validateSceneCommands(rawText), /duplicate JSON object field/);
});

test('browser preflight preserves native absent/null and numeric-token behavior', () => {
  assert.throws(() => validateSceneCommands('{"schema":"blr-scene-commands-v1","objects":[{"kind":"cube","name":"A","location":null}]}'));
  assert.throws(() => validateSceneCommands('{"schema":"blr-scene-commands-v1","objects":[{"kind":"cube","name":"A","color":null}]}'));
  assert.doesNotThrow(() => validateSceneCommands('{"schema":"blr-scene-commands-v1","objects":[{"kind":"cube","name":"A","size":null}]}'));
  assert.doesNotThrow(() => validateSceneCommands('{"schema":"blr-scene-commands-v1","objects":[{"kind":"uv_sphere","name":"A","segments":null}]}'));
  for (const token of ['3.0', '3e0', '-3', '4294967296']) {
    const rawText = `{"schema":"blr-scene-commands-v1","objects":[{"kind":"uv_sphere","name":"A","segments":${token}}]}`;
    assert.throws(() => validateSceneCommands(rawText), undefined, token);
  }
});

test('browser preflight enforces the cone top radius as a minimum feature', () => {
  const commands = (radius2, scale = '[1,1,1]') => `{"schema":"blr-scene-commands-v1","objects":[{"kind":"cone","name":"C","radius2":${radius2},"scale":${scale}}]}`;

  assert.throws(() => validateSceneCommands(commands('0.00005')), /effective minimum primitive feature/);
  assert.throws(() => validateSceneCommands(commands('0.0002', '[0.49,1,1]')), /effective minimum primitive feature/);
  assert.doesNotThrow(() => validateSceneCommands(commands('0')));
  assert.doesNotThrow(() => validateSceneCommands(commands('0.0001')));
  assert.doesNotThrow(() => validateSceneCommands(commands('0.0002', '[0.5,1,1]')));
});

test('browser preflight rejects unpaired surrogates and deeply nested JSON', () => {
  assert.throws(() => validateSceneCommands('{"schema":"blr-scene-commands-v1","objects":[{"kind":"cube","name":"\\ud800"}]}'));
  const nested = '['.repeat(130) + '0' + ']'.repeat(130);
  assert.throws(() => validateSceneCommands(nested));
});

test('browser preflight enforces command bytes before parsing', () => {
  assert.throws(() => validateSceneCommands(' '.repeat(256 * 1024 + 1)), /256 KiB/);
});

test('runtime frame and runner share the validator and output bounds', async () => {
  const frame = await readFile(new URL('../../site/runtime-frame.js', import.meta.url), 'utf8');
  const frameHtml = await readFile(new URL('../../site/runtime-frame.html', import.meta.url), 'utf8');
  const runner = await readFile(new URL('../../site/blender-runner.js', import.meta.url), 'utf8');
  assert.match(frame, /import \{ sceneProtocolLimits, validateSceneCommands \} from '\.\/protocol\/validate\.js';/);
  assert.match(runner, /import \{ validateSceneCommands \} from '\.\/protocol\/validate\.js';/);
  assert.match(frameHtml, /<script type="module" src="runtime-frame\.js"><\/script>/);
  assert.match(frame, /const MAX_OBJECTS = sceneProtocolLimits\.objects;/);
  assert.match(frame, /const MAX_VERTICES = sceneProtocolLimits\.vertices;/);
  assert.match(frame, /const MAX_TRIANGLES = sceneProtocolLimits\.triangles;/);
});
