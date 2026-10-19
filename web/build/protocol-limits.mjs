#!/usr/bin/env node
// Generates the browser scene-protocol limit constants from `web/protocol/spec.json` into a marked
// region of each consumer. The generator owns only the lines between the exact begin and end
// marker lines; surrounding code keeps its hand-written identifiers and transport caps.
//
//   node web/build/protocol-limits.mjs --write   rewrite stale regions
//   node web/build/protocol-limits.mjs --check   report stale or malformed regions; never writes
//
// `--root DIR` selects another repository root (used by the tests). Output is byte-stable:
// integers of five or more digits use `_` thousands separators in every language.
import { readFile, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

export const SPEC_PATH = 'web/protocol/spec.json';
export const BEGIN_MARKER = 'BEGIN GENERATED: protocol limits from web/protocol/spec.json (web/build/protocol-limits.mjs)';
export const END_MARKER = 'END GENERATED: protocol limits';

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const IDENTIFIER = /^[a-z][a-z0-9_]*$/;
const INTEGER_LIMITS = ['commandBytes', 'objects', 'vertices', 'triangles', 'transformAbs', 'worldAbs', 'nameUtf8Bytes'];

function fail(message) {
  throw new Error(message);
}

function plainObject(value, label) {
  if (!value || typeof value !== 'object' || Array.isArray(value)) fail(`${SPEC_PATH}: ${label} must be an object`);
  return value;
}

function nameList(value, label) {
  if (!Array.isArray(value) || value.length === 0
    || !value.every(name => typeof name === 'string' && IDENTIFIER.test(name))
    || new Set(value).size !== value.length) {
    fail(`${SPEC_PATH}: ${label} must be a non-empty list of unique lowercase field names`);
  }
  return value;
}

/** Validates the parts of the spec this generator emits and returns them in spec order. */
export function protocolLimits(spec) {
  plainObject(spec, 'the document');
  if (spec.schema !== 'blr-scene-commands-v1') fail(`${SPEC_PATH}: unexpected schema ${JSON.stringify(spec.schema)}`);
  const limits = plainObject(spec.limits, 'limits');
  for (const [key, value] of Object.entries(limits)) {
    if (!/^[a-z][A-Za-z0-9]*$/.test(key)) fail(`${SPEC_PATH}: limits.${key} is not a supported identifier`);
    if (typeof value !== 'number' || !Number.isFinite(value) || value <= 0) {
      fail(`${SPEC_PATH}: limits.${key} must be a finite positive number`);
    }
  }
  for (const key of INTEGER_LIMITS) {
    if (!Number.isSafeInteger(limits[key])) fail(`${SPEC_PATH}: limits.${key} must be a positive safe integer`);
  }
  const fields = plainObject(spec.fields, 'fields');
  const common = nameList(fields.common, 'fields.common');
  const kinds = Object.keys(fields).filter(kind => kind !== 'common');
  if (kinds.length === 0) fail(`${SPEC_PATH}: fields must name at least one primitive kind`);
  const kindFields = kinds.map(kind => {
    if (!IDENTIFIER.test(kind)) fail(`${SPEC_PATH}: fields.${kind} is not a supported kind name`);
    const names = nameList(fields[kind], `fields.${kind}`);
    if (names.some(name => common.includes(name))) fail(`${SPEC_PATH}: fields.${kind} repeats a common field`);
    return [kind, names];
  });
  return { limits: Object.entries(limits), common, kindFields };
}

function formatNumber(value) {
  if (Number.isSafeInteger(value)) {
    const digits = String(value);
    return value >= 10_000 ? digits.replace(/\B(?=(\d{3})+$)/g, '_') : digits;
  }
  const text = String(value);
  if (!/^[0-9]+\.[0-9]+$/.test(text)) fail(`${SPEC_PATH}: ${text} has no stable decimal form`);
  return text;
}

function limit(spec, key) {
  return formatNumber(protocolLimits(spec).limits.find(([name]) => name === key)[1]);
}

const quoteList = names => names.map(name => `'${name}'`).join(', ');

/** Every generated region, keyed by consumer path, with that file's existing identifiers. */
export const TARGETS = Object.freeze([
  {
    file: 'web/site/protocol/validate.js',
    comment: '//',
    render(spec) {
      const { limits, common, kindFields } = protocolLimits(spec);
      return [
        'const LIMITS = Object.freeze({',
        ...limits.map(([key, value]) => `  ${key}: ${formatNumber(value)},`),
        '});',
        `const COMMON_FIELDS = new Set([${quoteList(common)}]);`,
        'const KIND_FIELDS = Object.freeze({',
        ...kindFields.map(([kind, names]) => `  ${kind}: new Set([${quoteList(names)}]),`),
        '});',
      ];
    },
  },
  {
    file: 'web/site/app.js',
    comment: '//',
    render: spec => [`const MAX_COMMAND_BYTES = ${limit(spec, 'commandBytes')};`],
  },
  {
    file: 'web/site/gui-transport.js',
    comment: '//',
    render: spec => [
      `const MAX_COMMAND_BYTES = ${limit(spec, 'commandBytes')};`,
      `const MAX_OBJECTS = ${limit(spec, 'objects')};`,
      `const MAX_VERTICES = ${limit(spec, 'vertices')};`,
      `const MAX_TRIANGLES = ${limit(spec, 'triangles')};`,
    ],
  },
  {
    file: 'web/site/blender-runner.js',
    comment: '//',
    render: spec => [
      `const MAX_OBJECTS = ${limit(spec, 'objects')};`,
      `const MAX_VERTICES = ${limit(spec, 'vertices')};`,
      `const MAX_TRIANGLES = ${limit(spec, 'triangles')};`,
    ],
  },
  {
    file: 'web/site/scene-viewer.js',
    comment: '//',
    render: spec => [
      `const MAX_OBJECTS = ${limit(spec, 'objects')};`,
      `const MAX_VERTICES = ${limit(spec, 'vertices')};`,
      `const MAX_TRIANGLES = ${limit(spec, 'triangles')};`,
      `const MAX_COORDINATE = ${limit(spec, 'worldAbs')};`,
    ],
  },
  {
    file: 'web/guest/blr_demo.rs',
    comment: '//',
    render: spec => [
      `const MAX_TEXT_BYTES: usize = ${limit(spec, 'commandBytes')};`,
      `const MAX_OBJECTS: usize = ${limit(spec, 'objects')};`,
      `const MAX_VERTICES: usize = ${limit(spec, 'vertices')};`,
      `const MAX_TRIANGLES: usize = ${limit(spec, 'triangles')};`,
    ],
  },
  {
    file: 'web/bridge/src/lib.rs',
    comment: '//',
    render: spec => [
      `const MAX_SCENE_TEXT: usize = ${limit(spec, 'commandBytes')};`,
      `const MAX_SCENE_OBJECTS: usize = ${limit(spec, 'objects')};`,
      `const MAX_SCENE_VERTICES: usize = ${limit(spec, 'vertices')};`,
      `const MAX_SCENE_TRIANGLES: usize = ${limit(spec, 'triangles')};`,
    ],
  },
  {
    file: 'web/guest/tests/check_examples.py',
    comment: '#',
    render: spec => [
      `LIMITS = {"text": ${limit(spec, 'commandBytes')}, "objects": ${limit(spec, 'objects')}, `
        + `"vertices": ${limit(spec, 'vertices')}, "triangles": ${limit(spec, 'triangles')}}`,
    ],
  },
  {
    file: 'web/runtime/gui/session_driver.py',
    comment: '#',
    render: spec => [
      `MAX_COMMAND_BYTES = ${limit(spec, 'commandBytes')}`,
      `MAX_OBJECTS = ${limit(spec, 'objects')}`,
    ],
  },
]);

/**
 * Replaces the lines between one exact begin marker and one exact end marker. Missing,
 * duplicated, reordered or altered marker lines are errors naming `label`.
 */
export function rewriteRegion(text, comment, lines, label) {
  if (text.includes('\r')) fail(`${label}: carriage returns are not supported in generated files`);
  const begin = `${comment} ${BEGIN_MARKER}`;
  const end = `${comment} ${END_MARKER}`;
  const fileLines = text.split('\n');
  const positions = marker => fileLines.flatMap((line, index) => (line === marker ? [index] : []));
  const begins = positions(begin);
  const ends = positions(end);
  const altered = fileLines.findIndex((line, index) => (line.includes(BEGIN_MARKER) && !begins.includes(index))
    || (line.includes(END_MARKER) && !ends.includes(index)));
  if (altered !== -1) fail(`${label}:${altered + 1}: generated-region marker must be exactly ${JSON.stringify(begin)} or ${JSON.stringify(end)}`);
  if (begins.length !== 1) fail(`${label}: expected exactly one begin marker, found ${begins.length}`);
  if (ends.length !== 1) fail(`${label}: expected exactly one end marker, found ${ends.length}`);
  if (ends[0] < begins[0]) fail(`${label}: end marker precedes begin marker`);
  return [...fileLines.slice(0, begins[0] + 1), ...lines, ...fileLines.slice(ends[0])].join('\n');
}

/** Checks or rewrites every target. Nothing is written when any target is malformed. */
export async function syncProtocolLimits({ root = REPO_ROOT, write = false } = {}) {
  const spec = JSON.parse(await readFile(path.join(root, SPEC_PATH), 'utf8'));
  protocolLimits(spec);
  const problems = [];
  const stale = [];
  for (const target of TARGETS) {
    const filename = path.join(root, target.file);
    let text;
    try {
      text = await readFile(filename, 'utf8');
    } catch (error) {
      problems.push(`${target.file}: ${error.code === 'ENOENT' ? 'file is missing' : error.message}`);
      continue;
    }
    try {
      const next = rewriteRegion(text, target.comment, target.render(spec), target.file);
      if (next !== text) stale.push({ file: target.file, filename, next });
    } catch (error) {
      problems.push(error.message);
    }
  }
  if (write && problems.length === 0) {
    for (const { filename, next } of stale) await writeFile(filename, next);
  }
  return { problems, stale: stale.map(({ file }) => file), targets: TARGETS.length };
}

function usage() {
  return 'usage: node web/build/protocol-limits.mjs (--check | --write) [--root DIR]\n';
}

async function main(argv) {
  let mode;
  let root = REPO_ROOT;
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if ((arg === '--check' || arg === '--write') && !mode) mode = arg;
    else if (arg === '--root' && argv[index + 1] && !argv[index + 1].startsWith('--')) {
      root = path.resolve(argv[index + 1]);
      index += 1;
    } else {
      process.stderr.write(usage());
      return 2;
    }
  }
  if (!mode) {
    process.stderr.write(usage());
    return 2;
  }
  const { problems, stale, targets } = await syncProtocolLimits({ root, write: mode === '--write' });
  for (const problem of problems) process.stderr.write(`protocol limits: ${problem}\n`);
  if (problems.length > 0) {
    if (mode === '--write') process.stderr.write('protocol limits: nothing written\n');
    return 1;
  }
  if (mode === '--check') {
    for (const file of stale) process.stderr.write(`protocol limits: stale generated region: ${file}\n`);
    if (stale.length > 0) {
      process.stderr.write('protocol limits: run node web/build/protocol-limits.mjs --write\n');
      return 1;
    }
    process.stdout.write(`protocol limits: ${targets} generated regions match ${SPEC_PATH}\n`);
    return 0;
  }
  for (const file of stale) process.stdout.write(`protocol limits: updated ${file}\n`);
  process.stdout.write(`protocol limits: ${targets} generated regions match ${SPEC_PATH}\n`);
  return 0;
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  main(process.argv.slice(2)).then(code => { process.exitCode = code; }, error => {
    process.stderr.write(`protocol limits: ${error.message}\n`);
    process.exitCode = 1;
  });
}
