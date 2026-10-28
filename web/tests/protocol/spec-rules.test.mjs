import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';
import { validateSceneCommands } from '../../site/protocol/validate.js';

// Every acceptance rule `web/protocol/spec.json` declares becomes accept and reject probes here,
// so the spec cannot document a rule the browser validator does not enforce. The bridge runs the
// same derivation in `spec_rules_match_bridge_acceptance_and_defaults`, which also checks that the
// defaults it resolves are the declared ones; the browser validator resolves no values to compare.
const spec = JSON.parse(await readFile(new URL('../../protocol/spec.json', import.meta.url), 'utf8'));
const { limits, defaults, fields, counts, bounds, rules } = spec;
const kinds = Object.keys(fields).filter(kind => kind !== 'common');
const parameters = kinds.flatMap(kind => fields[kind].map(field => `${kind}.${field}`));
const optionalCommon = fields.common.filter(field => !rules.required.includes(field));
const RAW = '"\u0000raw\u0000"';

// `raw` replaces the one RAW placeholder string with an exact JSON lexeme such as `16.0`.
function scene(objects, raw) {
  const text = JSON.stringify({ schema: spec.schema, objects }).replace(JSON.stringify('\u0000raw\u0000'), RAW);
  if (raw === undefined) return text;
  assert.equal(text.split(RAW).length, 2, 'one raw placeholder');
  return text.replace(RAW, raw);
}

// `levels` nested arrays; inside a root object field the innermost array sits at depth `levels`.
function nested(levels) {
  return `${'['.repeat(levels)}${']'.repeat(levels)}`;
}

function primitive(kind, extra = {}) {
  return { kind, name: 'A', ...extra };
}

function split(parameter) {
  const [kind, field] = parameter.split('.');
  return { kind, field };
}

function accepts(text) {
  try {
    assert.equal(validateSceneCommands(text), text);
    return true;
  } catch (error) {
    if (error instanceof assert.AssertionError) throw error;
    return false;
  }
}

function probes() {
  const out = [];
  const add = (id, accept, text) => out.push({ id, accept, text });
  const vectorAbs = limits[bounds.vector3.maximumAbs];
  const above = value => value + Math.abs(value) * 1e-7;

  for (const kind of kinds) add(`${kind}: defaults only`, true, scene([primitive(kind)]));
  for (const key of rules.document) {
    const document = { schema: spec.schema, objects: [] };
    delete document[key];
    add(`document without ${key}`, false, JSON.stringify(document));
  }
  add('document with an extra field', false, JSON.stringify({ schema: spec.schema, objects: [], extra: 1 }));
  add('document with another schema', false, JSON.stringify({ schema: `${spec.schema}x`, objects: [] }));
  for (const objects of [{}, 'cube', null, 1]) {
    add(`document objects ${JSON.stringify(objects)}`, false, JSON.stringify({ schema: spec.schema, objects }));
  }
  const cubes = count => Array.from({ length: count }, (_, index) => primitive('cube', { name: `A${index}` }));
  add('document at the object limit', true, scene(cubes(limits.objects)));
  add('document over the object limit', false, scene(cubes(limits.objects + 1)));
  add('duplicate object key', false, scene([primitive('cube')]).replace('"name":"A"', '"name":"A","name":"B"'));

  for (const field of rules.required) {
    const object = primitive('cube');
    delete object[field];
    add(`required ${field} omitted`, false, scene([object]));
    add(`required ${field} null`, false, scene([{ ...primitive('cube'), [field]: null }]));
  }
  for (const field of optionalCommon) {
    add(`common ${field} null rejects`, false, scene([primitive('cube', { [field]: null })]));
    add(`common ${field} default accepts`, true, scene([primitive('cube', { [field]: defaults[field] })]));
  }
  for (const parameter of parameters) {
    const { kind, field } = split(parameter);
    add(`${parameter} null selects the default`, true, scene([primitive(kind, { [field]: null })]));
    add(`${parameter} default accepts`, true, scene([primitive(kind, { [field]: defaults[parameter] })]));
    for (const other of kinds.filter(other => !fields[other].includes(field))) {
      add(`${parameter} unknown on ${other}`, false, scene([primitive(other, { [field]: null })]));
    }
  }
  add('unknown field', false, scene([primitive('cube', { extra: 1 })]));

  for (const kind of [1, 'nope', [], {}]) add(`kind ${JSON.stringify(kind)}`, false, scene([primitive(kind)]));
  const nameBytes = limits[rules.name.maximumUtf8Bytes];
  for (const [id, name, accept] of [
    ['number', 1, false], ['empty', '', !rules.name.nonEmpty], ['NUL', 'A\u0000', !rules.name.forbidNul],
    ['at the byte limit', 'a'.repeat(nameBytes), true], ['over the byte limit', 'a'.repeat(nameBytes + 1), false],
    ['multibyte at the byte limit', 'é'.repeat(nameBytes / 2), true],
    ['multibyte over the byte limit', `${'é'.repeat(nameBytes / 2)}a`, false],
  ]) add(`name ${id}`, accept, scene([primitive('cube', { name })]));
  add('duplicate names', !rules.name.unique, scene([primitive('cube'), primitive('plane')]));

  for (const [field, type] of Object.entries(rules.types).filter(([, type]) => type === 'vector3')) {
    for (const value of ['0', [0, 0], [1, 1, 1, 1], [1, '1', 1], [1, true, 1], [1, null, 1], { x: 1 }]) {
      add(`${field} ${JSON.stringify(value)}`, false, scene([primitive('cube', { [field]: value })]));
    }
    for (const axis of [0, 1, 2]) {
      const vector = [1, 1, 1];
      vector[axis] = vectorAbs;
      add(`${field}[${axis}] at +${type} bound`, true, scene([primitive('cube', { [field]: vector })]));
      vector[axis] = -vectorAbs;
      add(`${field}[${axis}] at -${type} bound`, true, scene([primitive('cube', { [field]: vector })]));
      vector[axis] = above(vectorAbs);
      add(`${field}[${axis}] above bound`, false, scene([primitive('cube', { [field]: vector })]));
      vector[axis] = '\u0000raw\u0000';
      add(`${field}[${axis}] overflow`, false, scene([primitive('cube', { [field]: vector })], '1e400'));
      vector[axis] = 0;
      add(`${field}[${axis}] zero`, !bounds[field]?.nonzero, scene([primitive('cube', { [field]: vector })]));
    }
  }

  assert.equal(rules.types.color, 'rgba');
  assert.equal(bounds.color.rounding, 'float32');
  for (const value of ['1', [1, 1, 1], [1, 1, 1, 1, 1], [1, 1, '1', 1], [1, 1, true, 1], [1, 1, null, 1]]) {
    add(`color ${JSON.stringify(value)}`, false, scene([primitive('cube', { color: value })]));
  }
  for (const channel of [0, 1, 2, 3]) {
    const color = [0.5, 0.5, 0.5, 0.5];
    for (const [id, value, accept] of [
      ['minimum', bounds.color.minimum, true], ['maximum', bounds.color.maximum, true],
      ['below', bounds.color.minimum - 1e-6, false], ['above', bounds.color.maximum + 1e-6, false],
      ['rounds to the maximum', bounds.color.maximum + 2 ** -25, true],
    ]) {
      color[channel] = value;
      add(`color[${channel}] ${id}`, accept, scene([primitive('cube', { color: [...color] })]));
    }
  }

  for (const parameter of parameters) {
    const { kind, field } = split(parameter);
    const object = value => primitive(kind, { [field]: value });
    if (Object.hasOwn(counts, parameter)) {
      assert.equal(rules.types.count, 'integer');
      const [minimum, maximum] = counts[parameter];
      for (const [id, value, accept] of [
        ['minimum', minimum, true], ['maximum', maximum, true],
        ['below minimum', minimum - 1, false], ['above maximum', maximum + 1, false],
      ]) add(`${parameter} ${id}`, accept, scene([object(value)]));
      // Every lexeme here denotes the in-range minimum or names no number, so acceptance follows
      // `rules.integerLexeme` alone.
      const integerLexeme = new RegExp(rules.integerLexeme);
      for (const lexeme of [
        `${minimum}`, `${minimum}.0`, `${minimum}e0`, `${minimum}E0`, `${minimum * 10}e-1`, `${minimum}.5`,
        JSON.stringify(String(minimum)),
      ]) {
        add(`${parameter} lexeme ${lexeme}`, integerLexeme.test(lexeme), scene([object('\u0000raw\u0000')], lexeme));
      }
      continue;
    }
    assert.equal(rules.types.dimension, 'number');
    const bound = bounds[parameter] ?? bounds.dimension;
    for (const value of ['1', true, [1]]) add(`${parameter} ${JSON.stringify(value)}`, false, scene([object(value)]));
    add(`${parameter} overflow`, false, scene([object('\u0000raw\u0000')], '1e400'));
    add(`${parameter} above maximum`, false, scene([object(above(bound.maximum))]));
    // A torus minor radius at the maximum cannot satisfy minor < major; the constraint probe covers it.
    if (parameter !== 'torus.minor_radius') add(`${parameter} maximum`, true, scene([object(bound.maximum)]));
    if (Object.hasOwn(bound, 'exclusiveMinimum')) {
      add(`${parameter} at the exclusive minimum`, false, scene([object(bound.exclusiveMinimum)]));
    } else {
      add(`${parameter} minimum`, true, scene([object(bound.minimum)]));
      add(`${parameter} below minimum`, false, scene([object(bound.minimum - 0.5)]));
    }
  }

  assert.deepEqual(spec.constraints, ['torus.minor_radius < torus.major_radius']);
  add('torus minor equal to major', false, scene([primitive('torus', { major_radius: 2, minor_radius: 2 })]));
  add('torus minor just below major', true, scene([primitive('torus', { major_radius: 2, minor_radius: 1.999 })]));
  add('torus minor default against a smaller major', false, scene([primitive('torus', { major_radius: defaults['torus.minor_radius'] })]));

  // No accepted document nests deeper than the schema, so both sides of the depth limit reject.
  const depth = rules.nesting.maximumDepth;
  for (const [id, levels] of [['at', depth], ['over', depth + 1]]) {
    add(`objects nested ${id} the JSON depth limit`, false, scene([]).replace('[]', nested(levels)));
  }
  return out;
}

test('spec rules name every field, parameter, default, count and bound exactly once', () => {
  assert.deepEqual(Object.keys(spec), ['schema', 'limits', 'defaults', 'fields', 'counts', 'bounds', 'constraints', 'rules']);
  assert.deepEqual(Object.keys(rules), [
    'document', 'required', 'unknownFields', 'duplicateKeys', 'nesting', 'types', 'integerLexeme', 'null', 'name',
  ]);
  assert.deepEqual(rules.document, ['schema', 'objects']);
  assert.ok(rules.required.every(field => fields.common.includes(field)));
  assert.equal(rules.unknownFields, 'reject');
  assert.equal(rules.duplicateKeys, 'reject');
  assert.deepEqual(rules.null, { common: 'reject', parameters: 'default' });
  assert.deepEqual(Object.keys(rules.types), [...fields.common, 'dimension', 'count']);
  assert.deepEqual(rules.types, {
    kind: 'kind', name: 'name', location: 'vector3', rotation: 'vector3', scale: 'vector3', color: 'rgba',
    dimension: 'number', count: 'integer',
  });
  assert.deepEqual(Object.keys(defaults), [...optionalCommon, ...parameters]);
  assert.ok(Object.keys(counts).every(parameter => parameters.includes(parameter)));
  for (const key of Object.keys(bounds)) {
    assert.ok(['dimension', 'vector3', ...optionalCommon].includes(key)
      || (parameters.includes(key) && !Object.hasOwn(counts, key)), `bounds.${key} names a dimension, type or field`);
  }
  assert.ok(Number.isFinite(limits[bounds.vector3.maximumAbs]), 'bounds.vector3.maximumAbs names a limit');
  assert.ok(Number.isSafeInteger(limits[rules.name.maximumUtf8Bytes]), 'rules.name.maximumUtf8Bytes names a limit');
  assert.deepEqual(rules.name, { nonEmpty: true, forbidNul: true, maximumUtf8Bytes: 'nameUtf8Bytes', unique: true });
  assert.deepEqual(rules.nesting, { rootDepth: 0, maximumDepth: 128 });
  assert.equal(rules.integerLexeme, '^(?:0|[1-9][0-9]*)$');
});

// Acceptance alone cannot show where the depth limit sits, because the schema also rejects deep
// documents. An unknown root field separates them: within the limit the scanner passes the text on
// to field validation; one level deeper the scanner rejects it as invalid JSON.
test('browser validator enforces the declared JSON nesting depth exactly', () => {
  assert.equal(rules.nesting.rootDepth, 0);
  const depth = rules.nesting.maximumDepth;
  const document = levels => `{"schema":${JSON.stringify(spec.schema)},"objects":[],"extra":${nested(levels)}}`;
  assert.throws(() => validateSceneCommands(document(depth)), /^Error: unsupported scene command field$/);
  assert.throws(() => validateSceneCommands(document(depth + 1)), /^Error: scene commands are not valid JSON$/);
  const object = levels => `${'{"a":'.repeat(levels)}0${'}'.repeat(levels)}`;
  assert.throws(() => validateSceneCommands(`{"schema":${JSON.stringify(spec.schema)},"objects":[],"extra":${object(depth - 1)}}`),
    /^Error: unsupported scene command field$/);
  assert.throws(() => validateSceneCommands(`{"schema":${JSON.stringify(spec.schema)},"objects":[],"extra":${object(depth)}}`),
    /^Error: scene commands are not valid JSON$/);
});

test('browser validator enforces every rule the spec declares', () => {
  const cases = probes();
  assert.ok(cases.length > 250, `${cases.length} spec probes`);
  assert.equal(new Set(cases.map(probe => probe.id)).size, cases.length, 'probe ids are unique');
  const wrong = cases.filter(probe => accepts(probe.text) !== probe.accept).map(probe => probe.id);
  assert.deepEqual(wrong, []);
});
