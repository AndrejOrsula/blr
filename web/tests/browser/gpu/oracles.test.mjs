import test from 'node:test';
import assert from 'node:assert/strict';
import { crc32, deflateSync } from 'node:zlib';
import { assertFreshRun, phaseVerdict, CONE_ERROR, RING_MESHES, coneRejectionOracle, deferredPreviewOracle, documentResetOracle, startupFailureOracle,
  deviceLossOracle, EXPECTED_PHASES, acceptanceExitCode, auditEvidence, parseArgs, parseGlb, pngStats } from './oracles.mjs';

function chunk(type, data) {
  const head = Buffer.alloc(8); head.writeUInt32BE(data.length, 0); head.write(type, 4, 'ascii');
  const crc = Buffer.alloc(4); crc.writeUInt32BE(crc32(Buffer.concat([Buffer.from(type, 'ascii'), data])) >>> 0, 0);
  return Buffer.concat([head, data, crc]);
}
function png(width, height, pixel, { depth = 8, filter = 0 } = {}) {
  const ihdr = Buffer.alloc(13); ihdr.writeUInt32BE(width, 0); ihdr.writeUInt32BE(height, 4); ihdr[8] = depth; ihdr[9] = 2;
  const rows = [];
  for (let y = 0; y < height; y++) {
    const row = [filter];
    for (let x = 0; x < width; x++) row.push(...pixel(x, y));
    rows.push(Buffer.from(row));
  }
  return Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), chunk('IHDR', ihdr), chunk('IDAT', deflateSync(Buffer.concat(rows))), chunk('IEND', Buffer.alloc(0))]);
}
// Filtered PNG encoder: rows of unfiltered bytes are stored with filter `filter` as the spec defines.
function encodePng(width, height, pixel, { color = 2, filter = 0, split = 1, ancillary = false } = {}) {
  const bpp = color === 6 ? 4 : 3;
  const rows = Array.from({ length: height }, (_, y) => Buffer.from(Array.from({ length: width }, (_, x) => pixel(x, y)).flat()));
  const filter4 = (a, b, c) => { const p = a + b - c; const pa = Math.abs(p - a); const pb = Math.abs(p - b); const pc = Math.abs(p - c); return pa <= pb && pa <= pc ? a : pb <= pc ? b : c; };
  const stored = rows.map((row, y) => {
    const out = Buffer.alloc(row.length + 1); out[0] = filter;
    for (let x = 0; x < row.length; x++) {
      const a = x >= bpp ? row[x - bpp] : 0; const b = y ? rows[y - 1][x] : 0; const c = x >= bpp && y ? rows[y - 1][x - bpp] : 0;
      const predicted = [0, a, b, (a + b) >> 1, filter4(a, b, c)][filter];
      out[x + 1] = (row[x] - predicted) & 255;
    }
    return out;
  });
  const ihdr = Buffer.alloc(13); ihdr.writeUInt32BE(width, 0); ihdr.writeUInt32BE(height, 4); ihdr[8] = 8; ihdr[9] = color;
  const z = deflateSync(Buffer.concat(stored)); const step = Math.ceil(z.length / split); const idat = [];
  for (let i = 0; i < z.length; i += step) idat.push(chunk('IDAT', z.subarray(i, i + step)));
  const extra = ancillary ? [chunk('tEXt', Buffer.from('Software\0test', 'latin1'))] : [];
  return Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), chunk('IHDR', ihdr), ...extra, ...idat, chunk('IEND', Buffer.alloc(0))]);
}
function glb(gltf) {
  let json = Buffer.from(JSON.stringify(gltf)); json = Buffer.concat([json, Buffer.alloc((4 - (json.length % 4)) % 4, 0x20)]);
  const header = Buffer.alloc(20);
  header.writeUInt32LE(0x46546c67, 0); header.writeUInt32LE(2, 4); header.writeUInt32LE(20 + json.length, 8);
  header.writeUInt32LE(json.length, 12); header.writeUInt32LE(0x4e4f534a, 16);
  return Buffer.concat([header, json]);
}
const passing = names => names.map(name => ({ name, ok: true }));

test('only the complete ordered phase list accepts', () => {
  assert.deepEqual(acceptanceExitCode(passing(EXPECTED_PHASES)), { complete: true, exitCode: 0 });
  assert.deepEqual(acceptanceExitCode(passing(EXPECTED_PHASES.slice(0, 5))), { complete: false, exitCode: 2 });
  const swapped = [...EXPECTED_PHASES]; [swapped[1], swapped[2]] = [swapped[2], swapped[1]];
  assert.equal(acceptanceExitCode(passing(swapped)).exitCode, 2);
  const failed = passing(EXPECTED_PHASES); failed[15].ok = false;
  assert.deepEqual(acceptanceExitCode(failed), { complete: true, exitCode: 1 });
  assert.equal(acceptanceExitCode([{ name: 'identity', ok: false }]).exitCode, 1);
});

test('arguments parse as flag/value pairs and bare flags', () => {
  assert.deepEqual(parseArgs(['--base', 'http://x/', '--phases', 'identity,startup', '--dry']), { base: 'http://x/', phases: 'identity,startup', dry: 'true' });
  assert.throws(() => parseArgs(['stray']), /unexpected argument/);
});

test('PNG statistics decode filtered RGB rows', () => {
  const uniform = pngStats(png(14, 2, () => [10, 10, 10]));
  assert.deepEqual(uniform, { width: 14, height: 2, sampledColors: 1, meanLuma: 10, brightFraction: 0 });
  const varied = pngStats(png(14, 2, (x, y) => [x * 18, y * 100, 200], { filter: 0 }));
  assert.equal(varied.width, 14);
  assert.ok(varied.sampledColors > 1);
  assert.equal(varied.brightFraction, 1);
  // Sub filter: each stored byte is the delta from the pixel to its left.
  assert.equal(pngStats(png(14, 1, x => (x ? [0, 0, 0] : [60, 60, 60]), { filter: 1 })).meanLuma, 60);
  assert.deepEqual(pngStats(png(2, 2, () => [0, 0, 0, 0, 0, 0], { depth: 16 })), { unsupported: true });
  const good = png(14, 2, () => [90, 90, 90]);
  assert.throws(() => pngStats(png(14, 2, (x, y) => [x * 18, y * 100, 200], { filter: 7 })), /invalid PNG filter 7/);
  assert.throws(() => pngStats(good.subarray(0, good.length - 6)), /overruns the file|truncated PNG chunk/);
  assert.throws(() => pngStats(good.subarray(0, good.length - 12)), /lacks IHDR, IDAT or IEND/);
  assert.throws(() => pngStats(Buffer.concat([Buffer.from('not a png'), good.subarray(8)])), /not a PNG file/);
  const ihdr = Buffer.alloc(13); ihdr.writeUInt32BE(14, 0); ihdr.writeUInt32BE(3, 4); ihdr[8] = 8; ihdr[9] = 2;
  const short = Buffer.concat([good.subarray(0, 8), chunk('IHDR', ihdr), good.subarray(33)]);
  assert.throws(() => pngStats(short), /wrong length/);
});

test('PNG decoding handles every filter, RGBA, split IDAT and ancillary chunks, and rejects corruption', () => {
  const pixel = (x, y) => [(x * 37 + y * 11) & 255, (x * x + 3 * y) & 255, (200 - x * 9 + y * 50) & 255, 255];
  const rgb = (x, y) => pixel(x, y).slice(0, 3);
  const expected = pngStats(encodePng(15, 4, rgb));
  assert.ok(expected.sampledColors > 1);
  for (const filter of [1, 2, 3, 4]) assert.deepEqual(pngStats(encodePng(15, 4, rgb, { filter })), expected, `filter ${filter}`);
  for (const filter of [0, 2, 4]) assert.deepEqual(pngStats(encodePng(15, 4, pixel, { color: 6, filter })), expected, `RGBA filter ${filter}`);
  assert.deepEqual(pngStats(encodePng(15, 4, rgb, { filter: 4, split: 3, ancillary: true })), expected);
  const good = encodePng(15, 4, rgb);
  const damaged = Buffer.from(good); damaged[45] ^= 1;
  assert.throws(() => pngStats(damaged), /fails its CRC/);
  const ihdrEnd = 8 + 12 + 13; const idatEnd = good.length - 12;
  const reordered = Buffer.concat([good.subarray(0, 8), good.subarray(ihdrEnd, idatEnd), good.subarray(8, ihdrEnd), good.subarray(idatEnd)]);
  assert.throws(() => pngStats(reordered), /IHDR is not the first chunk/);
  assert.throws(() => pngStats(Buffer.concat([good, Buffer.from([0])])), /bytes after IEND/);
  const split = encodePng(15, 4, rgb, { split: 2 }); const firstIdatEnd = ihdrEnd + 12 + split.readUInt32BE(ihdrEnd);
  const interleaved = Buffer.concat([split.subarray(0, firstIdatEnd), chunk('tEXt', Buffer.from('a\0b', 'latin1')), split.subarray(firstIdatEnd)]);
  assert.throws(() => pngStats(interleaved), /not consecutive/);
  assert.throws(() => pngStats(Buffer.concat([good.subarray(0, idatEnd), chunk('IEND', Buffer.from([0]))])), /IEND carries data/);
});

test('GLB parsing reports per-mesh bounds and topology and rejects other bytes', () => {
  const bytes = glb({
    meshes: [{ name: 'roof', primitives: [{ attributes: { POSITION: 0 }, indices: 1 }] }],
    accessors: [{ count: 9, min: [-1, -1, 6], max: [1, 1, 7.5] }, { count: 24 }], nodes: [{}, {}],
  });
  assert.deepEqual(parseGlb(bytes), { meshes: [{ name: 'roof', min: [-1, -1, 6], max: [1, 1, 7.5], vertices: 9, triangles: 8 }], nodes: 2 });
  assert.throws(() => parseGlb(Buffer.from('not a glb at all, really')), /not a GLB v2 file/);
  const truncated = bytes.subarray(0, bytes.length - 4);
  assert.throws(() => parseGlb(truncated), /not a GLB v2 file/);
  const overrun = Buffer.from(bytes); overrun.writeUInt32LE(overrun.readUInt32LE(12) + 64, 12);
  assert.throws(() => parseGlb(overrun), /overruns the file/);
});

test('the evidence audit fails closed on unverified, incomplete or erroring traffic', () => {
  const served = [{ url: '/blr/', status: 200, inventoryMatch: true, complete: true }];
  const clean = () => ({ console: [{ type: 'log', text: 'ok' }], pageErrors: [], badResponses: [], requestFailures: [{ url: '/blr/x', failure: 'net::ERR_ABORTED' }] });
  assert.equal(auditEvidence(served, clean()).verified, 1);
  assert.throws(() => auditEvidence([], clean()), /no responses/);
  assert.throws(() => auditEvidence([{ ...served[0], inventoryMatch: false }], clean()), /inventory verification/);
  assert.throws(() => auditEvidence([{ ...served[0], status: 404 }], clean()), /inventory verification/);
  assert.throws(() => auditEvidence([{ ...served[0], complete: false }], clean()), /incomplete/);
  assert.throws(() => auditEvidence(served, { ...clean(), pageErrors: [{ message: 'boom' }] }), /page errors/);
  assert.throws(() => auditEvidence(served, { ...clean(), console: [{ type: 'error', text: 'x' }] }), /console errors/);
  assert.throws(() => auditEvidence(served, { ...clean(), badResponses: [{ url: '/x', status: 500 }] }), /HTTP error/);
  assert.throws(() => auditEvidence(served, { ...clean(), requestFailures: [{ url: '/x', failure: 'net::ERR_FAILED' }] }), /other than by abort/);
});

const served = [{ status: 200, inventoryMatch: true, complete: true }];
const cleanReport = () => ({ base: 'http://127.0.0.1:1234/blr/', console: [], pageErrors: [], badResponses: [], requestFailures: [] });
const injected = { phase: 'gui-startup-503', url: 'http://127.0.0.1:1234/blr/runtime/gui/manifest.json', status: 503 };
const resourceError = { ...injected, type: 'error', text: 'Failed to load resource: the server responded with a status of 503 (Service Unavailable)' };

test('intentional 503 exemptions require exact URL, phase, status and Chromium console text', () => {
  const report = { ...cleanReport(), phases: [{ name: 'gui-startup-503', ok: true }], badResponses: [injected], console: [resourceError] };
  const audit = auditEvidence(served, report);
  assert.deepEqual(audit.intentionalFailures, { http: [injected], console: [resourceError] });
  for (const missing of [{ badResponses: [] }, { console: [] }, { badResponses: [], console: [] }]) {
    assert.throws(() => auditEvidence(served, { ...report, ...missing }), /not recorded as one HTTP and one console event/);
  }
  for (const change of [
    { url: injected.url + '?extra=1' }, { url: injected.url.replace(':1234', ':1235') },
    { url: injected.url.replace('/gui/', '/headless/') }, { phase: 'editor-start' }, { phase: undefined },
  ]) {
    assert.throws(() => auditEvidence(served, { ...report, badResponses: [{ ...injected, ...change }] }), /HTTP error/);
    assert.throws(() => auditEvidence(served, { ...report, console: [{ ...resourceError, ...change }] }), /console errors/);
  }
  assert.throws(() => auditEvidence(served, { ...report, badResponses: [{ ...injected, status: 500 }] }), /HTTP error/);
  for (const text of [resourceError.text + '.', 'boom', resourceError.text.replace('503', '500')]) {
    assert.throws(() => auditEvidence(served, { ...report, console: [{ ...resourceError, text }] }), /console errors/);
  }
  assert.throws(() => auditEvidence(served, { ...report, console: [resourceError, { type: 'error', text: 'boom', url: injected.url, phase: injected.phase }] }), /console errors/);
  assert.throws(() => auditEvidence(served, { ...report, badResponses: [injected, { ...injected, url: injected.url + '/other' }] }), /HTTP error/);
  assert.throws(() => auditEvidence(served, { ...report, badResponses: [injected, injected] }), /duplicate/);
  assert.throws(() => auditEvidence(served, { ...report, console: [resourceError, resourceError] }), /duplicate/);
  assert.throws(() => auditEvidence([{ ...served[0], ...injected }], report), /inventory verification/);
  assert.throws(() => auditEvidence(served, { ...report, requestFailures: [{ ...injected, failure: 'net::ERR_FAILED' }] }), /other than by abort/);
});

const mesh = name => ({ name, vertices: 3, triangles: 1, min: [0, 0, 0], max: [1, 1, 1] });
const tower = Array.from({ length: 9 }, (_, i) => mesh(`floor ${i}`));
const ring = RING_MESHES.map(mesh);
const startupObservation = () => ({ attempts: 1, done: { label: 'Complete · GLB fallback', state: 'ready' },
  note: 'GUI runtime manifest request failed (503). Rust ran in the headless Blender fallback.',
  diagnostics: '[fallback] Headless Blender GLB preview ready after GUI startup failed · rust.',
  stats: { objects: '9' }, meshes: tower, frames: 0 });
const raceObservation = () => ({ heldRequests: 1, firstPending: 'Preparing mesh preview', canceled: 'Canceled',
  secondPending: 'Preparing mesh preview', heldBeforeRelease: true, done: { label: 'Complete', state: 'ready' },
  stats: { objects: '10', vertices: '30', triangles: '10' }, meshes: ring,
  viewerAlt: `Blender scene preview: ${ring.map(m => m.name).join(', ')}`,
  status: 'Interactive Blender mesh preview ready. 10 objects, 10 triangles. Neutral environment lighting with contact shadows.',
  badge: 'Preview ready', diagnostics: '[preview] Interactive preview ready · 10 objects', stable: true });
const coneObservation = () => {
  const inventory = { objects: Array.from({ length: 12 }, (_, i) => ({ name: `object ${i}`, identity: i + 1, uid: i + 1 })),
    meshes: Array.from({ length: 10 }, (_, i) => ({ name: `mesh ${i}`, identity: i + 20, uid: i + 20, vertices: [[0, 0, 0]] })) };
  return { native: { entry: '_blr_browser_probe.create_gui_scene', returned: false, error: CONE_ERROR, errorType: 'RuntimeError',
    commands: { schema: 'blr-scene-commands-v1', objects: [{ kind: 'cone', name: 'rejected cone', radius1: 1, radius2: 0.00001, depth: 2 }] },
    before: structuredClone(inventory), after: structuredClone(inventory) },
    baselineSha256: 'same', before: { meshes: tower, sha256: 'same' }, after: { meshes: tower, sha256: 'same' },
    stats: { objects: '9' }, frames: 1, badge: 'Blender editor · scene ready', pageErrors: [] };
};
const resetObservation = () => ({ note: 'Cleared 9 generated objects. User-created Blender objects remain.',
  diagnostic: '[Blender UI] Cleared generated objects · removed 9 · missing 0 · relinquished 0.',
  beforeNames: tower.map(m => m.name), after: { objects: [{ name: 'Cube', type: 'MESH' }] },
  snapshotDisabled: true, clearDisabled: true, frames: 1, badge: 'Generated objects cleared',
  recovered: { label: 'Complete · editable Blender scene' } });

for (const [name, oracle, make, mutations] of [
  ['startup failure', startupFailureOracle, startupObservation, [
    { attempts: 0 }, { done: { label: 'Run failed', state: 'error' } }, { note: 'ready' },
    { diagnostics: '' }, { meshes: [] }, { frames: 1 },
  ]],
  ['deferred preview', deferredPreviewOracle, raceObservation, [
    { heldRequests: 0 }, { heldBeforeRelease: false }, { stable: false }, { meshes: tower },
    // Self-consistent substitutions: the label and totals still agree with the meshes.
    ...[[ring[0], ...Array.from({ length: 9 }, (_, i) => mesh(`other ${i}`))], [ring[1], ring[0], ...ring.slice(2)]]
      .map(meshes => ({ meshes, viewerAlt: `Blender scene preview: ${meshes.map(m => m.name).join(', ')}` })),
    { viewerAlt: 'Blender scene preview: roof' }, { status: 'Interactive preview timed out while loading.' },
    { diagnostics: '[preview] Interactive preview ready · 9 objects' }, { stats: { objects: '9' } },
  ]],
  ['cone rejection', coneRejectionOracle, coneObservation, [
    ...[
      { error: null, returned: true }, { error: CONE_ERROR.replace('Value error: ', '') },
      { entry: 'frontend validator' }, { errorType: 'GuiRuntimeUncertainError' },
      { commands: { schema: 'blr-scene-commands-v1', objects: [] } },
      { after: { ...coneObservation().native.after, objects: [] } },
    ].map(change => ({ native: { ...coneObservation().native, ...change } })),
    { baselineSha256: 'different' }, { after: { meshes: [], sha256: 'changed' } },
    { after: { meshes: tower, sha256: 'changed' } },
    { after: { meshes: tower.map(m => ({ ...m, max: [2, 2, 2] })), sha256: 'same' } },
    { pageErrors: [{ message: 'boom' }] }, { frames: 0 }, { badge: 'state uncertain' },
  ]],
  ['document reset', documentResetOracle, resetObservation, [
    { note: 'Cleared 0 generated objects. User-created Blender objects remain.' }, { diagnostic: '' },
    { after: { objects: [{ name: tower[0].name, type: 'MESH' }] } }, { snapshotDisabled: false },
    { badge: 'state uncertain' }, { recovered: { label: 'Run failed' } },
  ]],
]) {
  test(`${name} oracle rejects absent behavior`, () => {
    oracle(make());
    for (const mutation of mutations) assert.throws(() => oracle({ ...make(), ...mutation }), Error);
  });
}

// Replay the actual physical-GPU observation when supplied; mutate one recorded fact at a time.
// This makes the negative control depend on real scene identities and geometry, not a mock scene.
test('recorded native cone rejects absent native error and changed scene', async t => {
  if (!process.env.BLR_CONE_OBSERVATION) return t.skip('set BLR_CONE_OBSERVATION to cone-native-observation.json');
  const { readFile } = await import('node:fs/promises');
  const native = JSON.parse(await readFile(process.env.BLR_CONE_OBSERVATION, 'utf8'));
  const observed = { ...coneObservation(), native };
  coneRejectionOracle(observed);
  const absent = structuredClone(observed); absent.native.error = null; absent.native.returned = true;
  assert.throws(() => coneRejectionOracle(absent), /cone was not rejected/);
  const identity = structuredClone(observed); identity.native.after.objects[0].identity += 1;
  assert.throws(() => coneRejectionOracle(identity), /cone was not rejected/);
  const geometry = structuredClone(observed); geometry.native.after.meshes[0].vertices[0][0] += 1;
  assert.throws(() => coneRejectionOracle(geometry), /cone was not rejected/);
});


test('device loss requires uncertain phase and last validated snapshot labels', () => {
  const observation = { snapshotDisabled: true, clearDisabled: true, startDisabled: true,
    badge: 'Blender scene state uncertain · editor retained',
    phase: 'Last run complete · Blender scene state uncertain', phaseState: 'error',
    statsLabel: 'Last validated snapshot geometry', statsAriaLabel: 'Last validated snapshot geometry' };
  assert.doesNotThrow(() => deviceLossOracle(observation));
  for (const change of [
    { phase: 'Complete · editable Blender scene' }, { phaseState: 'ready' },
    { statsLabel: 'Current scene geometry' }, { statsAriaLabel: 'Current scene geometry' },
    { badge: 'Blender editor · scene ready' }, { snapshotDisabled: false },
    { clearDisabled: false }, { startDisabled: false },
  ]) assert.throws(() => deviceLossOracle({ ...observation, ...change }), /current editable scene/);
});

test('phaseVerdict reports an error state before a matching label', () => {
  const done = /^Complete$/;
  assert.equal(phaseVerdict({ label: 'Complete', state: 'error', activeRun: null }, done), 'error');
  assert.equal(phaseVerdict({ label: 'Complete', state: 'error', activeRun: null }, done, { failOnError: false }), 'matched');
  assert.equal(phaseVerdict({ label: 'Compiling', state: 'error', activeRun: null }, done, { failOnError: false }), 'pending');
  assert.equal(phaseVerdict({ label: 'Complete', state: 'ready', activeRun: null }, done), 'matched');
});

test('phaseVerdict holds a stale label until the settled run has ended', () => {
  const done = /^Complete$/;
  const stale = { label: 'Complete', state: 'ready', activeRun: 8 };
  assert.equal(phaseVerdict(stale, done, { settled: true }), 'pending');
  assert.equal(phaseVerdict({ ...stale, activeRun: null }, done, { settled: true }), 'matched');
  assert.equal(phaseVerdict(stale, done), 'matched');
});

test('assertFreshRun requires an idle page to start an identified run', () => {
  assert.doesNotThrow(() => assertFreshRun(null, 1));
  assert.throws(() => assertFreshRun(null, null), /did not start/);
  assert.throws(() => assertFreshRun(7, 7), /did not start/);
  assert.throws(() => assertFreshRun(7, 8), /did not start/);
});
