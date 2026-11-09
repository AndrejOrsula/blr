// Pure oracles for the physical-GPU Blender GUI acceptance driver (`acceptance.mjs`). They read
// recorded bytes and reports only, so `oracles.test.mjs` covers them without a browser or GPU.
import { crc32, inflateSync } from 'node:zlib';

// Phases an accepting run must execute, in order. A subset is exploratory and never accepts.
export const EXPECTED_PHASES = Object.freeze([
  'identity', 'startup', 'deferred-preview-race', 'gui-startup-503', 'editor-start', 'rust-tower',
  'snapshot-baseline', 'rust-cone-rejection', 'viewport-orbit',
  'edit-translate', 'edit-mode-reset-guard', 'linked-duplicate-reset', 'python-inspect-after-reset',
  'python-tower-parity', 'rust-replace', 'document-load', 'document-load-reset', 'python-cancel',
  'close-cancel-confirm-retry', 'device-loss', 'evidence-audit',
]);

export function parseArgs(argv) {
  const args = {};
  for (let index = 0; index < argv.length; index += 1) {
    const value = argv[index];
    if (!value.startsWith('--')) throw new Error(`unexpected argument ${value}`);
    const next = argv[index + 1];
    if (next === undefined || next.startsWith('--')) args[value.slice(2)] = 'true';
    else { args[value.slice(2)] = next; index += 1; }
  }
  return args;
}

// Exit 0 only when every expected phase ran in order and passed; 1 on any failure; 2 otherwise.
export function acceptanceExitCode(phases) {
  const complete = JSON.stringify(phases.map(p => p.name)) === JSON.stringify(EXPECTED_PHASES);
  return { complete, exitCode: !phases.every(p => p.ok) ? 1 : complete ? 0 : 2 };
}

// Minimal PNG decode (8-bit RGB/RGBA, non-interlaced) for sampled pixel statistics. Malformed
// bytes throw, so a damaged capture cannot yield plausible statistics.
export function pngStats(buf) {
  if (buf.length < 8 || buf.readUInt32BE(0) !== 0x89504e47 || buf.readUInt32BE(4) !== 0x0d0a1a0a) throw new Error('not a PNG file');
  let off = 8; let width = 0; let height = 0; let ct = 0; let ended = false; let idatClosed = false; const idat = [];
  while (off < buf.length && !ended) {
    if (off + 12 > buf.length) throw new Error('truncated PNG chunk header');
    const len = buf.readUInt32BE(off); const type = buf.toString('ascii', off + 4, off + 8);
    if (off + 12 + len > buf.length) throw new Error(`PNG ${type} chunk overruns the file`);
    if ((crc32(buf.subarray(off + 4, off + 8 + len)) >>> 0) !== buf.readUInt32BE(off + 8 + len)) throw new Error(`PNG ${type} chunk fails its CRC`);
    if ((off === 8) !== (type === 'IHDR')) throw new Error('PNG IHDR is not the first chunk');
    const data = buf.subarray(off + 8, off + 8 + len);
    if (type === 'IHDR') {
      if (len !== 13) throw new Error('malformed PNG IHDR');
      width = data.readUInt32BE(0); height = data.readUInt32BE(4); ct = data[9];
      if (data[8] !== 8 || data[12] !== 0) return { unsupported: true };
    }
    if (type === 'IDAT') {
      if (idatClosed) throw new Error('PNG IDAT chunks are not consecutive');
      idat.push(data);
    } else if (idat.length) idatClosed = true;
    if (type === 'IEND') { if (len) throw new Error('PNG IEND carries data'); ended = true; }
    off += 12 + len;
  }
  if (!ended || !width || !height || !idat.length) throw new Error('PNG lacks IHDR, IDAT or IEND');
  if (off !== buf.length) throw new Error('PNG has bytes after IEND');
  const bpp = ct === 6 ? 4 : ct === 2 ? 3 : 0; if (!bpp) return { unsupported: true };
  const raw = inflateSync(Buffer.concat(idat)); const stride = width * bpp; const out = Buffer.alloc(stride * height);
  if (raw.length !== height * (stride + 1)) throw new Error('PNG image data has the wrong length');
  for (let y = 0; y < height; y++) {
    const f = raw[y * (stride + 1)]; const src = raw.subarray(y * (stride + 1) + 1, (y + 1) * (stride + 1));
    if (f > 4) throw new Error(`invalid PNG filter ${f} on row ${y}`);
    for (let x = 0; x < stride; x++) {
      const a = x >= bpp ? out[y * stride + x - bpp] : 0; const b = y ? out[(y - 1) * stride + x] : 0; const c = x >= bpp && y ? out[(y - 1) * stride + x - bpp] : 0;
      let v = src[x];
      if (f === 1) v += a; else if (f === 2) v += b; else if (f === 3) v += (a + b) >> 1; else if (f === 4) { const p = a + b - c; const pa = Math.abs(p - a); const pb = Math.abs(p - b); const pc = Math.abs(p - c); v += pa <= pb && pa <= pc ? a : pb <= pc ? b : c; }
      out[y * stride + x] = v & 255;
    }
  }
  const colors = new Set(); let sum = 0; let n = 0; let bright = 0;
  for (let i = 0; i < out.length; i += bpp * 7) { const r = out[i]; const g = out[i + 1]; const b = out[i + 2]; colors.add((r << 16) | (g << 8) | b); const l = (r + g + b) / 3; sum += l; n++; if (l > 40) bright++; }
  return { width, height, sampledColors: colors.size, meanLuma: Math.round(sum / n), brightFraction: +(bright / n).toFixed(3) };
}

// Per-mesh POSITION bounds and topology of a GLB v2 snapshot.
export function parseGlb(bytes) {
  if (bytes.byteLength < 20 || bytes.readUInt32LE(0) !== 0x46546c67 || bytes.readUInt32LE(4) !== 2 || bytes.readUInt32LE(8) !== bytes.byteLength) throw new Error('not a GLB v2 file');
  const jsonLength = bytes.readUInt32LE(12);
  if (bytes.readUInt32LE(16) !== 0x4e4f534a) throw new Error('GLB lacks a leading JSON chunk');
  if (20 + jsonLength > bytes.byteLength) throw new Error('GLB JSON chunk overruns the file');
  const gltf = JSON.parse(bytes.subarray(20, 20 + jsonLength).toString('utf8').trim());
  const meshes = gltf.meshes.map(mesh => {
    const prim = mesh.primitives[0]; const pos = gltf.accessors[prim.attributes.POSITION];
    return { name: mesh.name, min: pos.min, max: pos.max, vertices: pos.count, triangles: gltf.accessors[prim.indices].count / 3 };
  });
  return { meshes, nodes: gltf.nodes?.length ?? 0 };
}

export const CONE_ERROR = 'Value error: effective minimum primitive feature must be at least 0.0001 world units';

function requireOracle(condition, message) {
  if (!condition) throw new Error(message);
}

export function startupFailureOracle(o) {
  requireOracle(o.attempts === 1 && o.done.label === 'Complete · GLB fallback'
    && o.done.state === 'ready' && o.note.includes('GUI runtime manifest request failed (503)')
    && o.note.includes('Rust ran in the headless Blender fallback.')
    && o.diagnostics.includes('[fallback] Headless Blender GLB preview ready after GUI startup failed · rust.')
    && o.stats.objects === '9' && o.meshes.length === 9 && o.frames === 0,
  'startup 503 did not surface and complete the Rust GLB fallback');
}

// The superseding run's scene: web/guest/examples/orbiting_ring.rs, in GLB mesh order.
export const RING_MESHES = ['central star', 'tilted orbit', ...Array.from({ length: 8 }, (_, i) => `moon ${i}`)];

export function deferredPreviewOracle(o) {
  requireOracle(o.heldRequests === 1 && o.firstPending === 'Preparing mesh preview'
    && o.canceled === 'Canceled' && o.secondPending === 'Preparing mesh preview'
    && o.heldBeforeRelease && o.done.label === 'Complete' && o.done.state === 'ready'
    && o.stats.objects === '10' && o.meshes.length === RING_MESHES.length
    && o.meshes.every((m, i) => m.name === RING_MESHES[i])
    && o.viewerAlt === `Blender scene preview: ${o.meshes.map(m => m.name).join(', ')}`
    && o.status === `Interactive Blender mesh preview ready. 10 objects, ${o.stats.triangles} triangles. Neutral environment lighting with contact shadows.`
    && o.meshes.reduce((sum, m) => sum + m.triangles, 0) === Number(o.stats.triangles)
    && o.meshes.reduce((sum, m) => sum + m.vertices, 0) === Number(o.stats.vertices)
    && o.badge === 'Preview ready' && o.diagnostics.includes('[preview] Interactive preview ready · 10 objects')
    && o.stable, 'deferred preview replaced or failed to preserve the second scene');
}

export function coneRejectionOracle(o) {
  const n = o.native;
  requireOracle(n.entry === '_blr_browser_probe.create_gui_scene'
    && n.returned === false && n.error === CONE_ERROR && n.errorType === 'RuntimeError'
    && n.commands.schema === 'blr-scene-commands-v1' && n.commands.objects.length === 1
    && Object.entries({ kind: 'cone', name: 'rejected cone', radius1: 1, radius2: 0.00001, depth: 2 })
      .every(([key, value]) => n.commands.objects[0][key] === value)
    && n.before.objects.length >= 12 && n.before.meshes.length >= 10
    && n.before.objects.every(obj => obj.name && obj.identity > 0 && obj.uid > 0)
    && new Set(n.before.objects.map(obj => obj.identity)).size === n.before.objects.length
    && n.before.meshes.every(mesh => mesh.name && mesh.identity > 0 && mesh.uid > 0 && mesh.vertices.length > 0)
    && JSON.stringify(n.before) === JSON.stringify(n.after)
    && o.before.meshes.length === 9 && o.before.sha256 === o.baselineSha256
    && o.before.sha256 === o.after.sha256
    && JSON.stringify(o.before.meshes) === JSON.stringify(o.after.meshes)
    && o.stats.objects === '9' && o.frames === 1 && !/uncertain/i.test(o.badge)
    && o.pageErrors.length === 0,
  'cone was not rejected by the bridge with the existing scene preserved');
}

export function documentResetOracle(o) {
  requireOracle(o.note === 'Cleared 9 generated objects. User-created Blender objects remain.'
    && o.diagnostic === '[Blender UI] Cleared generated objects · removed 9 · missing 0 · relinquished 0.'
    && o.beforeNames.length === 9 && !o.after.objects.some(obj => o.beforeNames.includes(obj.name))
    && o.after.objects.filter(obj => obj.type === 'MESH').length === 1
    && o.after.objects.some(obj => obj.name === 'Cube' && obj.type === 'MESH')
    && o.snapshotDisabled && o.clearDisabled && o.frames === 1
    && !/uncertain|fatal/i.test(o.badge) && o.recovered.label === 'Complete · editable Blender scene',
  'post-document reset did not remove generated objects and leave a usable editor');
}

export function deviceLossOracle(o) {
  requireOracle(o.snapshotDisabled && o.clearDisabled && o.startDisabled
    && !/scene ready/i.test(o.badge ?? '') && /state uncertain/i.test(o.badge ?? '')
    && o.phase === 'Last run complete · Blender scene state uncertain' && o.phaseState === 'error'
    && o.statsLabel === 'Last validated snapshot geometry'
    && o.statsAriaLabel === 'Last validated snapshot geometry',
  'device-loss still claims a current editable scene or current geometry');
}

// The only intentional HTTP failure is a single route-fulfilled GUI manifest 503. Bind both
// browser events to its exact absolute URL and executing phase. Server bodies get no exemption.
export function auditEvidence(serverRequests, report) {
  const bad = serverRequests.filter(r => r.status !== 200 || r.inventoryMatch !== true);
  const incomplete = serverRequests.filter(r => r.complete !== true);
  const expectedUrl = report.base ? new URL('runtime/gui/manifest.json', report.base).href : null;
  const scope = r => expectedUrl !== null && r.url === expectedUrl && r.phase === 'gui-startup-503';
  const expectedHttp = r => scope(r) && r.status === 503;
  const expectedConsole = r => scope(r)
    && r.text === 'Failed to load resource: the server responded with a status of 503 (Service Unavailable)';
  const exemptHttp = report.badResponses.filter(expectedHttp);
  const exemptConsole = report.console.filter(c => c.type === 'error' && expectedConsole(c));
  const consoleErrors = report.console.filter(c => c.type === 'error' && !expectedConsole(c));
  const badResponses = report.badResponses.filter(r => !expectedHttp(r));
  if (!serverRequests.length) throw new Error('the server recorded no responses');
  if (bad.length) throw new Error(`${bad.length} served responses failed inventory verification`);
  if (report.pageErrors.length) throw new Error(`${report.pageErrors.length} uncaught page errors`);
  if (incomplete.length) throw new Error(`${incomplete.length} incomplete served responses`);
  if (exemptHttp.length > 1 || exemptConsole.length > 1) throw new Error('duplicate intentional failure events');
  if (consoleErrors.length) throw new Error(`${consoleErrors.length} console errors`);
  if (badResponses.length) throw new Error(`${badResponses.length} HTTP error responses`);
  // Once the injecting phase has run, its 503 must be observed as one HTTP and one console event.
  if (report.phases?.some(p => p.name === 'gui-startup-503') && (exemptHttp.length !== 1 || exemptConsole.length !== 1)) {
    throw new Error('the intentional GUI manifest 503 was not recorded as one HTTP and one console event');
  }
  if (report.requestFailures.some(r => r.failure !== 'net::ERR_ABORTED')) throw new Error('a request failed other than by abort');
  return {
    servedResponses: serverRequests.length, verified: serverRequests.length - bad.length,
    incomplete: incomplete.length, consoleErrors: consoleErrors.length, pageErrors: report.pageErrors.length,
    badResponses, requestFailures: report.requestFailures.map(r => `${r.failure} ${r.url}`),
    intentionalFailures: { http: exemptHttp, console: exemptConsole },
  };
}

// One poll of the page phase. An error state outranks a matching label, and a settled wait holds
// a matching label until the run has ended, because the label may be the previous run's.
export function phaseVerdict({ label, state, activeRun }, re, { failOnError = true, settled = false } = {}) {
  if (failOnError && state === 'error') return 'error';
  if (settled && activeRun !== null) return 'pending';
  return re.test(label) ? 'matched' : 'pending';
}

// Run serials restart with each document, so freshness is idle before the click, active after it.
export function assertFreshRun(runBeforeClick, runAfterClick) {
  if (runBeforeClick !== null || !Number.isSafeInteger(runAfterClick)) {
    throw new Error(`run button did not start a new run: ${runBeforeClick} then ${runAfterClick}`);
  }
}
