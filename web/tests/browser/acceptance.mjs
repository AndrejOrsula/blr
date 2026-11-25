import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs/promises';
import path from 'node:path';
import { chromium } from '/probe/node_modules/playwright/index.mjs';
import {
  appGraphRevisionFromResponses,
  createPreviewModuleFailureHandler,
  createPreviewModuleUrlMatcher,
  selectPreviewModuleConsoleErrors,
  selectPreviewModuleResponses,
  selectPreviewModuleResponsesForPhase,
} from './preview-module.mjs';
import { assertSettledPreviewTheme, runLayoutAcceptance, runPortableDraftAcceptance } from './layout-acceptance.mjs';
import { assertRequestFailure, unexpectedFailingResponses, assertRustFixtureDiagnostics, assertSuccessfulRunToolchainEvidence, buildCanceledRunRuntimeManifestProof, buildCompletedDecoderWorkerProof, buildCompletedPinnedInputProof, buildCompletedPrepareInputProof, buildCompletedRuntimeAssetProof, closeRuntimeCancellationIntent, consumeInjectedFailureToken, createRuntimeCancellationIntent, expectAbortedRequest, expectCanceledRunRuntimeManifestAbort, expectCompletedDecoderWorkerAbort, expectCompletedPinnedInputAbort, expectCompletedPrepareInputAbort, expectCompletedRuntimeAssetAbort, expectRuntimeCancellationRequest, recordRequestLifecycle, waitForInjectedFailureRunCapture } from './acceptance-oracles.mjs';

const base = process.env.ACCEPTANCE_BASE_URL || 'http://127.0.0.1:4173/blr/';
const livePages = process.env.ACCEPTANCE_SCRIPT === 'live-pages';
const origin = new URL(base).origin;
const out = process.env.EVIDENCE_DIR || '/evidence';
await fs.mkdir(out, { recursive: true });
const examplesFile = JSON.parse(await fs.readFile('/artifact/examples.json', 'utf8'));
const compilerManifestFile = JSON.parse(await fs.readFile('/artifact/compiler/cache-manifest.json', 'utf8'));
const artifactManifestFile = JSON.parse(await fs.readFile('/artifact/artifact-manifest.json', 'utf8'));
const decoderAsset = artifactManifestFile.files.find(item => item.path === 'compiler/brotli-dec-wasm/pkg/brotli_dec_wasm_bg.wasm');
assert.ok(decoderAsset && Number.isSafeInteger(decoderAsset.size) && /^[a-f0-9]{64}$/.test(decoderAsset.sha256), 'artifact manifest must pin the decoder worker asset');
const runtimeManifestFile = JSON.parse(await fs.readFile('/artifact/runtime/manifest.json', 'utf8'));
const runtimeAssets = runtimeManifestFile.files;
const runtimeManifestArtifact = artifactManifestFile.files.find(item => item.path === 'runtime/manifest.json');
assert.ok(Number.isSafeInteger(runtimeManifestArtifact?.size) && /^[a-f0-9]{64}$/.test(runtimeManifestArtifact.sha256 || ''), 'artifact manifest must pin the runtime manifest bytes');
for (const asset of ['blender.js', 'blender.wasm.gz', 'blender.wasm']) {
  assert.ok(Number.isSafeInteger(runtimeAssets?.[asset]?.size) && runtimeAssets[asset].size > 0
    && /^[a-f0-9]{64}$/.test(runtimeAssets[asset].sha256), `runtime manifest must pin ${asset}`);
}
const runtimePinnedAssets = Object.fromEntries(['blender.js', 'blender.wasm.gz', 'blender.wasm'].map(name => {
  const metadata = runtimeAssets[name];
  if (name === 'blender.wasm') return [name, metadata];
  const url = new URL(`runtime/${name}`, base);
  url.searchParams.set('v', metadata.sha256);
  return [name, { ...metadata, url: url.href }];
}));
runtimePinnedAssets['manifest.json'] = {
  ...runtimeManifestArtifact,
  url: new URL('runtime/manifest.json', base).href,
};
const pinnedInputReadSizes = new Map([
  [new URL('compiler/cache-manifest.json', base).href, (await fs.stat('/artifact/compiler/cache-manifest.json')).size],
]);
for (const asset of compilerManifestFile.assets || []) {
  if (['compiler/assets/rustc_opt.wasm.br', 'compiler/assets/wasm32-wasip1.tar.br'].includes(asset.file)) {
    pinnedInputReadSizes.set(new URL(asset.file, base).href, asset.bytes);
  }
}
assert.equal(pinnedInputReadSizes.size, 3, 'artifact must pin the manifest, compiler, and sysroot body sizes');
const sourceRoot = '/source';
assert.equal(examplesFile.schema, 'blr-rust-demo-examples-v2');
assert.equal(examplesFile.helperModule, 'blr_demo.rs');
assert.equal(examplesFile.compilerTarget, 'wasm32-wasip1');
const helperSha256 = crypto.createHash('sha256').update(await fs.readFile(path.join(sourceRoot, 'blr_demo.rs'))).digest('hex');
const authoringLibrary = examplesFile.authoringLibrary;
assert.ok(authoringLibrary && authoringLibrary.file === 'libblr.rlib');
assert.ok(Number.isSafeInteger(authoringLibrary.bytes) && authoringLibrary.bytes > 0);
assert.match(authoringLibrary.sha256 || '', /^[a-f0-9]{64}$/);
assert.equal(authoringLibrary.compilerVersion, 'rustc 1.83.0-dev');
assert.equal(authoringLibrary.target, examplesFile.compilerTarget);
const libraryBytes = await fs.readFile(path.join(sourceRoot, authoringLibrary.file));
assert.equal(libraryBytes.byteLength, authoringLibrary.bytes, 'authoring library size must match the examples manifest');
assert.equal(crypto.createHash('sha256').update(libraryBytes).digest('hex'), authoringLibrary.sha256,
  'authoring library must match the examples manifest digest');
assert.deepEqual(authoringLibrary, {
  ...authoringLibrary,
  rustcAssetSha256: compilerManifestFile.assets.find(asset => asset.file === 'compiler/assets/rustc_opt.wasm.br')?.sha256,
  sysrootAssetSha256: compilerManifestFile.assets.find(asset => asset.file === 'compiler/assets/wasm32-wasip1.tar.br')?.sha256,
}, 'authoring library must name the exact compiler and sysroot assets');
const prepareInputSizes = {
  'examples-manifest': { url: new URL('examples.json', base).href, size: (await fs.stat('/artifact/examples.json')).size },
  'blr-helper': { url: new URL(`blr_demo.rs?v=${helperSha256}`, base).href, size: (await fs.stat('/artifact/blr_demo.rs')).size, sha256: helperSha256 },
  'blr-library': { url: new URL(`${authoringLibrary.file}?v=${authoringLibrary.sha256}`, base).href,
    size: authoringLibrary.bytes, sha256: authoringLibrary.sha256 },
};
assert.equal(examplesFile.helperSha256, helperSha256, 'assembled helper digest must match the checked-in source');
assert.equal(crypto.createHash('sha256').update(await fs.readFile('/artifact/blr_demo.rs')).digest('hex'), helperSha256, 'assembled helper module must match the source digest');
assert.deepEqual(examplesFile.examples.map(({ id }) => id), ['tower', 'orbiting_ring', 'mixed_primitives', 'procedural_heightfield'], 'browser must expose exactly the four maintained Rust examples');
for (const example of examplesFile.examples) {
  assert.match(example.id, /^[a-z][a-z0-9_]{0,63}$/);
  assert.equal(example.source, await fs.readFile(path.join(sourceRoot, 'examples', `${example.id}.rs`), 'utf8'), `${example.id} manifest source must match its Rust file`);
  assert.equal(example.rustEntryPoint, 'scene', `${example.id} must default to the shared scene-function entrypoint`);
  assert.match(example.source, /^pub fn scene\s*\(/m, `${example.id} must export the shared scene function`);
  assert.equal(example.pythonSource, await fs.readFile(path.join(sourceRoot, 'examples', `${example.id}.py`), 'utf8'),
    `${example.id} Python parity source must match its maintained file`);
}
const browser = await chromium.launch({ headless: true, args: ['--no-sandbox', '--disable-dev-shm-usage', '--remote-debugging-port=0'] });
const waitFor = milliseconds => new Promise(resolve => setTimeout(resolve, milliseconds));
let chromeProfile;
let cdpPort;
let chromeCandidates = [];
const chromeReadyDeadline = Date.now() + 10000;
while (Date.now() < chromeReadyDeadline) {
  const candidates = [];
  for (const entry of await fs.readdir('/proc')) {
    if (!/^\d+$/.test(entry)) continue;
    try {
      const cmdline = (await fs.readFile(`/proc/${entry}/cmdline`)).toString().replaceAll('\0', ' ');
      if (cmdline.includes('--type=') || !cmdline.includes('--remote-debugging-port=0')) continue;
      const match = cmdline.match(/--user-data-dir=([^ ]+)/);
      if (match) candidates.push(match[1]);
    } catch {}
  }
  chromeCandidates = candidates;
  if (candidates.length === 1) {
    chromeProfile = candidates[0];
    try { cdpPort = Number((await fs.readFile(path.join(chromeProfile, 'DevToolsActivePort'), 'utf8')).split('\n')[0]); } catch {}
    if (cdpPort > 0) break;
  }
  await waitFor(100);
}
assert.ok(cdpPort > 0, `Playwright-owned Chromium must expose one private CDP endpoint; matchingProfiles=${JSON.stringify(chromeCandidates)}`);
const cdpVersionResponse = await fetch(`http://127.0.0.1:${cdpPort}/json/version`);
assert.equal(cdpVersionResponse.status, 200, 'owned Chromium CDP version endpoint must respond');
const cdpVersion = await cdpVersionResponse.json();
const rawCdp = new WebSocket(cdpVersion.webSocketDebuggerUrl);
await new Promise((resolve, reject) => { rawCdp.addEventListener('open', resolve, { once: true }); rawCdp.addEventListener('error', reject, { once: true }); });
const report = {
  mode: livePages ? 'public-pages-live-smoke' : 'headerless-localhost', base, examples: [], requests: [], responses: [], console: [],
  pageErrors: [], frameEvents: [], workers: [], blockedExternalRequests: [], phases: [], compilerVersions: [], pythonRuns: [], expectedInjectedFailures: [],
  viewports: { desktop: { width: 1365, height: 900 }, mobile: { width: 390, height: 844 } },
  browser: 'pinned Playwright image; headless Chromium; software/browser rendering',
  browserImage: 'mcr.microsoft.com/playwright@sha256:1507cbfc550a63a6b7396791ca4f00df17beb56342d2447b3f106c306f525579',
  examplesManifest: {
    schema: examplesFile.schema, helperSha256: examplesFile.helperSha256,
    authoringLibrary: { file: authoringLibrary.file, bytes: authoringLibrary.bytes, sha256: authoringLibrary.sha256,
      compilerVersion: authoringLibrary.compilerVersion, target: authoringLibrary.target,
      rustcAssetSha256: authoringLibrary.rustcAssetSha256, sysrootAssetSha256: authoringLibrary.sysrootAssetSha256 },
    ids: examplesFile.examples.map(example => example.id), filesMatchManifest: true,
  },
  fetchSignalEvents: [], readerCancelEvents: [], readyEvents: [], completedPinnedInputReads: [], completedPrepareInputReads: [],
  decoderWorkers: [], decoderWorkerTargets: [],
};
const context = await browser.newContext({
  viewport: report.viewports.desktop, deviceScaleFactor: 1, locale: 'en-US', timezoneId: 'UTC',
  colorScheme: 'light', reducedMotion: 'reduce', acceptDownloads: true, serviceWorkers: 'allow',
});
await context.addInitScript(() => {
  window.__blrAcceptanceWorkers = [];
  window.__blrAcceptanceDecoderWorkers = [];
  window.__blrAcceptanceCurrentCaptureStartRequestId = null;
  window.__blrAcceptanceCurrentCaptureIdentity = null;
  window.__blrAcceptanceStreams = new WeakMap();
  window.__blrRuntimeEvents = [];
  let nextFetchId = 1;
  let nextReaderId = 1;
  const isPinnedInputUrl = url => /\/(?:compiler\/cache-manifest\.json|compiler\/assets\/(?:rustc_opt\.wasm\.br|wasm32-wasip1\.tar\.br)|examples\.json|blr_demo\.rs|libblr\.rlib)(?:[?#]|$)/.test(url);
  const isRuntimeManifestUrl = url => { try { return new URL(url).pathname.endsWith('/runtime/manifest.json'); } catch { return false; } };
  const nativeFetch = window.fetch;
  window.fetch = function (...args) {
    const [input, init = {}] = args;
    const url = typeof input === 'string' ? input : input?.url || String(input);
    const signal = init.signal || input?.signal || null;
    const fetchRecord = {
      fetchId: nextFetchId++, url,
      captureStartRequestId: window.__blrAcceptanceCurrentCaptureStartRequestId,
      appRunId: window.__blrPlayground?.activeRun ?? null,
      runtimeRunId: new URL(location.href).searchParams.get('run'),
      signal,
    };
    const promise = Reflect.apply(nativeFetch, this, args);
    promise.then(response => {
      if (response.body) window.__blrAcceptanceStreams.set(response.body, fetchRecord);
    if (isPinnedInputUrl(url) || url.includes('/runtime/blender.') || isRuntimeManifestUrl(url)) void window.__blrAcceptanceTraceFetch?.({ event: 'response', fetchId: fetchRecord.fetchId, url, captureStartRequestId: fetchRecord.captureStartRequestId, appRunId: fetchRecord.appRunId, runtimeRunId: fetchRecord.runtimeRunId, signalAborted: signal?.aborted ?? false, status: response.status });
    }, error => {
      if (isPinnedInputUrl(url) || url.includes('/runtime/blender.') || isRuntimeManifestUrl(url)) void window.__blrAcceptanceTraceFetch?.({ event: 'rejected', fetchId: fetchRecord.fetchId, url, captureStartRequestId: fetchRecord.captureStartRequestId, appRunId: fetchRecord.appRunId, runtimeRunId: fetchRecord.runtimeRunId, signalAborted: signal?.aborted ?? false, errorName: error?.name || null, errorMessage: error?.message || String(error) });
    });
  if (isPinnedInputUrl(url) || url.includes('/runtime/blender.') || isRuntimeManifestUrl(url)) void window.__blrAcceptanceTraceFetch?.({ event: 'start', fetchId: fetchRecord.fetchId, url, captureStartRequestId: fetchRecord.captureStartRequestId, appRunId: fetchRecord.appRunId, runtimeRunId: fetchRecord.runtimeRunId, signalAborted: signal?.aborted ?? false });
    return promise;
  };
  const nativeGetReader = ReadableStream.prototype.getReader;
  ReadableStream.prototype.getReader = function (...args) {
    const reader = Reflect.apply(nativeGetReader, this, args);
    const cancel = reader.cancel;
    const read = reader.read;
    const fetchRecord = window.__blrAcceptanceStreams.get(this) || null;
    const captureManifestDigest = fetchRecord && isRuntimeManifestUrl(fetchRecord.url);
    const readerId = nextReaderId++;
    let bytesRead = 0;
    const manifestChunks = captureManifestDigest ? [] : null;
    reader.read = function (...readArgs) {
      const promise = Reflect.apply(read, this, readArgs);
      promise.then(async result => {
        bytesRead += result.value?.byteLength || 0;
        if (captureManifestDigest && result.value?.byteLength) manifestChunks.push(result.value.slice());
        if (result.done && fetchRecord) {
          const detail = { event: 'read-complete', readerId, fetchId: fetchRecord.fetchId, url: fetchRecord.url, captureStartRequestId: fetchRecord.captureStartRequestId, appRunId: fetchRecord.appRunId, runtimeRunId: fetchRecord.runtimeRunId, signalAborted: fetchRecord.signal?.aborted ?? false, bytesRead };
          if (captureManifestDigest) {
            try {
              const bytes = new Uint8Array(bytesRead);
              let offset = 0;
              for (const chunk of manifestChunks) { bytes.set(chunk, offset); offset += chunk.byteLength; }
              const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', bytes));
              detail.sha256 = Array.from(digest, byte => byte.toString(16).padStart(2, '0')).join('');
            } catch (error) { detail.sha256Error = error?.message || String(error); }
          }
          void window.__blrAcceptanceTraceReaderCancel?.(detail);
        }
      }, error => {
        if (fetchRecord) void window.__blrAcceptanceTraceReaderCancel?.({ event: 'read-error', readerId, fetchId: fetchRecord.fetchId, url: fetchRecord.url, captureStartRequestId: fetchRecord.captureStartRequestId, appRunId: fetchRecord.appRunId, runtimeRunId: fetchRecord.runtimeRunId, signalAborted: fetchRecord.signal?.aborted ?? false, bytesRead, errorName: error?.name || null, errorMessage: error?.message || String(error) });
      });
      return promise;
    };
    reader.cancel = function (...cancelArgs) {
      if (fetchRecord) void window.__blrAcceptanceTraceReaderCancel?.({ event: 'reader-cancel', readerId, fetchId: fetchRecord.fetchId, url: fetchRecord.url, captureStartRequestId: fetchRecord.captureStartRequestId, appRunId: fetchRecord.appRunId, runtimeRunId: fetchRecord.runtimeRunId, signalAborted: fetchRecord.signal?.aborted ?? false });
      return Reflect.apply(cancel, this, cancelArgs);
    };
    return reader;
  };
  window.addEventListener('message', event => {
    if (event.data?.channel === 'blr-demo' || event.data?.channel === 'blr-scene-v1') {
      let sourceUrl = null;
      try { sourceUrl = event.source?.location?.href || null; } catch {}
      window.__blrRuntimeEvents.push({ ...event.data, __acceptanceSourceUrl: sourceUrl });
    }
    if (event.data?.channel === 'blr-acceptance-worker') window.__blrAcceptanceWorkers.push(event.data);
  });
  if (typeof window.Worker !== 'function') return;
  const NativeWorker = window.Worker;
  window.Worker = new Proxy(NativeWorker, {
    construct(target, args, newTarget) {
      const sourceUrl = new URL(String(args[0]), location.href).href;
      const isDecoder = new URL(sourceUrl).pathname.endsWith('/compiler/decode-worker.js');
      const decoderId = isDecoder ? `decoder-worker-${crypto.randomUUID()}` : null;
      const options = isDecoder ? { ...(args[1] || {}), name: `${args[1]?.name || 'blr-pinned-toolchain-decoder'}|${decoderId}` } : args[1];
      const record = { channel: 'blr-acceptance-worker', event: 'created', frame: location.href, crossOriginIsolated, sharedArrayBuffer: typeof SharedArrayBuffer !== 'undefined', script: String(args[0]), options: options || null };
      window.__blrAcceptanceWorkers.push(record);
      if (window.parent !== window) {
        try { window.parent.postMessage(record, location.origin); } catch {}
      }
      const worker = Reflect.construct(target, isDecoder ? [args[0], options] : args, newTarget);
      if (isDecoder) {
        const decoderRecord = {
          id: decoderId, name: options.name, scriptUrl: sourceUrl, targetUrl: sourceUrl,
          frameId: window.__blrAcceptanceCurrentCaptureIdentity?.frameId ?? null,
          documentGeneration: window.__blrAcceptanceCurrentCaptureIdentity?.documentGeneration ?? null,
          runId: window.__blrPlayground?.activeRun ?? null,
          captureStartRequestId: window.__blrAcceptanceCurrentCaptureStartRequestId,
          init: null, expectedAsset: null, messages: [],
        };
        window.__blrAcceptanceDecoderWorkers.push(decoderRecord);
        const nativePostMessage = worker.postMessage.bind(worker);
        worker.postMessage = (message, transfer) => {
          if (message?.type === 'init') {
            decoderRecord.init = { type: message.type, asset: message.asset, decoderUrl: message.decoderUrl, decoderBytes: message.decoderBytes, decoderSha256: message.decoderSha256 };
            decoderRecord.expectedAsset = message.asset;
          }
          return transfer === undefined ? nativePostMessage(message) : nativePostMessage(message, transfer);
        };
        worker.addEventListener('message', event => {
          const data = event.data || {};
          decoderRecord.messages.push({ type: data.type || null, phase: data.phase || null, state: data.state || null, asset: data.asset || null, loadedBytes: data.loadedBytes ?? null, totalBytes: data.totalBytes ?? null, byteLength: data.bytes?.byteLength ?? null, error: data.error || null });
        });
      }
      const terminate = worker.terminate.bind(worker);
      Object.defineProperty(worker, 'terminate', {
        configurable: true,
        value() {
          record.event = 'terminated';
          if (window.parent !== window) {
            try { window.parent.postMessage({ ...record }, location.origin); } catch {}
          }
          return terminate();
        },
      });
      return worker;
    },
  });
});
await context.route('**/*', async route => {
  const url = route.request().url();
  if (new URL(url).origin === origin) return route.continue();
  report.blockedExternalRequests.push(url);
  return route.abort('blockedbyclient');
});
const page = await context.newPage();
const cdpWaiters = new Map();
const cdpSessions = new Map();
let nextCdpCommand = 0;
function cdpSend(method, params = {}, sessionId = null) {
  return new Promise((resolve, reject) => {
    const id = ++nextCdpCommand;
    const timer = setTimeout(() => { cdpWaiters.delete(id); reject(new Error(`CDP ${method} command timed out`)); }, 5000);
    cdpWaiters.set(id, { resolve, reject, timer, method });
    rawCdp.send(JSON.stringify({ id, method, params, ...(sessionId ? { sessionId } : {}) }));
  });
}
rawCdp.addEventListener('message', event => {
  let packet;
  try { packet = JSON.parse(event.data); } catch (error) { (report.cdpErrors ||= []).push(`invalid CDP JSON: ${error}`); return; }
  if (packet.id && cdpWaiters.has(packet.id)) {
    const waiter = cdpWaiters.get(packet.id);
    cdpWaiters.delete(packet.id); clearTimeout(waiter.timer);
    if (packet.error) waiter.reject(new Error(`CDP ${waiter.method}: ${packet.error.message}`));
    else waiter.resolve(packet.result || {});
    return;
  }
  if (packet.method === 'Target.attachedToTarget') {
    const { sessionId, targetInfo, waitingForDebugger } = packet.params;
    const target = { targetId: targetInfo.targetId, sessionId, type: targetInfo.type, targetUrl: targetInfo.url, targetTitle: targetInfo.title, workerName: null, requests: [] };
    report.decoderWorkerTargets.push(target);
    cdpSessions.set(sessionId, target);
    void (async () => {
      await cdpSend('Network.enable', {}, sessionId);
      await cdpSend('Runtime.enable', {}, sessionId);
      const evaluation = await cdpSend('Runtime.evaluate', { expression: 'self.name', returnByValue: true }, sessionId);
      target.workerName = evaluation.result?.value ?? null;
      await cdpSend('Runtime.runIfWaitingForDebugger', {}, sessionId);
    })().catch(error => {
      (report.cdpErrors ||= []).push(`worker target ${target.targetId}: ${error.stack || error}`);
      if (waitingForDebugger) void cdpSend('Runtime.runIfWaitingForDebugger', {}, sessionId).catch(() => {});
    });
    return;
  }
  const target = cdpSessions.get(packet.sessionId);
  if (!target) return;
  if (packet.method === 'Network.requestWillBeSent') {
    const p = packet.params;
    target.requests.push({ requestId: p.requestId, url: p.request.url, method: p.request.method, response: null, terminal: null });
  } else if (packet.method === 'Network.responseReceived') {
    const p = packet.params;
    const request = target.requests.find(item => item.requestId === p.requestId);
    if (request) request.response = { status: p.response.status, fromServiceWorker: p.response.fromServiceWorker === true };
  } else if (packet.method === 'Network.loadingFinished' || packet.method === 'Network.loadingFailed') {
    const p = packet.params;
    const request = target.requests.find(item => item.requestId === p.requestId);
    if (request) request.terminal = packet.method === 'Network.loadingFailed'
      ? { event: packet.method, errorText: p.errorText, canceled: p.canceled === true }
      : { event: packet.method, encodedDataLength: p.encodedDataLength };
  }
});
await cdpSend('Target.setDiscoverTargets', { discover: true });
const initialTargets = await cdpSend('Target.getTargets');
const pageTargets = (initialTargets.targetInfos || []).filter(item => item.type === 'page' && item.url === 'about:blank');
assert.equal(pageTargets.length, 1, 'owned Chromium must expose exactly one initial page target');
await cdpSend('Target.autoAttachRelated', { targetId: pageTargets[0].targetId, waitForDebuggerOnStart: true, filter: [{ type: 'worker', exclude: false }] });
const requestRecords = new Map();
const injectedFailureTokens = [];
const frameIds = new WeakMap();
let nextRequestId = 1;
let nextFrameId = 1;
let nextOracleEvent = 1;
let mainDocumentGeneration = 0;
let activeRunCapture = null;
const activeRunCancellationIntents = [];
report.requestOracleTrace = [];
function traceRequestOracle(event, details = {}) {
  report.requestOracleTrace.push({ eventSequence: nextOracleEvent++, elapsedMs: Math.round(performance.now()), event, ...details });
}
function frameId(frame) {
  if (!frameIds.has(frame)) frameIds.set(frame, nextFrameId++);
  return frameIds.get(frame);
}
function observerIdentity(frame) {
  const isMainFrame = frame === page.mainFrame();
  return {
    frameId: frameId(frame),
    documentGeneration: isMainFrame ? mainDocumentGeneration : null,
    runtimeRunId: isMainFrame ? null : frameRunId(frame),
    captureStartRequestId: isMainFrame ? activeRunCapture?.startRequestId ?? null : null,
    appRunId: isMainFrame ? activeRunCapture?.runId ?? null : null,
  };
}
function recordObserverEvent(target, frame, detail) {
  const event = { eventSequence: nextOracleEvent++, ...observerIdentity(frame), frameUrl: frame.url(), ...detail };
  if (activeRunCapture && event.captureStartRequestId === activeRunCapture.startRequestId) {
    event.appRunId = activeRunCapture.runId ?? event.appRunId;
    event.frameId = activeRunCapture.frameId;
    event.documentGeneration = activeRunCapture.documentGeneration;
  }
  target.push(event);
}
await context.exposeBinding('__blrAcceptanceTraceFetch', (source, detail) => {
  recordObserverEvent(report.fetchSignalEvents, source.frame, detail);
});
await context.exposeBinding('__blrAcceptanceTraceReaderCancel', (source, detail) => {
  recordObserverEvent(report.readerCancelEvents, source.frame, detail);
});
function frameRunId(frame) {
  try { return new URL(frame.url()).searchParams.get('run'); } catch { return null; }
}
async function snapshotDecoderWorkers() {
  const current = await page.evaluate(() => window.__blrAcceptanceDecoderWorkers || []).catch(() => []);
  const known = new Set(report.decoderWorkers.map(worker => worker.id));
  for (const worker of current) if (!known.has(worker.id)) {
    report.decoderWorkers.push(worker);
    known.add(worker.id);
  }
}
function addExpectedAbort(record, cause) {
  try { expectAbortedRequest(record, cause); }
  catch (error) { (report.requestOracleErrors ||= []).push(error.message); }
}
function expectPendingMainFrameSuperseded() {
  const mainFrame = page.mainFrame();
  const identity = frameId(mainFrame);
  traceRequestOracle('main-document-supersession-check', { frameId: identity, mainDocumentGeneration });
  for (const record of requestRecords.values()) {
    let skipReason = null;
    if (record.frameId !== identity) skipReason = 'other-frame';
    else if (record.documentGeneration !== mainDocumentGeneration) skipReason = 'other-document-generation';
    else if (record.settled) skipReason = 'already-terminal';
    if (skipReason) {
      if (record.frameId === identity && record.documentGeneration === mainDocumentGeneration) {
        traceRequestOracle('supersession-skip', { requestId: record.requestId, frameId: record.frameId, requestDocumentGeneration: record.documentGeneration, mainDocumentGeneration, settled: record.settled, skipReason });
      }
      continue;
    }
    addExpectedAbort(record, { kind: 'document-replaced', frameId: identity, documentGeneration: mainDocumentGeneration, navigationId: mainDocumentGeneration + 1 });
    traceRequestOracle('supersession-expected', { requestId: record.requestId, frameId: record.frameId, documentGeneration: record.documentGeneration, navigationId: mainDocumentGeneration + 1 });
  }
}
function expectPendingRunCanceled(runId, runtimeRunId = null) {
  traceRequestOracle('run-cancellation-expectation-check', { runId, runtimeRunId });
  for (const record of requestRecords.values()) {
    if (record.settled) continue;
    const sameAppRun = record.runId === runId;
    const sameRuntimeRun = runtimeRunId && record.runtimeRunId === runtimeRunId;
    if (!sameAppRun && !sameRuntimeRun) continue;
    addExpectedAbort(record, { kind: 'run-cancel', frameId: record.frameId, runId, runtimeRunId });
    traceRequestOracle('run-cancellation-expected', { requestId: record.requestId, frameId: record.frameId, runId, runtimeRunId });
  }
}
function beginRuntimeCancellationIntent({ runId, runtimeRunId, frameId: runtimeFrameId }) {
  const intent = createRuntimeCancellationIntent({ firstRequestId: nextRequestId, runId, runtimeRunId, frameId: runtimeFrameId });
  activeRunCancellationIntents.push(intent);
  traceRequestOracle('runtime-run-cancellation-intent-begin', {
    runId, runtimeRunId, frameId: runtimeFrameId, firstRequestId: intent.firstRequestId,
  });
  return intent;
}
function finishRuntimeCancellationIntent(intent) {
  closeRuntimeCancellationIntent(intent, nextRequestId - 1);
  const index = activeRunCancellationIntents.indexOf(intent);
  assert.notEqual(index, -1, 'finished runtime cancellation intent must be active');
  activeRunCancellationIntents.splice(index, 1);
  traceRequestOracle('runtime-run-cancellation-intent-end', {
    runId: intent.runId, runtimeRunId: intent.runtimeRunId, frameId: intent.frameId,
    firstRequestId: intent.firstRequestId, lastRequestId: intent.lastRequestId,
  });
}
async function beginRunCapture() {
  activeRunCapture = { startRequestId: nextRequestId, frameId: frameId(page.mainFrame()), documentGeneration: mainDocumentGeneration, runId: null };
  await page.evaluate(identity => {
    window.__blrAcceptanceCurrentCaptureStartRequestId = identity.startRequestId;
    window.__blrAcceptanceCurrentCaptureIdentity = identity;
  }, activeRunCapture);
  return activeRunCapture;
}
function injectedFailureScope() {
  assert.ok(activeRunCapture, 'intentional injected failures must originate during one captured app run');
  return {
    captureStartRequestId: activeRunCapture.startRequestId,
    expectedFrameId: activeRunCapture.frameId,
    expectedDocumentGeneration: activeRunCapture.documentGeneration,
    expectedRunId: activeRunCapture.runId,
    expectedRuntimeRunId: null,
  };
}
async function captureActiveRun(capture) {
  const runId = await page.evaluate(() => window.__blrPlayground?.activeRun ?? null);
  assert.ok(Number.isSafeInteger(runId), 'run button must start one identified app run');
  capture.runId = runId;
  for (const injection of injectedFailureTokens) {
    if (injection.captureStartRequestId === capture.startRequestId) injection.expectedRunId = runId;
  }
  for (const record of requestRecords.values()) {
    if (record.requestId >= capture.startRequestId && record.frameId === capture.frameId) record.runId = runId;
  }
  for (const record of [...report.fetchSignalEvents, ...report.readerCancelEvents]) {
    if (record.captureStartRequestId === capture.startRequestId) {
      record.appRunId = runId;
      record.frameId = capture.frameId;
      record.documentGeneration = capture.documentGeneration;
    }
  }
  await page.evaluate(({ captureStartRequestId, runId, frameId, documentGeneration }) => {
    if (window.__blrAcceptanceCurrentCaptureIdentity?.startRequestId === captureStartRequestId) {
      window.__blrAcceptanceCurrentCaptureIdentity.runId = runId;
    }
    for (const worker of window.__blrAcceptanceDecoderWorkers || []) {
      if (worker.captureStartRequestId === captureStartRequestId) Object.assign(worker, { runId, frameId, documentGeneration });
    }
  }, { captureStartRequestId: capture.startRequestId, runId, frameId: capture.frameId, documentGeneration: capture.documentGeneration });
  return runId;
}
page.on('request', request => {
  let frame;
  try { frame = request.frame(); } catch { frame = null; }
  const isMainFrame = frame === page.mainFrame();
  const record = {
    requestId: nextRequestId++, url: request.url(), method: request.method(), resourceType: request.resourceType(), isNavigationRequest: request.isNavigationRequest(),
    frame: safeFrameUrl(request), frameId: frame ? frameId(frame) : null,
    documentGeneration: isMainFrame ? mainDocumentGeneration : null,
    runtimeRunId: frame ? frameRunId(frame) : null,
    runId: null, captureStartRequestId: isMainFrame ? activeRunCapture?.startRequestId ?? null : null, settled: false,
  };
  if (isMainFrame && activeRunCapture?.runId !== null) record.runId = activeRunCapture?.runId ?? null;
  requestRecords.set(request, record);
  report.requests.push(record);
  for (const intent of activeRunCancellationIntents) {
    if (expectRuntimeCancellationRequest(record, intent)) {
      traceRequestOracle('run-cancellation-expected', {
        requestId: record.requestId, frameId: record.frameId, runId: intent.runId,
        runtimeRunId: intent.runtimeRunId, intentFirstRequestId: intent.firstRequestId,
      });
    }
  }
  traceRequestOracle('request', { requestId: record.requestId, url: record.url, frameId: record.frameId, documentGeneration: record.documentGeneration, runtimeRunId: record.runtimeRunId, runId: record.runId });
});
page.on('response', response => {
  const record = requestRecords.get(response.request());
  report.responses.push({ url: response.url(), status: response.status(), fromServiceWorker: response.fromServiceWorker(), requestId: record?.requestId ?? null });
});
page.on('requestfailed', request => {
  const item = requestRecords.get(request);
  if (!item) {
    (report.requestOracleErrors ||= []).push(`requestfailed event had no exact Request identity: ${request.url()}`);
    return;
  }
  const failure = request.failure()?.errorText || 'unknown';
  recordRequestLifecycle(item, 'requestfailed', { failure });
  traceRequestOracle('requestfailed', { requestId: item.requestId, failure, frameId: item.frameId, documentGeneration: item.documentGeneration, currentMainDocumentGeneration: mainDocumentGeneration, expectedAbort: item.expectedAbort || null });
});
page.on('requestfinished', request => { const record = requestRecords.get(request); if (record) { recordRequestLifecycle(record, 'requestfinished'); traceRequestOracle('requestfinished', { requestId: record.requestId, frameId: record.frameId, documentGeneration: record.documentGeneration }); } });
page.on('response', response => {
  const request = response.request();
  const record = requestRecords.get(request);
  if (!record) return;
  recordRequestLifecycle(record, 'response', { status: response.status() });
  record.fromServiceWorker = response.fromServiceWorker();
  let injection = null;
  const token = response.headers()['x-blr-acceptance-failure-token'];
  if (token) {
    try { injection = consumeInjectedFailureToken(injectedFailureTokens, record, { token, status: response.status() }); }
    catch (error) { (report.requestOracleErrors ||= []).push(error.message); }
  }
  traceRequestOracle('response', { requestId: record.requestId, status: response.status(), fromServiceWorker: response.fromServiceWorker(), frameId: record.frameId, documentGeneration: record.documentGeneration, injectedFailure: injection ? { token: injection.token, kind: injection.kind } : null });
});
page.on('console', message => report.console.push({ type: message.type(), text: message.text(), location: message.location() }));
page.on('pageerror', error => report.pageErrors.push(error.message));
page.on('frameattached', frame => report.frameEvents.push({ type: 'attached', url: frame.url(), frameId: frameId(frame), runtimeRunId: frameRunId(frame) }));
page.on('framedetached', frame => {
  const identity = frameId(frame);
  const runtimeRunId = frameRunId(frame);
  report.frameEvents.push({ type: 'detached', url: frame.url(), frameId: identity, runtimeRunId });
  if (!runtimeRunId) return;
  for (const record of requestRecords.values()) {
    if (!record.settled && record.frameId === identity && record.runtimeRunId === runtimeRunId) {
      addExpectedAbort(record, { kind: 'runtime-frame-detached', frameId: identity, runtimeRunId });
    }
  }
});
page.on('framenavigated', frame => {
  if (frame === page.mainFrame()) {
    mainDocumentGeneration++;
    traceRequestOracle('main-frame-navigated', { frameId: frameId(frame), mainDocumentGeneration, url: frame.url() });
  }
});
function safeFrameUrl(request) { try { return request.frame().url(); } catch { return null; } }
async function reloadPage(label, options = { waitUntil: 'domcontentloaded' }) {
  await snapshotDecoderWorkers();
  traceRequestOracle('navigation-begin', { kind: 'reload', label, frameId: frameId(page.mainFrame()), mainDocumentGeneration });
  const response = await page.reload(options);
  traceRequestOracle('navigation-end', { kind: 'reload', label, status: response?.status() ?? null, frameId: frameId(page.mainFrame()), mainDocumentGeneration });
  return response;
}

async function waitReady() {
  await page.waitForFunction(() => {
    const button = document.querySelector('#run-button');
    const phaseText = document.querySelector('#phase')?.textContent;
    return (window.__blrPlayground?.ready === true && button && !button.disabled) || phaseText === 'Unavailable';
  }, undefined, { timeout: 60000 });
  if (await page.locator('#phase').innerText() === 'Unavailable') {
    throw new Error(`playground startup failed: ${await page.locator('#runtime-note').innerText()}`);
  }
  assert.equal(await page.locator('#phase').innerText(), 'Ready');
  report.readyEvents.push({
    eventSequence: nextOracleEvent++, frameId: frameId(page.mainFrame()), documentGeneration: mainDocumentGeneration,
    ready: await page.evaluate(() => window.__blrPlayground?.ready === true),
    requestCount: nextRequestId - 1,
  });
}

async function selectHeadlessGlbMode() {
  await page.locator('#mode-glb').click();
  assert.equal(await page.locator('#mode-glb').getAttribute('aria-pressed'), 'true', 'acceptance must explicitly select the headless GLB path');
  assert.equal(await page.locator('#mode-blender').getAttribute('aria-pressed'), 'false');
  assert.match(await page.locator('#mode-help').innerText(), /headless preview/i, 'GLB mode must identify the supported headless preview path');
  assert.equal(await page.locator('#blender-gui-host iframe').count(), 0, 'headless acceptance must not start the Blender GUI');
  // Without WebGPU support Blender mode is disabled, and only its support recheck stays in GLB mode.
  const blenderSelectable = await page.locator('#mode-blender').isEnabled();
  if (blenderSelectable) {
    assert.equal(await page.locator('#start-blender').isHidden(), true, 'inactive Blender control start-blender must be hidden');
  } else {
    assert.equal(await page.locator('#start-blender').isVisible(), true, 'the Blender support recheck must stay reachable while Blender mode is unavailable');
    assert.equal(await page.locator('#start-blender').innerText(), 'Check Blender support again');
  }
  for (const id of ['snapshot-glb', 'clear-generated', 'close-blender', 'fullscreen-blender']) {
    assert.equal(await page.locator(`#${id}`).isHidden(), true, `inactive Blender control ${id} must be hidden`);
  }
  report.phases.push({ name: 'explicit-headless-glb-mode', selected: 'glb', guiFrames: 0, blenderSelectable });
}

async function captureRunPresentation(language) {
  const original = await page.evaluate(() => ({ hash: location.hash, x: scrollX, y: scrollY }));
  try {
    for (const theme of ['light', 'dark']) {
      await page.evaluate(theme => { location.hash = theme; }, theme);
      await page.waitForFunction(theme => document.documentElement.dataset.theme === theme, theme);
      // A preceding Playwright screenshot temporarily hides carets with an injected style.
      // Wait for that style to be restored before reading the editor's real computed state.
      await page.waitForFunction(() => getComputedStyle(document.querySelector('#source-editor')).caretColor !== 'rgba(0, 0, 0, 0)');
      const observed = await page.evaluate(() => {
        const editor = document.querySelector('#source-editor');
        const overlay = document.querySelector('#source-highlight');
        const style = element => {
          const s = getComputedStyle(element);
          return Object.fromEntries(['fontFamily', 'fontSize', 'lineHeight', 'padding', 'tabSize', 'whiteSpace', 'wordBreak', 'letterSpacing'].map(key => [key, s[key]]));
        };
        const before = { top: editor.scrollTop, left: editor.scrollLeft };
        editor.scrollTop = 40; editor.scrollLeft = 80;
        editor.dispatchEvent(new Event('scroll'));
        const sync = editor.scrollTop === overlay.scrollTop && editor.scrollLeft === overlay.scrollLeft;
        editor.scrollTop = before.top; editor.scrollLeft = before.left;
        editor.dispatchEvent(new Event('scroll'));
        return {
          source: editor.value, highlighted: overlay.textContent,
          spans: overlay.querySelectorAll('span').length,
          ariaHidden: overlay.getAttribute('aria-hidden'), pointerEvents: getComputedStyle(overlay).pointerEvents,
          caretColor: getComputedStyle(editor).caretColor, textColor: getComputedStyle(editor).color,
          editorStyle: style(editor), overlayStyle: style(overlay), sync,
          // Visible entries sit in a group's own <pre> children; folded ones in closed toggles.
          groups: [...document.querySelectorAll('#diagnostics > details')].map(group => ({
            open: group.open, summary: group.querySelector(':scope > summary').textContent,
            entries: [...group.querySelectorAll(':scope > pre')].map(pre => pre.textContent).join(''),
            folds: [...group.querySelectorAll(':scope > details.diagnostic-fold')].map(fold => ({
              open: fold.open, summary: fold.querySelector(':scope > summary').textContent,
              entries: fold.querySelector(':scope > pre').textContent,
            })),
          })),
          text: document.querySelector('#diagnostics').textContent,
          innerText: document.querySelector('#diagnostics').innerText,
          metrics: Object.fromEntries([...document.querySelectorAll('.run-metrics dd')].map(cell => [cell.id, cell.textContent])),
        };
      });
      assert.equal(observed.highlighted, observed.source + (observed.source.endsWith('\n') ? ' ' : ''));
      assert.ok(observed.spans > 0, `${language} source must have highlighted tokens`);
      assert.deepEqual(observed.editorStyle, observed.overlayStyle);
      assert.equal(observed.ariaHidden, 'true');
      assert.equal(observed.pointerEvents, 'none');
      assert.notEqual(observed.caretColor, 'rgba(0, 0, 0, 0)');
      assert.equal(observed.textColor, 'rgba(0, 0, 0, 0)');
      assert.ok(observed.sync, 'overlay must track both scroll axes');
      assert.ok(observed.groups.length > 0 && observed.groups.every(group => group.open));
      for (const group of observed.groups) {
        for (const entry of group.entries.trimEnd().split('\n')) {
          assert.ok(observed.text.includes(entry) && observed.innerText.includes(entry));
        }
        // Folded entries stay complete in textContent; innerText of closed toggles is not relied on.
        for (const fold of group.folds) {
          assert.equal(fold.open, false, `${fold.summary} must start closed`);
          assert.match(fold.summary, /^(?:Benign Blender startup notices|Linker command) · \d+\n$/);
          for (const entry of fold.entries.trimEnd().split('\n')) assert.ok(observed.text.includes(entry));
        }
      }
      const foldSummaries = observed.groups.flatMap(group => group.folds.map(fold => `${group.summary.split(' · ')[0]}: ${fold.summary.trim()}`));
      assert.ok(foldSummaries.some(summary => summary.startsWith('Blender: Benign Blender startup notices · ')), `${language}: headless startup notices must fold`);
      if (language === 'rust') assert.ok(foldSummaries.some(summary => summary.startsWith('Compiler: Linker command · ')), 'the linker command must fold');
      const durationIds = ['metric-compile', 'metric-guest', 'metric-blender', 'metric-preview'];
      const sizeIds = ['metric-wasm', 'metric-commands', 'metric-glb'];
      assert.deepEqual(Object.keys(observed.metrics), [...durationIds, ...sizeIds]);
      // Python runs have no Rust phases, guest module or scene commands.
      const notProduced = language === 'python' ? ['metric-compile', 'metric-guest', 'metric-wasm', 'metric-commands'] : [];
      for (const [id, value] of Object.entries(observed.metrics)) {
        if (notProduced.includes(id)) assert.equal(value, '—', `${language}: ${id}`);
        else assert.match(value, durationIds.includes(id) ? /^\d+\.\d{2} s$/ : /^(?:\d+ B|\d+\.\d (?:KiB|MiB))$/, `${language}: ${id}`);
      }
      await page.evaluate(() => window.scrollTo(0, 0));
      const file = `highlight-${language}-${theme}.png`;
      await page.screenshot({ path: path.join(out, file), fullPage: true, caret: 'initial' });
      (report.runPresentation ??= []).push({ language, theme, file, metrics: observed.metrics, groups: observed.groups.map(group => group.summary), folds: foldSummaries, scrollSync: observed.sync });
    }
  } finally {
    await page.evaluate(original => { location.hash = original.hash; window.scrollTo(original.x, original.y); }, original);
  }
}

async function runToTerminal(timeout = 300000) {
  await page.waitForFunction(() => ['Complete', 'Complete · download available', 'Run failed', 'Canceled'].includes(document.querySelector('#phase')?.textContent), undefined, { timeout });
  return page.locator('#phase').innerText();
}

async function runCurrentSource(label, expectedState = 'Complete', timeout = 300000, triggerRun = () => page.locator('#run-button').click(), selectedLanguage = 'rust') {
  assert.equal(await page.locator('#language-select').inputValue(), selectedLanguage,
    `${label}: selected language must match the run contract`);
  const eventOffset = await page.evaluate(() => window.__blrRuntimeEvents.length);
  const capture = await beginRunCapture();
  await triggerRun();
  const runId = await captureActiveRun(capture);
  let state;
  try { state = await runToTerminal(timeout); }
  finally {
    if (activeRunCapture === capture) activeRunCapture = null;
    await page.evaluate(() => { window.__blrAcceptanceCurrentCaptureStartRequestId = null; window.__blrAcceptanceCurrentCaptureIdentity = null; }).catch(() => {});
  }
  const diagnosticsBeforeResult = await page.locator('#diagnostics').innerText();
  assert.equal(state, expectedState, `${label}: expected phase ${expectedState}, got ${state}; diagnostics: ${diagnosticsBeforeResult.slice(-4000)}`);
  const events = await page.evaluate(offset => window.__blrRuntimeEvents.slice(offset), eventOffset);
  const resultEvent = events.findLast(event => event.type === 'result' && event.channel === 'blr-scene-v1');
  if (expectedState === 'Complete') {
    assert.ok(resultEvent, `${label}: actual Blender runtime must return a scene result event`);
    assert.equal(resultEvent.identity?.module, '_blr_browser_probe');
    assert.equal(resultEvent.identity?.origin, 'built-in');
    assert.equal(resultEvent.identity?.function_module, '_blr_browser_probe');
    assert.equal(resultEvent.identity?.has_file, false);
    assert.deepEqual(resultEvent.identity?.blender_version, [5, 2, 2]);
    assert.match(resultEvent.identity?.python_version || '', /^3\.13\./);
    assert.equal(resultEvent.identity?.blender_build_hash, 'd13f752e3b9c');
    assert.equal(resultEvent.identity?.inventory_unchanged, true);
    assert.equal(await page.locator('iframe[src*="runtime-frame.html"]').count(), 0, 'runtime iframe must be cleaned after success');
  }
  const diagnostics = diagnosticsBeforeResult;
  if (expectedState === 'Complete') {
    const evidence = assertSuccessfulRunToolchainEvidence(label, selectedLanguage, diagnostics, resultEvent.identity?.python_version);
    if (selectedLanguage === 'rust') report.compilerVersions.push({ label, line: evidence.compilerLine });
    else report.pythonRuns.push({ label, pythonVersion: evidence.pythonVersion, blenderVersion: resultEvent.identity?.blender_version });
  }
  report.phases.push({ name: label, runId, frameId: capture.frameId, documentGeneration: capture.documentGeneration, state, diagnostics: diagnostics.slice(-8000), runtimeEvents: events });
  return state;
}

function classifyCompletedPrepareInputAbort(record) {
  const proof = buildCompletedPrepareInputProof(record, {
    requests: report.requests, fetchEvents: report.fetchSignalEvents, readerEvents: report.readerCancelEvents,
    readyEvents: report.readyEvents, expectedInputs: prepareInputSizes,
  });
  if (!proof) return false;
  expectCompletedPrepareInputAbort(record, proof);
  report.completedPrepareInputReads.push(proof);
  return true;
}

function classifyCompletedPinnedInputAbort(record) {
  const expectedBytes = pinnedInputReadSizes.get(record.url);
  if (!expectedBytes) return false;
  const proof = buildCompletedPinnedInputProof(record, {
    requests: report.requests,
    fetchEvents: report.fetchSignalEvents,
    readerEvents: report.readerCancelEvents,
    phases: report.phases,
    expectedBytes,
  });
  if (!proof) return false;
  expectCompletedPinnedInputAbort(record, proof);
  for (const item of [...report.fetchSignalEvents, ...report.readerCancelEvents]) {
    if (item.fetchId === proof.fetchId && item.url === record.url && item.frameId === record.frameId
      && item.documentGeneration === record.documentGeneration && item.appRunId === record.runId
      && item.captureStartRequestId === record.captureStartRequestId) item.playwrightRequestId = record.requestId;
  }
  report.completedPinnedInputReads.push({ requestId: record.requestId, ...proof });
  return true;
}

async function setSource(source) {
  await page.locator('#source-editor').fill(source);
}

async function selectEditor({ exampleId, language = 'rust', entryPoint }) {
  await page.locator('#example-select').selectOption(exampleId);
  if (await page.locator('#language-select').inputValue() !== language) {
    await page.locator('#language-select').selectOption(language);
  }
  if (language === 'rust' && entryPoint) {
    await page.locator('#entrypoint-select').selectOption(entryPoint);
    assert.equal(await page.locator('#entrypoint-select').inputValue(), entryPoint,
      'Rust entrypoint selector must retain the requested execution mode');
  }
  return page.locator('#source-editor').inputValue();
}

async function runInjectedRustFixture(label, source, stage, expectedMessage, timeout = 300000) {
  const runtimeOffset = await page.evaluate(() => window.__blrRuntimeEvents.length);
  const runtimeRequestCount = report.requests.filter(item => /\/runtime\//.test(new URL(item.url).pathname)).length;
  const guestWorkersBefore = await page.evaluate(() => window.__blrAcceptanceWorkers.filter(worker => /\/compiler\/guest\/worker\.js(?:$|[?#])/.test(worker.script || '')).length);
  if (await page.locator('#language-select').inputValue() !== 'rust') {
    await page.locator('#language-select').selectOption('rust');
  }
  await page.locator('#entrypoint-select').selectOption('main');
  await setSource(source);
  await runCurrentSource(label, 'Run failed', timeout);
  const diagnostics = await page.locator('#diagnostics').innerText();
  const compileEvidence = await page.locator('#stage-compile').evaluate(element => ({
    state: element.dataset.state,
    label: element.getAttribute('aria-label') || '',
  }));
  const pinnedCompilerVersion = report.compilerVersions.at(-1)?.line.match(/^\[compile\] Success · (.+)$/m)?.[1] || null;
  const runtimeRequestsAfter = report.requests.filter(item => /\/runtime\//.test(new URL(item.url).pathname)).length;
  const runtimeRequestDelta = runtimeRequestsAfter - runtimeRequestCount;
  const guestWorkersAfter = await page.evaluate(() => window.__blrAcceptanceWorkers.filter(worker => /\/compiler\/guest\/worker\.js(?:$|[?#])/.test(worker.script || '')).length);
  const guestWorkerDelta = guestWorkersAfter - guestWorkersBefore;
  assertRustFixtureDiagnostics(label, stage, diagnostics, expectedMessage, { ...compileEvidence, pinnedCompilerVersion, runtimeRequestDelta, guestWorkerDelta });
  const laterEvents = await page.evaluate(offset => window.__blrRuntimeEvents.slice(offset), runtimeOffset);
  assert.equal(laterEvents.some(event => event.type === 'result'), false, `${label}: invalid guest output must not produce a scene result`);
  const rejectedBeforeBlender = ['compiler-syntax-error', 'guest-panic', 'guest-no-scene-output', 'guest-output-limit', 'guest-memory-limit', 'guest-filesystem-denied', 'fixture-nonfinite-command-json', 'fixture-out-of-bounds-command', 'fixture-unknown-command-field', 'fixture-duplicate-command-field', 'fixture-cone-minimum-feature'].includes(label);
  if (rejectedBeforeBlender) assert.equal(runtimeRequestDelta, 0, `${label}: rejected Rust output must not start Blender or request runtime assets`);
  return { diagnostics, runtimeEvents: laterEvents, runtimeRequests: runtimeRequestDelta, guestWorkers: guestWorkerDelta, rejectedBeforeBlender, expectedStage: stage };
}

async function saveSceneDownload(name) {
  const [download] = await Promise.all([
    page.waitForEvent('download', { timeout: 30000 }), page.locator('#download-scene').click(),
  ]);
  const file = path.join(out, name);
  await download.saveAs(file);
  const bytes = await fs.readFile(file);
  assert.equal(bytes.readUInt32LE(0), 0x46546c67, 'download must be a binary glTF artifact');
  assert.equal(bytes.readUInt32LE(4), 2, 'download GLB must use version 2');
  assert.equal(bytes.readUInt32LE(8), bytes.byteLength, 'GLB declared length must match file');
  const jsonLength = bytes.readUInt32LE(12);
  assert.equal(bytes.readUInt32LE(16), 0x4e4f534a, 'GLB must start with JSON chunk');
  const gltf = JSON.parse(bytes.subarray(20, 20 + jsonLength).toString('utf8').trim());
  const firstPosition = gltf.accessors[gltf.meshes[0].primitives[0].attributes.POSITION];
  const positionAccessorIndices = gltf.meshes.flatMap(mesh => mesh.primitives.map(primitive => primitive.attributes.POSITION));
  const indexAccessorIndices = gltf.meshes.flatMap(mesh => mesh.primitives.map(primitive => primitive.indices));
  const result = { file, bytes: bytes.byteLength, sha256: crypto.createHash('sha256').update(bytes).digest('hex'), names: gltf.meshes.map(mesh => mesh.name), firstMeshPositionBoundsYUp: { min: firstPosition.min, max: firstPosition.max }, vertices: positionAccessorIndices.reduce((sum, index) => sum + gltf.accessors[index].count, 0), triangles: indexAccessorIndices.reduce((sum, index) => sum + gltf.accessors[index].count / 3, 0) };
  assert.ok(result.bytes > 100);
  assert.ok(result.vertices > 0 && result.triangles > 0);
  const resultEvent = await page.evaluate(() => window.__blrRuntimeEvents.findLast(event => event.channel === 'blr-scene-v1' && event.type === 'result'));
  assert.ok(resultEvent?.scene?.objects?.length, 'a real Blender scene event must precede the GLB download');
  assert.deepEqual(result.names, resultEvent.scene.objects.map(object => object.name), 'GLB mesh names must match returned Blender geometry');
  assert.equal(result.vertices, resultEvent.scene.objects.reduce((sum, object) => sum + object.positions.length, 0), 'GLB vertex count must match Blender geometry');
  assert.equal(result.triangles, resultEvent.scene.objects.reduce((sum, object) => sum + object.triangles.length, 0), 'GLB triangle count must match Blender geometry');
  const sceneObject = resultEvent.scene.objects.find(object => object.name === gltf.meshes[0].name);
  const mapped = sceneObject.positions.map(([x, y, z]) => [x, z, y === 0 ? 0 : -y]);
  const minimum = [0, 1, 2].map(axis => Math.min(...mapped.map(position => position[axis])));
  const maximum = [0, 1, 2].map(axis => Math.max(...mapped.map(position => position[axis])));
  for (let axis = 0; axis < 3; axis += 1) {
    assert.ok(Math.abs(firstPosition.min[axis] - minimum[axis]) < 0.0001, `GLB min axis ${axis} must match Blender world positions`);
    assert.ok(Math.abs(firstPosition.max[axis] - maximum[axis]) < 0.0001, `GLB max axis ${axis} must match Blender world positions`);
  }
  return result;
}

try {
  traceRequestOracle('navigation-begin', { kind: 'goto', label: 'initial-load', frameId: frameId(page.mainFrame()), mainDocumentGeneration });
  const first = await page.goto(base, { waitUntil: 'domcontentloaded' });
  traceRequestOracle('navigation-end', { kind: 'goto', label: 'initial-load', status: first.status(), frameId: frameId(page.mainFrame()), mainDocumentGeneration });
  assert.equal(first.status(), 200);
  assert.equal(first.headers()['cross-origin-opener-policy'], undefined, 'server must not provide COOP');
  assert.equal(first.headers()['cross-origin-embedder-policy'], undefined, 'server must not provide COEP');
  await waitReady();
  await runLayoutAcceptance({ page, out, report });
  await runPortableDraftAcceptance({ page, out, report, examples: examplesFile.examples });
  await selectHeadlessGlbMode();
  await page.screenshot({ path: path.join(out, 'desktop-ready.png'), fullPage: true });
  const earlyLargeAssets = report.requests.filter(item => {
    const pathname = new URL(item.url).pathname;
    return /\/runtime\//.test(pathname)
      || /\/compiler\/(?:cache-manifest\.json|assets\/)/.test(pathname)
      || /\.(?:wasm|wasm\.gz|wasm\.br|tar\.br)$/.test(pathname)
      || /(?:sysroot|wasip1|rustc|llvm_opt|cargo_opt|lsp_opt)/i.test(pathname);
  });
  assert.deepEqual(earlyLargeAssets, [], 'compiler manifest, toolchain/sysroot binaries, and Blender binaries must not load before explicit Run');
  report.phases.push({ name: 'large-compiler-and-runtime-assets-deferred', requestsBeforeRun: report.requests.length, compilerGlueBeforeRun: report.requests.filter(item => /\/compiler\//.test(new URL(item.url).pathname) && /\.m?js$/.test(new URL(item.url).pathname)).map(item => new URL(item.url).pathname), largeAssetsBeforeRun: earlyLargeAssets });
  if (livePages) {
    const liveIsolation = await page.evaluate(async () => ({
      crossOriginIsolated, sharedArrayBuffer: typeof SharedArrayBuffer !== 'undefined',
      controller: !!navigator.serviceWorker?.controller,
      scope: (await navigator.serviceWorker.ready).scope,
      script: navigator.serviceWorker?.controller?.scriptURL || null,
    }));
    assert.equal(liveIsolation.crossOriginIsolated, true);
    assert.equal(liveIsolation.sharedArrayBuffer, true);
    assert.equal(liveIsolation.controller, true);
    assert.equal(liveIsolation.scope, base);
    report.isolation = liveIsolation;
    await runCurrentSource('public-pages-actual-rust-blender');
    const guestBoundary = await page.evaluate(() => {
      const value = window.__blrPlayground.guestBoundaryProof;
      return typeof value === 'string' ? JSON.parse(value) : value ?? null;
    });
    assert.ok(guestBoundary && Array.isArray(guestBoundary.wasmImports));
    assert.ok(guestBoundary.wasmImports.length > 0 && guestBoundary.wasmImports.every(item => item.startsWith('wasi_snapshot_preview1.')));
    assert.ok(Number.isSafeInteger(guestBoundary.memoryMaxBytes) && guestBoundary.memoryMaxBytes <= 256 * 1024 * 1024);
    assert.equal(guestBoundary.preopens, 0);
    assert.equal(guestBoundary.workerTerminated, true);
    const worker = await page.evaluate(() => window.__blrAcceptanceWorkers.findLast(item => {
      try { return new URL(item.script, location.href).pathname.endsWith('/compiler/guest/worker.js'); }
      catch { return false; }
    }) || null);
    assert.ok(worker && worker.crossOriginIsolated);
    report.guestIsolation = { ...guestBoundary, workerScript: worker.script };
    const glb = await saveSceneDownload('public-pages-scene.glb');
    report.publicScene = glb;
    await assertSettledPreviewTheme(page, report);
    await page.screenshot({ path: path.join(out, 'desktop-success.png'), fullPage: true });
    await page.setViewportSize(report.viewports.mobile);
    await page.screenshot({ path: path.join(out, 'mobile-success.png'), fullPage: true });
    const mobile = await page.evaluate(() => ({ width: innerWidth, scrollWidth: document.documentElement.scrollWidth, height: innerHeight }));
    assert.equal(mobile.width, 390);
    assert.ok(mobile.scrollWidth <= mobile.width);
    report.mobile = mobile;
    assert.deepEqual(report.blockedExternalRequests, [], 'public page must keep requests on its deployed origin');
    assert.deepEqual(report.pageErrors, []);
    assert.deepEqual(report.console.filter(item => item.type === 'error'), []);
    assert.deepEqual(report.requests.filter(item => item.failure), []);
    assert.deepEqual(unexpectedFailingResponses(report.responses), [], 'public page must have no failing HTTP responses');
    report.result = 'passed';
  } else {
  const isolation = await page.evaluate(async () => ({
    crossOriginIsolated, sharedArrayBuffer: typeof SharedArrayBuffer !== 'undefined',
    controller: !!navigator.serviceWorker?.controller,
    scope: (await navigator.serviceWorker.ready).scope,
    script: navigator.serviceWorker?.controller?.scriptURL || null,
  }));
  assert.equal(isolation.crossOriginIsolated, true);
  assert.equal(isolation.sharedArrayBuffer, true);
  assert.equal(isolation.controller, true);
  assert.equal(isolation.scope, base);
  report.isolation = isolation;
  report.phases.push({ name: 'headerless-first-load-ready', isolation });
  expectPendingMainFrameSuperseded();
  const reload = await reloadPage('service-worker-controlled-reload');
  await waitReady();
  await selectHeadlessGlbMode();
  const reloadedIsolation = await page.evaluate(() => ({
    isolated: crossOriginIsolated, sharedArrayBuffer: typeof SharedArrayBuffer !== 'undefined',
    controller: !!navigator.serviceWorker?.controller, script: navigator.serviceWorker?.controller?.scriptURL || null,
  }));
  assert.equal(reloadedIsolation.isolated, true);
  assert.equal(reloadedIsolation.sharedArrayBuffer, true);
  assert.equal(reloadedIsolation.controller, true);
  assert.ok(reloadedIsolation.script?.endsWith('/blr/coi-serviceworker.js'));
  assert.deepEqual(report.requests.filter(item => {
    const pathname = new URL(item.url).pathname;
    return /\/runtime\//.test(pathname) || /\/compiler\/(?:cache-manifest\.json|assets\/)/.test(pathname)
      || /\.(?:wasm|wasm\.gz|wasm\.br|tar\.br)$/.test(pathname)
      || /(?:sysroot|wasip1|rustc|llvm_opt|cargo_opt|lsp_opt)/i.test(pathname);
  }), [], 'reload must still defer compiler manifest/toolchain and Blender downloads');
  report.phases.push({ name: 'service-worker-controlled-reload', status: reload.status(), isolation: reloadedIsolation });

  let manifestAttempts = 0;
  await context.route('**/compiler/cache-manifest.json**', async route => {
    manifestAttempts += 1;
    if (manifestAttempts === 1) {
      const request = route.request();
      const injection = { kind: 'compiler-manifest-http-503', url: request.url(), status: 503, token: crypto.randomUUID(), consumed: false, ...injectedFailureScope() };
      injectedFailureTokens.push(injection);
      report.expectedInjectedFailures.push({ ...injection, consoleMessage: 'Chromium emits one expected failed-resource console error for the injected 503.' });
      await waitForInjectedFailureRunCapture(injection, () => activeRunCapture);
      return route.fulfill({ status: 503, contentType: 'text/plain', headers: { 'x-blr-acceptance-failure-token': injection.token }, body: 'acceptance injected transient compiler manifest failure' });
    }
    return route.continue();
  });
  const blenderRequestsBeforeCompilerFailure = report.requests.filter(item => /\/runtime\//.test(new URL(item.url).pathname)).length;
  await runCurrentSource('compiler-manifest-transient-503', 'Run failed');
  assert.equal(manifestAttempts, 1, 'the first explicit compile must encounter one injected compiler-manifest 503');
  assert.match(await page.locator('#diagnostics').innerText(), /503|manifest/i, 'the transient compiler manifest failure must reach diagnostics');
  assert.equal(report.requests.filter(item => /\/runtime\//.test(new URL(item.url).pathname)).length, blenderRequestsBeforeCompilerFailure, 'compile setup failure must not request Blender assets');
  report.phases.push({ name: 'compiler-manifest-transient-503-no-blender', attempts: manifestAttempts, blenderRequestsUnchanged: true });

  const appGraphRevision = appGraphRevisionFromResponses(report.responses, base);
  const isExpectedPreviewModuleUrl = createPreviewModuleUrlMatcher(base, appGraphRevision);
  const viewerModuleRoute = /\/vendor\/model-viewer\.min\.js(?:\?.*)?$/;
  const previewFailureHandler = createPreviewModuleFailureHandler(isExpectedPreviewModuleUrl, report.expectedInjectedFailures, injectedFailureTokens, injectedFailureScope);
  const previewFailureCdp = await context.newCDPSession(page);
  expectPendingMainFrameSuperseded();
  await reloadPage('preview-module-load-failure-fallback');
  await waitReady();
  await selectHeadlessGlbMode();
  assert.equal(await page.evaluate(() => crossOriginIsolated), true, 'fresh preview-failure realm must retain cross-origin isolation');
  await previewFailureCdp.send('Network.setBypassServiceWorker', { bypass: true });
  await previewFailureCdp.send('Network.setCacheDisabled', { cacheDisabled: true });
  await context.route(viewerModuleRoute, route => previewFailureHandler.handle(route));
  await runCurrentSource('preview-module-load-failure-fallback', 'Complete · download available');
  assert.equal(previewFailureHandler.matchedRequestCount, 1, 'one exact graph-versioned preview module request must receive the injected 503');
  const previewFailureTokens = injectedFailureTokens.filter(item => item.kind === 'preview-module-http-503');
  assert.equal(previewFailureTokens.length, 1, 'the preview failure route must issue one unique response token');
  assert.equal(previewFailureTokens[0].consumed, true, 'the exact preview app Request must receive the unique injected failure token');
  assert.ok(Number.isSafeInteger(previewFailureTokens[0].pageRequestId), 'the preview failure token must bind one exact page Request');
  assert.equal(await page.locator('#preview-badge').innerText(), 'Mesh ready · viewer unavailable');
  assert.equal(await page.locator('#download-scene').isDisabled(), false, 'viewer load failure must preserve scene download');
  report.previewLoadFailure = await saveSceneDownload('preview-load-failure-scene.glb');
  report.phases.push({ name: 'preview-module-load-failure-download-fallback', status: 'Complete · download available', downloadEnabled: true });
  await context.unroute(viewerModuleRoute);
  await previewFailureCdp.send('Network.setBypassServiceWorker', { bypass: false });
  await previewFailureCdp.send('Network.setCacheDisabled', { cacheDisabled: false });
  expectPendingMainFrameSuperseded();
  await reloadPage('preview-module-deadline-fallback');
  await waitReady();
  await selectHeadlessGlbMode();
  assert.equal(await page.evaluate(() => crossOriginIsolated), true, 'fresh preview-deadline realm must retain cross-origin isolation');
  await previewFailureCdp.send('Network.setBypassServiceWorker', { bypass: true });
  await previewFailureCdp.send('Network.setCacheDisabled', { cacheDisabled: true });

  let releaseSlowViewer;
  let slowViewerRequests = 0;
  await context.route(viewerModuleRoute, async route => {
    if (!isExpectedPreviewModuleUrl(route.request().url())) return route.continue();
    slowViewerRequests += 1;
    await new Promise(resolve => { releaseSlowViewer = resolve; });
    await route.continue();
  });
  await runCurrentSource('preview-module-deadline-fallback', 'Complete · download available');
  assert.equal(slowViewerRequests, 1, 'one exact graph-versioned preview module request must exercise the deadline fallback');
  assert.equal(await page.locator('#preview-badge').innerText(), 'Mesh ready · viewer unavailable');
  assert.equal(await page.locator('#download-scene').isDisabled(), false, 'preview deadline must preserve scene download');
  report.previewDeadlineFallback = { timeoutMs: 15000, status: 'Complete · download available', downloadEnabled: true };
  releaseSlowViewer?.();
  await context.unroute(viewerModuleRoute);
  await previewFailureCdp.send('Network.setBypassServiceWorker', { bypass: false });
  await previewFailureCdp.send('Network.setCacheDisabled', { cacheDisabled: false });
  await previewFailureCdp.detach();

  expectPendingMainFrameSuperseded();
  await reloadPage('retry-after-compiler-manifest-503');
  await waitReady();
  await selectHeadlessGlbMode();
  await runCurrentSource('retry-after-compiler-manifest-503');
  assert.equal(manifestAttempts, 2, 'retry must refetch the compiler manifest instead of retaining a failed cache entry');
  report.phases.push({ name: 'retry-after-compiler-manifest-503', attempts: manifestAttempts, recovered: true });

  assert.equal(examplesFile.examples.length, 4, 'four maintained Rust examples must be available');
  const expectedObjectCounts = { tower: 9, orbiting_ring: 10, mixed_primitives: 7, procedural_heightfield: 64 };
  const executionSchedule = [
    [['tower', 'rust'], ['orbiting_ring', 'python'], ['mixed_primitives', 'rust'], ['procedural_heightfield', 'python'],
      ['tower', 'python'], ['orbiting_ring', 'rust'], ['mixed_primitives', 'python'], ['procedural_heightfield', 'rust']],
    [['procedural_heightfield', 'python'], ['mixed_primitives', 'rust'], ['orbiting_ring', 'python'], ['tower', 'rust'],
      ['procedural_heightfield', 'rust'], ['mixed_primitives', 'python'], ['orbiting_ring', 'rust'], ['tower', 'python']],
  ];
  const runsByExample = Object.fromEntries(examplesFile.examples.map(example => [example.id, { rust: [], python: [] }]));
  const sceneSummary = async (id, language, round) => {
    const phase = report.phases.at(-1);
    assert.ok(phase?.runtimeEvents, `${id} ${language} round ${round}: runtime result must be captured`);
    const event = phase.runtimeEvents.findLast(item => item.type === 'result' && item.channel === 'blr-scene-v1');
    assert.ok(event?.scene?.objects?.length, `${id} ${language} round ${round}: Blender must return scene objects`);
    const stats = await page.evaluate(() => Object.fromEntries(['objects', 'vertices', 'triangles', 'version'].map(name => [name,
      document.querySelector(`#stat-${name}`)?.textContent.trim()])));
    assert.equal(Number(stats.objects), expectedObjectCounts[id], `${id} ${language}: Blender object count must match the maintained example`);
    assert.ok(Number(stats.vertices) > 0 && Number(stats.triangles) > 0, `${id} ${language}: Blender must return geometry`);
    assert.match(stats.version, /^5\.2\.2\b/, 'scene identity must report Blender 5.2.2');
    assert.equal(event.scene.objects.length, expectedObjectCounts[id], `${id} ${language}: result event must preserve expected object inventory`);
    const roundNumber = value => Number(value.toFixed(5));
    const objects = event.scene.objects.map(object => {
      const bounds = [0, 1, 2].map(axis => {
        const values = object.positions.map(position => position[axis]);
        return [roundNumber(Math.min(...values)), roundNumber(Math.max(...values))];
      });
      return {
        name: object.name,
        color: object.color.map(roundNumber),
        vertices: object.positions.length,
        triangles: object.triangles.length,
        bounds,
      };
    }).sort((left, right) => left.name.localeCompare(right.name));
    return { id, language, round, entryPoint: language === 'rust' ? await page.locator('#entrypoint-select').inputValue() : null, stats, objects };
  };
  for (const [roundIndex, schedule] of executionSchedule.entries()) {
    for (const [exampleId, language] of schedule) {
      const example = examplesFile.examples.find(item => item.id === exampleId);
      const source = await selectEditor({ exampleId, language, entryPoint: language === 'rust' ? 'scene' : undefined });
      assert.equal(source, language === 'rust' ? example.source : example.pythonSource,
        `${exampleId} ${language}: fresh editor must load the exact maintained source`);
      if (language === 'rust') {
        assert.match(source, /^pub fn scene\(/m, `${exampleId}: shared scene source must remain unchanged in the editor`);
      } else {
        assert.equal(await page.locator('#entrypoint-control').isHidden(), true, 'Python mode must hide the Rust entrypoint control');
      }
      const label = `example-${exampleId}-${language}-round-${roundIndex + 1}`;
      await runCurrentSource(label, 'Complete', 300000, undefined, language);
    if (!(report.runPresentation ?? []).some(item => item.language === language)) await captureRunPresentation(language);
      await page.waitForSelector('#glb-preview-host model-viewer', { timeout: 30000 });
      const result = await sceneSummary(exampleId, language, roundIndex + 1);
      runsByExample[exampleId][language].push(result);
      assert.deepEqual(runsByExample[exampleId][language].at(-1).objects,
        runsByExample[exampleId][language][0].objects,
        `${exampleId} ${language}: repeated arbitrary-order runs must produce the same Blender geometry`);
    }
  }
  report.languageRuns = executionSchedule.flat().map(([id, language], index) => ({ id, language, run: index + 1 }));
  report.examples = examplesFile.examples.map(example => {
    const rust = runsByExample[example.id].rust;
    const python = runsByExample[example.id].python;
    assert.equal(rust.length, 2, `${example.id}: Rust must run twice`);
    assert.equal(python.length, 2, `${example.id}: Python must run twice`);
    assert.deepEqual(rust[0].objects, python[0].objects,
      `${example.id}: Rust shared recipe and Python equivalent must produce matching Blender scene geometry and object colors`);
    assert.deepEqual(rust[1].objects, python[1].objects,
      `${example.id}: repeated Rust and Python scenes must remain equivalent in the second order`);
    return { id: example.id, title: example.title, rust, python, parity: true };
  });
  report.phases.push({ name: 'four-examples-two-languages-arbitrary-order-repeat', runs: report.languageRuns.length,
    perLanguagePerExample: 2, blenderParity: true });

  report.guestPolicyFixtures = await page.evaluate(async () => {
    const { inspectWasm } = await import('/blr/compiler/guest/wasm-policy.js');
    const { runGuest } = await import('/blr/compiler/guest/runner.js');
    const header = [0, 97, 115, 109, 1, 0, 0, 0];
    const leb = value => {
      const bytes = [];
      do {
        let byte = value & 127;
        value >>>= 7;
        if (value) byte |= 128;
        bytes.push(byte);
      } while (value);
      return bytes;
    };
    const section = (id, payload) => [id, ...leb(payload.length), ...payload];
    const wasmString = value => {
      const bytes = [...new TextEncoder().encode(value)];
      return [...leb(bytes.length), ...bytes];
    };
    const importModule = (module, name) => [
      ...header,
      ...section(2, [...leb(1), ...wasmString(module), ...wasmString(name), 0, 0]),
    ];
    const memoryModule = flagsAndLimits => [
      ...header,
      ...section(5, [...leb(1), ...flagsAndLimits]),
    ];
    const fixtures = [
      { name: 'external-js-import', bytes: importModule('env', 'fetch'), expected: /unsupported import env\.fetch/ },
      { name: 'wasi-filesystem-import', bytes: importModule('wasi_snapshot_preview1', 'path_open'), expected: /unsupported import wasi_snapshot_preview1\.path_open/ },
      { name: 'over-limit-memory', bytes: memoryModule([1, 1, ...leb(4097)]), expected: /memory limit exceeds 268435456 bytes/ },
      { name: 'shared-memory', bytes: memoryModule([3, 1, 10]), expected: /memory must be unshared wasm32/ },
    ];
    const workerCountBefore = window.__blrAcceptanceWorkers.length;
    const results = [];
    for (const fixture of fixtures) {
      const bytes = Uint8Array.from(fixture.bytes);
      let policyError = '';
      try { inspectWasm(bytes); } catch (error) { policyError = error.message; }
      let runError = '';
      try { await runGuest(bytes); } catch (error) { runError = error.message; }
      results.push({ name: fixture.name, policyError, runError, expected: fixture.expected.source, rejectedBy: 'guest wasm policy' });
    }
    return { results, workerCountBefore, workerCountAfter: window.__blrAcceptanceWorkers.length };
  });
  assert.equal(report.guestPolicyFixtures.workerCountAfter, report.guestPolicyFixtures.workerCountBefore, 'rejected Wasm must not create a guest Worker');
  for (const fixture of report.guestPolicyFixtures.results) {
    assert.match(fixture.policyError, new RegExp(fixture.expected), `${fixture.name}: parser must reject this module`);
    assert.match(fixture.runError, new RegExp(fixture.expected), `${fixture.name}: runner must reject before starting a guest`);
  }

  await selectEditor({ exampleId: examplesFile.examples[0].id, language: 'rust', entryPoint: 'main' });
  const baseSource = 'fn main() {\n    let mut scene = blr::Scene::new();\n    scene.add(blr::Object::cube("legacy cancellation baseline", 1.0)).expect("valid cube");\n    scene.emit().expect("emit scene");\n}';
  const infiniteGuest = 'fn main() { loop { std::hint::spin_loop(); } }';
  const guestWorkersBeforeCancel = await page.evaluate(() => window.__blrAcceptanceWorkers.length);
  await setSource(infiniteGuest);
  const guestRunCapture = await beginRunCapture();
  await page.locator('#run-button').click();
  const guestRunId = await captureActiveRun(guestRunCapture);
  await page.waitForFunction(() => /guest/i.test(document.querySelector('#runtime-note')?.textContent || ''), undefined, { timeout: 180000 });
  const guestStartTime = Date.now();
  expectPendingRunCanceled(guestRunId);
  traceRequestOracle('run-cancellation-begin', { runId: guestRunId, kind: 'guest' });
  await page.locator('#cancel-button').click();
  traceRequestOracle('run-cancellation-end', { runId: guestRunId, kind: 'guest' });
  if (activeRunCapture === guestRunCapture) activeRunCapture = null;
  await page.evaluate(() => { window.__blrAcceptanceCurrentCaptureStartRequestId = null; window.__blrAcceptanceCurrentCaptureIdentity = null; });
  assert.equal(await page.locator('#phase').innerText(), 'Canceled');
  await page.waitForFunction(offset => window.__blrAcceptanceWorkers.slice(offset).some(worker => {
    if (worker.event !== 'terminated') return false;
    try { return new URL(worker.script, worker.frame).pathname.endsWith('/compiler/guest/worker.js'); }
    catch { return false; }
  }), guestWorkersBeforeCancel, { timeout: 5000 });
  const guestCancelMs = Date.now() - guestStartTime;
  assert.ok(guestCancelMs < 5000, `infinite Rust guest cancellation took ${guestCancelMs} ms`);
  const eventsAfterGuestCancel = await page.evaluate(() => window.__blrRuntimeEvents.length);
  await page.waitForTimeout(1500);
  assert.equal(await page.evaluate(() => window.__blrRuntimeEvents.length), eventsAfterGuestCancel, 'canceled guest must not publish a late Blender result');
  report.guestCancellation = { runId: guestRunId, elapsedMs: guestCancelMs, status: 'Canceled', lateRuntimeEvents: 0 };
  await page.locator('#reset-button').click();
  await runCurrentSource('retry-after-infinite-guest-cancel');

  const syntaxFixture = baseSource.replace('fn main()', 'fn main(');
  assert.notEqual(syntaxFixture, baseSource);
  report.compilerErrorFixture = await runInjectedRustFixture('compiler-syntax-error', syntaxFixture, 'compile-failure', /unclosed delimiter/i);
  await page.locator('#reset-button').click();
  const panicFixture = baseSource.replace('fn main() {', 'fn main() { panic!("acceptance guest panic");');
  assert.notEqual(panicFixture, baseSource);
  report.guestPanicFixture = await runInjectedRustFixture('guest-panic', panicFixture, 'guest-failure', /acceptance guest panic/i);
  await page.locator('#reset-button').click();
  const missingSceneFixture = baseSource.replace(/scene\.emit\(\)\.expect\([^)]*\);/, '');
  assert.notEqual(missingSceneFixture, baseSource);
  report.noSceneFixture = await runInjectedRustFixture('guest-no-scene-output', missingSceneFixture, 'scene-output-failure', /Expected exactly one BLR_SCENE_COMMANDS/i);
  await page.locator('#reset-button').click();
  const outputLimitFixture = 'fn main() { for _ in 0..300 { println!("{}", "A".repeat(2048)); } }';
  report.outputLimitFixture = await runInjectedRustFixture('guest-output-limit', outputLimitFixture, 'guest-failure', /output limit exceeded|512.?KiB|524288/i);
  await page.locator('#reset-button').click();
  const memoryLimitFixture = 'fn main() { let mut bytes = Vec::new(); bytes.resize(300 * 1024 * 1024, 1u8); println!("{}", bytes[0]); }';
  report.memoryLimitFixture = await runInjectedRustFixture('guest-memory-limit', memoryLimitFixture, 'guest-failure', /memory allocation of\s+\[stderr\]\s+314572800\s+\[stderr\]\s+bytes failed/i);
  await page.locator('#reset-button').click();
  const nonfiniteFixture = 'fn main() { println!("{}", r#"BLR_SCENE_COMMANDS {"schema":"blr-scene-commands-v1","objects":[{"kind":"cube","name":"nonfinite","location":[NaN,0.0,0.0],"size":1.0}]}"#); }';
  report.nonfiniteFixture = await runInjectedRustFixture('fixture-nonfinite-command-json', nonfiniteFixture, 'scene-output-failure', /invalid scene-command JSON/i);
  const boundsFixture = 'fn main() { println!("{}", r#"BLR_SCENE_COMMANDS {"schema":"blr-scene-commands-v1","objects":[{"kind":"cube","name":"out of range","location":[1000001.0,0.0,0.0],"size":1.0}]}"#); }';
  report.boundsFixture = await runInjectedRustFixture('fixture-out-of-bounds-command', boundsFixture, 'bridge-validation-failure', /location coordinates must be finite and within the 1000 bound/i);
  const unknownFieldFixture = 'fn main() { println!("{}", r#"BLR_SCENE_COMMANDS {"schema":"blr-scene-commands-v1","unexpected":true,"objects":[]}"#); }';
  report.unknownFieldFixture = await runInjectedRustFixture('fixture-unknown-command-field', unknownFieldFixture, 'bridge-validation-failure', /unsupported scene command field/i);
  const duplicateFieldFixture = 'fn main() { println!("{}", r#"BLR_SCENE_COMMANDS {"schema":"blr-scene-commands-v1","objects":[{"kind":"cube","name":"first","name":"duplicate","size":1.0}]}"#); }';
  report.duplicateFieldFixture = await runInjectedRustFixture('fixture-duplicate-command-field', duplicateFieldFixture, 'bridge-validation-failure', /scene commands contain a duplicate JSON object field/i);
  const tinyConeFixture = 'fn main() { println!("{}", r#"BLR_SCENE_COMMANDS {"schema":"blr-scene-commands-v1","objects":[{"kind":"cone","name":"tiny-top","radius1":1.0,"depth":2.0,"radius2":0.00001}]}"#); }';
  report.coneMinimumFeatureFixture = await runInjectedRustFixture('fixture-cone-minimum-feature', tinyConeFixture,
    'bridge-validation-failure', /effective minimum primitive feature must be at least 0\.0001 world units/i);
  const filesystemFixture = 'fn main() { let _ = std::fs::read_to_string("/etc/passwd"); }';
  report.filesystemFixture = await runInjectedRustFixture('guest-filesystem-denied', filesystemFixture, 'guest-policy-failure', /unsupported import wasi_snapshot_preview1\.path_open/i);
  await page.locator('#reset-button').click();
  await runCurrentSource('retry-after-guest-failures');

  const invalidSceneSource = 'pub fn scene() -> Result<blr::domain::SceneRecipe, blr::domain::RecipeError> { let = ; }';
  await page.locator('#entrypoint-select').selectOption('scene');
  await setSource(invalidSceneSource);
  const runtimeRequestsBeforeInvalidScene = report.requests.filter(item => /\/runtime\//.test(new URL(item.url).pathname)).length;
  await runCurrentSource('invalid-scene-function-source', 'Run failed');
  const invalidSceneDiagnostics = await page.locator('#diagnostics').innerText();
  const invalidSceneCompile = await page.locator('#stage-compile').evaluate(element => ({
    state: element.dataset.state, label: element.getAttribute('aria-label') || '',
  }));
  assertRustFixtureDiagnostics('invalid scene function source', 'compile-failure', invalidSceneDiagnostics,
    /expected one of|expected identifier|expected pattern/i, invalidSceneCompile);
  assert.equal(await page.locator('#source-editor').inputValue(), invalidSceneSource,
    'failed scene-function source must remain editable and unchanged');
  assert.doesNotMatch(invalidSceneDiagnostics, /unresolved import|can't find crate|no method named `submit`/i,
    'scene source failure must not be confused with a missing or mismatched authoring helper');
  const invalidSceneRuntimeRequests = report.requests.filter(item => /\/runtime\//.test(new URL(item.url).pathname)).length;
  assert.equal(invalidSceneRuntimeRequests, runtimeRequestsBeforeInvalidScene,
    'invalid scene-function source must fail before requesting Blender runtime assets');
  report.invalidSceneSource = { preserved: true, entryPoint: 'scene', compile: invalidSceneCompile,
    runtimeRequests: invalidSceneRuntimeRequests - runtimeRequestsBeforeInvalidScene };
  await page.locator('#reset-button').click();
  assert.equal(await page.locator('#entrypoint-select').inputValue(), 'scene',
    'Reset must restore the manifest scene-function entrypoint');

  const blenderRunCapture = await beginRunCapture();
  await page.locator('#run-button').click();
  const blenderAppRunId = await captureActiveRun(blenderRunCapture);
  await page.waitForFunction(() => document.querySelector('#stage-blender')?.dataset.state === 'running', undefined, { timeout: 180000 });
  const runtimeFrame = page.locator('iframe[src*="runtime-frame.html"]');
  const runtimeSrc = await runtimeFrame.getAttribute('src');
  const canceledRuntimeId = new URL(runtimeSrc).searchParams.get('run');
  assert.ok(canceledRuntimeId, 'Blender frame must carry its random run ID');
  const runtimeFrameHandle = await runtimeFrame.elementHandle();
  assert.ok(runtimeFrameHandle, 'running Blender iframe element must remain attached');
  const runtimeContentFrame = await runtimeFrameHandle.contentFrame();
  assert.ok(runtimeContentFrame, 'running Blender iframe must have one attached content Frame');
  await runtimeContentFrame.waitForURL(runtimeSrc, { waitUntil: 'domcontentloaded', timeout: 30000 });
  const runtimeFrames = page.frames().filter(frame => frame.url() === runtimeSrc);
  assert.equal(runtimeFrames.length, 1, 'cancellation must resolve one exact runtime Frame');
  assert.equal(runtimeFrames[0], runtimeContentFrame, 'cancellation must bind the Frame owned by the exact iframe element');
  const canceledRuntimeFrameId = frameId(runtimeFrames[0]);
  const activeRunId = await page.evaluate(() => window.__blrPlayground.activeRun);
  assert.equal(activeRunId, blenderAppRunId, 'canceled Blender iframe must belong to the captured app run');
  await page.evaluate(() => document.querySelector('#run-button').dispatchEvent(new MouseEvent('click', { bubbles: true })));
  assert.equal(await page.evaluate(() => window.__blrPlayground.activeRun), activeRunId, 'duplicate click must not start a competing run');
  assert.equal(await page.locator('iframe[src*="runtime-frame.html"]').count(), 1, 'only one Blender frame may be active');
  const blenderCancelStarted = Date.now();
  const cancellationIntent = beginRuntimeCancellationIntent({ runId: blenderAppRunId, runtimeRunId: canceledRuntimeId, frameId: canceledRuntimeFrameId });
  expectPendingRunCanceled(blenderAppRunId, canceledRuntimeId);
  traceRequestOracle('run-cancellation-begin', { runId: blenderAppRunId, runtimeRunId: canceledRuntimeId, kind: 'blender' });
  await page.locator('#cancel-button').click();
  traceRequestOracle('run-cancellation-end', { runId: blenderAppRunId, runtimeRunId: canceledRuntimeId, kind: 'blender' });
  if (activeRunCapture === blenderRunCapture) activeRunCapture = null;
  await page.evaluate(() => { window.__blrAcceptanceCurrentCaptureStartRequestId = null; window.__blrAcceptanceCurrentCaptureIdentity = null; });
  const blenderCancelMs = Date.now() - blenderCancelStarted;
  assert.equal(await page.locator('#phase').innerText(), 'Canceled');
  assert.ok(blenderCancelMs < 5000, `Blender cancellation took ${blenderCancelMs} ms`);
  await page.waitForTimeout(1500);
  assert.equal(await page.locator('iframe[src*="runtime-frame.html"]').count(), 0, 'canceled Blender frame must be removed');
  finishRuntimeCancellationIntent(cancellationIntent);
  assert.equal(await page.evaluate(runId => window.__blrRuntimeEvents.some(event => event.runId === runId && event.type === 'result'), canceledRuntimeId), false, 'canceled Blender run must not publish a late result');
  report.blenderCancellation = { runId: canceledRuntimeId, appRunId: blenderAppRunId, frameId: canceledRuntimeFrameId, elapsedMs: blenderCancelMs, status: 'Canceled', frameRemoved: true };
  await page.locator('#reset-button').click();
  await runCurrentSource('retry-after-blender-cancel');

  const firstExample = examplesFile.examples[0];
  await selectEditor({ exampleId: firstExample.id, language: 'rust', entryPoint: 'scene' });
  const sourceBefore = await page.locator('#source-editor').inputValue();
  await runCurrentSource('original-source-actual-rust-blender');
  const baselineGlb = await saveSceneDownload('original-scene.glb');
  const injectionName = '<img src=x onerror=window.__blrXss=1>';
  const injectionSource = sourceBefore.replace('foundation', injectionName);
  assert.notEqual(injectionSource, sourceBefore);
  await setSource(injectionSource);
  await runCurrentSource('source-html-injection-literal');
  const injectionGlb = await saveSceneDownload('injection-literal-scene.glb');
  assert.ok(injectionGlb.names.some(name => name.includes(injectionName)), 'injection text must remain literal Blender mesh metadata');
  assert.deepEqual(await page.evaluate(() => ({ executed: window.__blrXss === 1, injectedElement: !!document.querySelector('img[src="x"]') })), { executed: false, injectedElement: false });
  report.sourceInjectionFixture = { glb: injectionGlb, domStayedLiteral: true };
  const sourceAfter = sourceBefore.replace('foundation', 'foundation revised').replace('0.35', '0.85');
  const isolatedGuestSource = sourceAfter.replace(
    /(pub\s+fn\s+scene\s*\([^)]*\)\s*->[^{}]+\{)/,
    '$1\n    eprintln!("BLR_GUEST_NO_PREOPENS=1");',
  );
  assert.notEqual(isolatedGuestSource, sourceAfter, 'edited shared function must accept an in-function guest policy probe');
  assert.notEqual(isolatedGuestSource, sourceBefore, 'editable source mutation must apply');
  await page.locator('#source-editor').fill(isolatedGuestSource);
  await runCurrentSource('edited-source-actual-rust-blender');
  const isolationDiagnostics = await page.locator('#diagnostics').innerText();
  assert.match(isolationDiagnostics, /BLR_GUEST_NO_PREOPENS=1/, 'edited guest must report its zero-preopen policy check');
  const guestBoundary = await page.evaluate(() => {
    const value = window.__blrPlayground.guestBoundaryProof;
    return typeof value === 'string' ? JSON.parse(value) : value ?? null;
  });
  assert.ok(guestBoundary && typeof guestBoundary === 'object', 'compiler must expose structured guest boundary evidence');
  const wasmImports = guestBoundary.wasmImports;
  assert.ok(Array.isArray(wasmImports) && wasmImports.length > 0);
  assert.ok(wasmImports.every(item => typeof item === 'string' && item.startsWith('wasi_snapshot_preview1.')), 'guest imports must be restricted to WASI preview1 functions');
  assert.ok(Number.isSafeInteger(guestBoundary.memoryMaxBytes) && guestBoundary.memoryMaxBytes > 0 && guestBoundary.memoryMaxBytes <= 256 * 1024 * 1024, 'guest memory must have the observed 256 MiB upper bound');
  assert.equal(guestBoundary.preopens, 0, 'guest must receive no filesystem preopens');
  assert.equal(guestBoundary.workerTerminated, true, 'guest worker must terminate after its run');
  const guestWorker = await page.evaluate(() => window.__blrAcceptanceWorkers.findLast(worker => {
    try { return new URL(worker.script, location.href).pathname.endsWith('/compiler/guest/worker.js'); }
    catch { return false; }
  }) || null);
  assert.ok(guestWorker, 'actual Rust guest must execute in a separate Web Worker');
  assert.equal(guestWorker.crossOriginIsolated, true);
  report.guestIsolation = { ...guestBoundary, workerScript: guestWorker.script, filesystemProbe: 'denied' };
  const originalGlb = await saveSceneDownload('edited-scene.glb');
  await assertSettledPreviewTheme(page, report);
  assert.ok(originalGlb.names.some(name => name.includes('foundation revised')), 'download must contain edited Rust object name');
  assert.notEqual(originalGlb.sha256, baselineGlb.sha256, 'edited Rust must change the downloaded Blender-derived mesh');
  assert.ok(Math.abs((originalGlb.firstMeshPositionBoundsYUp.min[1] - baselineGlb.firstMeshPositionBoundsYUp.min[1]) - 0.5) < 0.0001, 'edited Z transform must change Blender-derived GLB world-space geometry by 0.5');
  report.editedScene = { baselineGlb, originalGlb };
  await page.screenshot({ path: path.join(out, 'desktop-success.png'), fullPage: true });
  for (const [id, label] of [['orbit-right', 'Orbit right'], ['zoom-in', 'Zoom in'], ['pan-right', 'Pan right']]) {
    assert.equal(await page.locator(`#${id}`).getAttribute('aria-label'), label, `${id} must have a screen-reader label`);
  }
  assert.equal(await page.locator('#preview-reset').innerText(), 'Reset view');
  assert.equal(await page.locator('#download-scene').innerText(), 'Download GLB');
  const viewerBefore = await page.locator('#glb-preview-host model-viewer').evaluate(element => ({ orbit: element.getCameraOrbit(), target: element.getCameraTarget() }));
  await page.locator('#orbit-right').click();
  await page.locator('#zoom-in').click();
  await page.locator('#pan-right').click();
  await page.waitForFunction(({ theta, radius, targetX }) => {
    const viewer = document.querySelector('#glb-preview-host model-viewer');
    if (!viewer) return false;
    const orbit = viewer.getCameraOrbit();
    const target = viewer.getCameraTarget();
    return Math.abs(orbit.theta - theta) > 0.01 && Math.abs(orbit.radius - radius) > 0.01 && Math.abs(target.x - targetX) > 0.01;
  }, { theta: viewerBefore.orbit.theta, radius: viewerBefore.orbit.radius, targetX: viewerBefore.target.x }, { timeout: 5000 });
  const viewerAfter = await page.locator('#glb-preview-host model-viewer').evaluate(element => ({ orbit: element.getCameraOrbit(), target: element.getCameraTarget() }));
  assert.notEqual(viewerAfter.orbit.theta, viewerBefore.orbit.theta, 'orbit must change the viewport camera angle');
  assert.notEqual(viewerAfter.orbit.radius, viewerBefore.orbit.radius, 'zoom must change the viewport camera radius');
  assert.notEqual(viewerAfter.target.x, viewerBefore.target.x, 'pan must change the viewport target');
  await page.locator('#preview-reset').click();
  await page.waitForFunction(({ theta, radius, targetX }) => {
    const viewer = document.querySelector('#glb-preview-host model-viewer');
    if (!viewer) return false;
    const orbit = viewer.getCameraOrbit();
    const target = viewer.getCameraTarget();
    return Math.abs(orbit.theta - theta) < 0.001 && Math.abs(orbit.radius - radius) < 0.001 && Math.abs(target.x - targetX) < 0.001;
  }, { theta: viewerBefore.orbit.theta, radius: viewerBefore.orbit.radius, targetX: viewerBefore.target.x }, { timeout: 5000 });
  const viewerReset = await page.locator('#glb-preview-host model-viewer').evaluate(element => ({ orbit: element.getCameraOrbit(), target: element.getCameraTarget() }));
  assert.ok(Math.abs(viewerReset.orbit.theta - viewerBefore.orbit.theta) < 0.001 && Math.abs(viewerReset.orbit.radius - viewerBefore.orbit.radius) < 0.001, 'reset must restore the viewport camera');
  assert.ok(Math.abs(viewerReset.target.x - viewerBefore.target.x) < 0.001, 'reset must restore the viewport target');
  report.phases.push({ name: 'viewport-orbit-pan-zoom-reset', before: viewerBefore, after: viewerAfter });

  await page.locator('#source-editor').focus();
  const tabKey = await page.locator('#source-editor').evaluate(element => { element.setSelectionRange(0, 0); return true; });
  await page.keyboard.press('Tab');
  assert.equal((await page.locator('#source-editor').inputValue()).startsWith('    '), true, 'Tab must insert four spaces');
  await page.keyboard.press('Escape');
  assert.equal(await page.evaluate(() => document.activeElement?.id), 'run-button', 'Escape must move focus to Run');
  report.phases.push({ name: 'keyboard-tab-and-escape', tabKey });
  await page.locator('#reset-button').click();
  assert.equal(await page.locator('#source-editor').inputValue(), examplesFile.examples.find(example => example.id === firstExample.id).source, 'Reset example must restore manifest source');
  await page.locator('#source-editor').focus();
  await runCurrentSource('keyboard-control-enter-run', 'Complete', 300000, () => page.keyboard.press('Control+Enter'));

  const legacyRootSource = 'fn main() {\n    let mut scene = blr::Scene::new();\n    scene.add(blr::Object::cube("legacy root cube", 1.25)).expect("valid cube");\n    scene.emit().expect("emit scene");\n}';
  await page.evaluate(source => {
    localStorage.removeItem('blr-playground-rust-draft-v2:tower');
    localStorage.setItem('blr-playground-draft-v1:tower', source);
    // The application saves on pagehide; remove that v2 write after its listener so reload exercises v1 migration.
    window.addEventListener('pagehide', () => localStorage.removeItem('blr-playground-rust-draft-v2:tower'), { once: true });
  }, legacyRootSource);
  expectPendingMainFrameSuperseded();
  await reloadPage('legacy-root-draft-migration');
  await waitReady();
  await selectHeadlessGlbMode();
  const migratedRootSource = await selectEditor({ exampleId: 'tower', language: 'rust' });
  assert.equal(migratedRootSource, legacyRootSource, 'legacy raw Rust drafts must migrate without rewriting source');
  assert.equal(await page.locator('#entrypoint-select').inputValue(), 'main',
    'legacy raw Rust drafts must migrate as full main programs');
  const migratedRootDraft = await page.evaluate(() => JSON.parse(localStorage.getItem('blr-playground-rust-draft-v2:tower')));
  assert.deepEqual(migratedRootDraft, { schema: 'blr-rust-draft-v2', source: legacyRootSource, entryPoint: 'main' });
  await runCurrentSource('legacy-blr-scene-object-main');
  const legacyRootStats = await page.evaluate(() => document.querySelector('#stat-objects').textContent.trim());
  assert.equal(Number(legacyRootStats), 1, 'legacy blr::Scene/Object full program must run through the explicit main mode');
  await page.locator('#reset-button').click();
  assert.equal(await page.locator('#source-editor').inputValue(), examplesFile.examples.find(example => example.id === 'tower').source,
    'Rust reset must restore the manifest scene function after legacy migration');
  assert.equal(await page.locator('#entrypoint-select').inputValue(), 'scene',
    'Rust reset must restore the manifest scene-function entrypoint');
  const rootDraftKeysAfterReset = await page.evaluate(() => ({
    current: localStorage.getItem('blr-playground-rust-draft-v2:tower'),
    legacy: localStorage.getItem('blr-playground-draft-v1:tower'),
  }));
  assert.deepEqual(rootDraftKeysAfterReset, { current: null, legacy: null }, 'reset must remove migrated Rust draft records');

  const legacyModuleSource = 'mod blr_demo;\n\nfn main() {\n    let mut scene = blr_demo::Scene::new();\n    scene.add(blr_demo::Object::cube("legacy helper cube", 1.5)).expect("valid cube");\n    scene.emit().expect("emit scene");\n}';
  await selectEditor({ exampleId: 'orbiting_ring', language: 'rust', entryPoint: 'main' });
  await setSource(legacyModuleSource);
  const ringRustDraftKey = 'blr-playground-rust-draft-v2:orbiting_ring';
  await page.waitForFunction(key => {
    try { const value = JSON.parse(localStorage.getItem(key)); return value?.source?.includes('mod blr_demo;') && value.entryPoint === 'main'; }
    catch { return false; }
  }, ringRustDraftKey);
  await runCurrentSource('legacy-mod-blr-demo-main');
  const legacyModuleStats = await page.evaluate(() => document.querySelector('#stat-objects').textContent.trim());
  assert.equal(Number(legacyModuleStats), 1, 'legacy mod blr_demo full program must run through the explicit main mode');
  await page.locator('#language-select').selectOption('python');
  assert.equal(await page.locator('#entrypoint-control').isHidden(), true, 'Python mode must hide Rust entrypoint selection');
  const pythonBeforeDraft = await page.locator('#source-editor').inputValue();
  assert.equal(pythonBeforeDraft, examplesFile.examples.find(example => example.id === 'orbiting_ring').pythonSource,
    'Python must load its own maintained source alongside a Rust full-program draft');
  const pythonDraft = `${pythonBeforeDraft}\n# acceptance-only Python draft\n`;
  await setSource(pythonDraft);
  const pythonDraftKey = 'blr-playground-python-draft-v1:orbiting_ring';
  await page.waitForFunction(key => localStorage.getItem(key)?.includes('acceptance-only Python draft'), pythonDraftKey);
  await page.locator('#language-select').selectOption('rust');
  assert.equal(await page.locator('#entrypoint-select').inputValue(), 'main', 'switching languages must restore the Rust entrypoint mode');
  assert.equal(await page.locator('#source-editor').inputValue(), legacyModuleSource, 'switching languages must restore the independent Rust draft');
  await page.locator('#language-select').selectOption('python');
  assert.equal(await page.locator('#source-editor').inputValue(), pythonDraft, 'switching back must restore the independent Python draft');
  await page.locator('#reset-button').click();
  assert.equal(await page.locator('#source-editor').inputValue(), pythonBeforeDraft, 'Python reset must restore its manifest source');
  assert.equal(await page.evaluate(key => localStorage.getItem(key), pythonDraftKey), null, 'Python reset must clear its language-specific draft');
  await page.locator('#language-select').selectOption('rust');
  assert.equal(await page.locator('#source-editor').inputValue(), legacyModuleSource, 'Python reset must leave the Rust draft intact');
  await reloadPage('legacy-module-draft-reload');
  await waitReady();
  await selectHeadlessGlbMode();
  const persistedModuleSource = await selectEditor({ exampleId: 'orbiting_ring', language: 'rust' });
  assert.equal(persistedModuleSource, legacyModuleSource, 'Rust v2 draft must persist across document reload');
  assert.equal(await page.locator('#entrypoint-select').inputValue(), 'main', 'Rust v2 entrypoint must persist across document reload');
  await runCurrentSource('legacy-mod-blr-demo-draft-reload');
  await page.locator('#reset-button').click();
  assert.equal(await page.locator('#source-editor').inputValue(), examplesFile.examples.find(example => example.id === 'orbiting_ring').source);
  assert.equal(await page.locator('#entrypoint-select').inputValue(), 'scene');
  report.draftCompatibility = {
    rawLegacyMigratedAsMain: true,
    directBlrSceneObjectRun: true,
    legacyModuleRunAndReload: true,
    resetRestoredManifestSourceAndEntrypoint: true,
    pythonRustDraftsIsolated: true,
  };
  report.phases.push({ name: 'explicit-entrypoint-legacy-draft-migration-reset-language-switch', ...report.draftCompatibility });

  await page.setViewportSize(report.viewports.mobile);
  const mobileViewer = page.locator('#glb-preview-host model-viewer');
  await mobileViewer.scrollIntoViewIfNeeded();
  await mobileViewer.evaluate(async element => {
    if (element.updateComplete) await element.updateComplete;
    await new Promise(requestAnimationFrame);
    await new Promise(requestAnimationFrame);
  });
  await page.screenshot({ path: path.join(out, 'mobile-success.png'), fullPage: true });
  const mobile = await page.evaluate(() => ({ width: innerWidth, scrollWidth: document.documentElement.scrollWidth, height: innerHeight }));
  assert.equal(mobile.width, 390);
  assert.ok(mobile.scrollWidth <= mobile.width, 'mobile page must not overflow horizontally');
  report.mobile = mobile;

  report.unexpectedExternalRequests = report.blockedExternalRequests;
  assert.deepEqual(report.blockedExternalRequests, [], 'page must make no external requests');
  assert.deepEqual(report.pageErrors, [], 'page must have no uncaught exceptions');
  const expected503Console = report.console.filter(item => item.type === 'error'
    && /Failed to load resource: the server responded with a status of 503 \(Service Unavailable\)/.test(item.text)
    && item.location?.url === 'http://127.0.0.1:4173/blr/compiler/cache-manifest.json');
  assert.equal(expected503Console.length, 1, 'the single injected compiler manifest 503 must be classified precisely');
  const expectedViewer503Console = selectPreviewModuleConsoleErrors(report.console, isExpectedPreviewModuleUrl);
  assert.equal(expectedViewer503Console.length, 1, 'the single injected preview-module 503 must be classified precisely');
  const expectedCompiler503Responses = report.responses.filter(item => item.status === 503
    && item.url === 'http://127.0.0.1:4173/blr/compiler/cache-manifest.json');
  const expectedViewer503Responses = selectPreviewModuleResponses(report.responses, isExpectedPreviewModuleUrl, 503);
  assert.equal(expectedCompiler503Responses.length, 1, 'the injected compiler manifest failure must have one matching response');
  const compilerFailureTokens = injectedFailureTokens.filter(item => item.kind === 'compiler-manifest-http-503');
  assert.equal(compilerFailureTokens.length, 1, 'the compiler failure route must issue one unique response token');
  assert.equal(compilerFailureTokens[0].consumed, true, 'the outer app Request must receive the unique injected failure token');
  assert.ok(Number.isSafeInteger(compilerFailureTokens[0].pageRequestId), 'the injected failure token must bind one exact outer page Request');
  assert.equal(expectedViewer503Responses.length, 1, 'the injected preview module failure must have one matching response');
  assert.equal(previewFailureTokens.length, 1, 'the preview failure route must issue one unique response token');
  assert.equal(previewFailureTokens[0].consumed, true, 'the outer page Request must receive the unique preview failure token');
  assert.ok(Number.isSafeInteger(previewFailureTokens[0].pageRequestId), 'the preview failure token must bind one exact outer page Request');
  const previewRecoveryPhase = report.phases.find(item => item.name === 'retry-after-compiler-manifest-503' && item.state === 'Complete');
  assert.ok(previewRecoveryPhase && report.phases.some(item => item.name === 'retry-after-compiler-manifest-503' && item.recovered),
    'the successful post-failure run and recovery outcome must be recorded');
  const expectedViewerRecoveryResponses = selectPreviewModuleResponsesForPhase(
    report.responses, report.requests, isExpectedPreviewModuleUrl, 200, previewRecoveryPhase,
  );
  assert.equal(expectedViewerRecoveryResponses.length, 1, 'the injected preview module failure must recover with one matching successful response');
  assert.ok(report.previewLoadFailure?.bytes > 100 && /^[a-f0-9]{64}$/.test(report.previewLoadFailure?.sha256 || ''), 'preview failure fallback must retain a nonempty, hashed GLB download');
  assert.ok(report.previewLoadFailure?.names?.length > 0 && report.previewLoadFailure?.vertices > 0 && report.previewLoadFailure?.triangles > 0, 'preview failure fallback GLB must contain usable scene geometry');
  assert.equal(report.previewDeadlineFallback?.downloadEnabled, true, 'preview deadline fallback must leave the download enabled');
  report.expectedInjectedFailures.find(item => item.kind === 'compiler-manifest-http-503').observedConsoleErrors = expected503Console;
  report.expectedInjectedFailures.find(item => item.kind === 'compiler-manifest-http-503').observedResponses = expectedCompiler503Responses;
  Object.assign(report.expectedInjectedFailures.find(item => item.kind === 'compiler-manifest-http-503'), compilerFailureTokens[0]);
  const previewFailureRecord = report.expectedInjectedFailures.find(item => item.kind === 'preview-module-http-503');
  assert.ok(previewFailureRecord, 'the exact preview-module route must record its injected failure');
  previewFailureRecord.observedConsoleErrors = expectedViewer503Console;
  previewFailureRecord.observedResponses = expectedViewer503Responses;
  Object.assign(previewFailureRecord, previewFailureTokens[0]);
  const expectedConsoleErrors = [...expected503Console, ...expectedViewer503Console];
  assert.deepEqual(report.console.filter(item => item.type === 'error' && !expectedConsoleErrors.includes(item)), [], 'page must have no unexpected console errors');
  const expectedFailureResponses = [...expectedCompiler503Responses, ...expectedViewer503Responses];
  assert.deepEqual(unexpectedFailingResponses(report.responses, expectedFailureResponses), [], 'page must have no unexpected failing HTTP responses');
  await waitFor(100);
  await snapshotDecoderWorkers();
  for (const request of report.requests) {
    if (request.failure === 'net::ERR_ABORTED') classifyCompletedPrepareInputAbort(request);
    classifyCompletedPinnedInputAbort(request);
    if (!request.expectedAbort && request.failure === 'net::ERR_ABORTED'
      && new URL(request.url).pathname.endsWith('/compiler/brotli-dec-wasm/pkg/brotli_dec_wasm_bg.wasm')) {
      const proof = buildCompletedDecoderWorkerProof(request, {
        requests: report.requests, workers: report.decoderWorkers, targets: report.decoderWorkerTargets,
        expectedBytes: decoderAsset.size, expectedSha256: decoderAsset.sha256,
      });
      if (proof) expectCompletedDecoderWorkerAbort(request, proof);
    }
    if (!request.expectedAbort && request.failure === 'net::ERR_ABORTED') {
      const asset = ['manifest.json', 'blender.js', 'blender.wasm.gz'].find(name => new URL(request.url).pathname.endsWith(`/runtime/${name}`));
      if (asset) {
        const proof = buildCompletedRuntimeAssetProof(request, {
          requests: report.requests, fetchEvents: report.fetchSignalEvents, readerEvents: report.readerCancelEvents,
          phases: report.phases, expectedRuntimeAssets: runtimePinnedAssets,
        });
        if (proof) expectCompletedRuntimeAssetAbort(request, proof);
      }
    }
    if (!request.expectedAbort && request.failure === 'net::ERR_ABORTED') {
      const proof = buildCanceledRunRuntimeManifestProof(request, {
        requests: report.requests, fetchEvents: report.fetchSignalEvents, readerEvents: report.readerCancelEvents,
        expectedRuntimeAssets: runtimePinnedAssets, cancellation: report.blenderCancellation,
      });
      if (proof) expectCanceledRunRuntimeManifestAbort(request, proof);
    }
  }
  const abortedRequests = report.requests.filter(item => item.failure === 'net::ERR_ABORTED');
  assert.deepEqual(report.requestOracleErrors || [], [], 'every request failure must retain its exact Request identity');
  for (const request of report.requests) assertRequestFailure(request);
  report.expectedAbortedRequests = {
    causes: ['run-cancel', 'runtime-frame-detached', 'document-replaced', 'injected-http-failure', 'completed-prepare-input', 'completed-pinned-input', 'completed-decoder-worker', 'completed-runtime-asset', 'canceled-run-runtime-manifest'],
    observed: abortedRequests.map(({ requestId, url, method, frame, frameId, documentGeneration, runId, runtimeRunId, captureStartRequestId, responseStatus, fromServiceWorker, failure, expectedAbort }) => ({
      requestId, url, method, frame, frameId, documentGeneration, runId, runtimeRunId, captureStartRequestId,
      responseStatus, fromServiceWorker, failure, cause: expectedAbort,
    })),
  };
  report.result = 'passed';
  }
} catch (error) {
  report.result = 'failed';
  report.error = error.stack || String(error);
  throw error;
} finally {
  report.workers = await page.evaluate(() => window.__blrAcceptanceWorkers || []).catch(() => []);
  await fs.writeFile(path.join(out, 'acceptance-report.json'), JSON.stringify(report, null, 2));
  await context.close();
  await browser.close();
  rawCdp.close();
}
