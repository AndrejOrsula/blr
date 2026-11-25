import assert from 'node:assert/strict';
import test from 'node:test';
import { assertRequestFailure, unexpectedFailingResponses, assertSuccessfulRunToolchainEvidence, assertRustFixtureDiagnostics, buildCanceledRunRuntimeManifestProof, buildCompletedDecoderWorkerProof, buildCompletedPinnedInputProof, buildCompletedPrepareInputProof, buildCompletedRuntimeAssetProof, closeRuntimeCancellationIntent, consumeInjectedFailureToken, createRuntimeCancellationIntent, expectAbortedRequest, expectCanceledRunRuntimeManifestAbort, expectCompletedDecoderWorkerAbort, expectCompletedPinnedInputAbort, expectCompletedPrepareInputAbort, expectCompletedRuntimeAssetAbort, expectRuntimeCancellationRequest, recordRequestLifecycle, waitForInjectedFailureRunCapture } from './acceptance-oracles.mjs';

const compileFailure = '[stderr] error: this file contains an unclosed delimiter\n[error] Rust compilation failed with exit code 1. See diagnostics above.';
const guestFailure = '[compile] Success · rustc 1.83.0-dev\n[guest boundary] {"termination":"error"}\n[error] Rust guest run failed with exit code 1. See diagnostics above.';
const guestPolicyFailure = '[compile] Success · rustc 1.83.0-dev\n[error] Rust guest run failed with exit code 1. See diagnostics above.\n[stderr] guest rejected: unsupported import wasi_snapshot_preview1.path_open';
const outputLimitFailure = '[guest boundary] {"termination":"output-limit"}\n[error] Rust guest run failed with exit code 1. See diagnostics above.';
const memoryFailure = '[stderr] memory allocation of \n[stderr] 314572800\n[stderr]  bytes failed\n[guest boundary] {"termination":"error"}\n[error] Rust guest run failed with exit code 1. See diagnostics above.';
const sceneValidationFailure = '[compile] Success · rustc 1.83.0-dev\n[guest boundary] {"termination":"completed"}\n[guest] Completed · exit 0.\n[error] Expected exactly one BLR_SCENE_COMMANDS JSON line on Rust stdout.';
const bridgeValidationFailure = '[compile] Success · rustc 1.83.0-dev\n[guest boundary] {"termination":"completed"}\n[guest] Completed · exit 0.\n[runtime] Running rust in isolated headless Blender.\n[error] location coordinates must be finite and within the 1000 bound';
const compileFailureEvidence = { state: 'error', label: 'Rust compile: Compilation failed' };
const guestFailureEvidence = { state: 'complete', label: 'Rust compile: Rust compiled; guest execution failed', pinnedCompilerVersion: 'rustc 1.83.0-dev' };
const guestPolicyEvidence = { ...guestFailureEvidence, guestWorkerDelta: 0 };
const sceneOutputEvidence = { state: 'error', label: 'Rust compile: Scene-command output was invalid', pinnedCompilerVersion: 'rustc 1.83.0-dev' };
const bridgeValidationEvidence = { state: 'complete', label: 'Rust compile: Rust rustc 1.83.0-dev succeeded', pinnedCompilerVersion: 'rustc 1.83.0-dev', runtimeRequestDelta: 0 };

test('successful run toolchain oracle requires Rust compiler or Python runtime evidence by language', () => {
  assert.deepEqual(assertSuccessfulRunToolchainEvidence('Rust', 'rust', '[compile] Success · rustc 1.83.0-dev', null), {
    language: 'rust', compilerLine: '[compile] Success · rustc 1.83.0-dev',
  });
  assert.throws(() => assertSuccessfulRunToolchainEvidence('Rust missing compiler', 'rust', '', null), /compile success must expose/);
  assert.throws(() => assertSuccessfulRunToolchainEvidence('Rust wrong compiler', 'rust', '[compile] Success · rustc 1.82.0', null), /pinned compiler/);
  assert.deepEqual(assertSuccessfulRunToolchainEvidence('Python', 'python', '', '3.13.7'), {
    language: 'python', pythonVersion: '3.13.7',
  });
  assert.throws(() => assertSuccessfulRunToolchainEvidence('Python missing runtime', 'python', '', null), /embedded Python runtime/);
});

test('injected failure waits for the exact captured run ID before release', async () => {
  const injection = { captureStartRequestId: 12, expectedRunId: null };
  const capture = { startRequestId: 12, runId: null };
  const pending = waitForInjectedFailureRunCapture(injection, () => capture, 100);
  await new Promise(resolve => setTimeout(resolve, 0));
  capture.runId = 34;
  injection.expectedRunId = 34;
  assert.equal(await pending, 34);
  await assert.rejects(waitForInjectedFailureRunCapture(injection, () => ({ startRequestId: 13, runId: 35 }), 100),
    /exact active app run capture/);
  await assert.rejects(waitForInjectedFailureRunCapture({ captureStartRequestId: 13, expectedRunId: null },
    () => ({ startRequestId: 13, runId: null }), 10), /not captured/);
});

test('fixture oracle requires each fixture failure at its claimed phase', () => {
  assert.doesNotThrow(() => assertRustFixtureDiagnostics('syntax', 'compile-failure', compileFailure, /unclosed delimiter/i, compileFailureEvidence));
  assert.throws(() => assertRustFixtureDiagnostics('syntax negative', 'compile-failure',
    '[stderr] error: unrelated failure\n[error] Rust compilation failed with exit code 1.', /unclosed delimiter/i, compileFailureEvidence));
  assert.doesNotThrow(() => assertRustFixtureDiagnostics('panic', 'guest-failure', guestFailure, /guest run failed/i, guestFailureEvidence));
  assert.doesNotThrow(() => assertRustFixtureDiagnostics('output limit', 'guest-failure', outputLimitFailure,
    /guest run failed/i, guestFailureEvidence));
  assert.throws(() => assertRustFixtureDiagnostics('memory compiler negative', 'guest-failure',
    '[stderr] error: memory allocation failed\n[error] Rust compilation failed with exit code 1.', /memory allocation/i, guestFailureEvidence),
  /guest runtime failure/);
  assert.doesNotThrow(() => assertRustFixtureDiagnostics('memory', 'guest-failure', memoryFailure,
    /memory allocation of\s+\[stderr\]\s+314572800\s+\[stderr\]\s+bytes failed/, guestFailureEvidence));
  assert.throws(() => assertRustFixtureDiagnostics('memory unrelated guest error', 'guest-failure',
    guestFailure, /memory allocation of\s+\[stderr\]\s+314572800\s+\[stderr\]\s+bytes failed/, guestFailureEvidence), /fixture-specific error/);
  assert.doesNotThrow(() => assertRustFixtureDiagnostics('filesystem policy', 'guest-policy-failure', guestPolicyFailure,
    /unsupported import wasi_snapshot_preview1\.path_open/, guestPolicyEvidence));
  assert.throws(() => assertRustFixtureDiagnostics('filesystem worker negative', 'guest-policy-failure', guestPolicyFailure,
    /unsupported import wasi_snapshot_preview1\.path_open/, { ...guestPolicyEvidence, guestWorkerDelta: 1 }), /must not create a Worker/);
  assert.throws(() => assertRustFixtureDiagnostics('filesystem boundary negative', 'guest-policy-failure',
    guestPolicyFailure.replace('[error]', '[guest boundary] {"termination":"error"}\n[error]'),
    /unsupported import wasi_snapshot_preview1\.path_open/, guestPolicyEvidence), /before a guest boundary/);
  assert.doesNotThrow(() => assertRustFixtureDiagnostics('scene output', 'scene-output-failure',
    sceneValidationFailure, /Expected exactly one BLR_SCENE_COMMANDS/, sceneOutputEvidence));
  assert.throws(() => assertRustFixtureDiagnostics('scene parse negative', 'scene-output-failure',
    sceneValidationFailure, /Expected exactly one BLR_SCENE_COMMANDS/, { ...sceneOutputEvidence, state: 'complete' }),
  /malformed scene output must fail in app parsing/);
  assert.doesNotThrow(() => assertRustFixtureDiagnostics('bridge validation', 'bridge-validation-failure',
    bridgeValidationFailure, /location coordinates must be finite and within the 1000 bound/, bridgeValidationEvidence));
  assert.throws(() => assertRustFixtureDiagnostics('bridge started negative', 'bridge-validation-failure',
    bridgeValidationFailure, /location coordinates must be finite and within the 1000 bound/,
    { ...bridgeValidationEvidence, runtimeRequestDelta: 1 }), /before Blender runtime assets/);
  assert.throws(() => assertRustFixtureDiagnostics('bridge guest negative', 'bridge-validation-failure',
    sceneValidationFailure, /Expected exactly one BLR_SCENE_COMMANDS/, bridgeValidationEvidence),
  /browser bridge validation call/);
  assert.throws(() => assertRustFixtureDiagnostics('scene compile negative', 'scene-output-failure',
    compileFailure, /unclosed delimiter/, sceneOutputEvidence), /successful pinned compile/);
});

test('abort oracle binds expected cancellations to one request, run, frame, or document', () => {
  const canceled = { requestId: 7, url: 'http://local/runtime/blender.js', frameId: 4, runtimeRunId: 'runtime-A', failure: 'net::ERR_ABORTED' };
  expectAbortedRequest(canceled, { kind: 'run-cancel', frameId: 4, runId: 12, runtimeRunId: 'runtime-A' });
  assert.doesNotThrow(() => assertRequestFailure(canceled));

  const unrelated = { requestId: 8, url: canceled.url, frameId: 4, runtimeRunId: 'runtime-B', failure: 'net::ERR_ABORTED' };
  assert.throws(() => expectAbortedRequest(unrelated,
    { kind: 'run-cancel', frameId: 4, runId: 12, runtimeRunId: 'runtime-A' }), /affected app or runtime run/);
  assert.throws(() => assertRequestFailure(unrelated), /without a recorded cause/);

  const sameUrlDifferentRequest = { ...canceled, requestId: 9, runtimeRunId: 'runtime-A', expectedAbort: canceled.expectedAbort };
  assert.throws(() => assertRequestFailure(sameUrlDifferentRequest), /exact request/);

  const superseded = { requestId: 10, url: 'http://local/examples.json', frameId: 1, documentGeneration: 3, failure: 'net::ERR_ABORTED' };
  expectAbortedRequest(superseded, { kind: 'document-replaced', frameId: 1, documentGeneration: 3, navigationId: 4 });
  assert.doesNotThrow(() => assertRequestFailure(superseded));
  assert.throws(() => expectAbortedRequest({ ...superseded, documentGeneration: 2 },
    { kind: 'document-replaced', frameId: 1, documentGeneration: 3, navigationId: 4 }), /affected document/);

  const failed = { requestId: 11, url: 'http://local/asset', frameId: 1, failure: 'net::ERR_CONNECTION_RESET' };
  assert.throws(() => assertRequestFailure(failed), /ERR_CONNECTION_RESET/);
});

test('runtime cancellation intent covers only requests in its exact frame and active request-ID window', () => {
  const intent = createRuntimeCancellationIntent({ firstRequestId: 40, runId: 12, runtimeRunId: 'runtime-owned', frameId: 4 });
  const during = { requestId: 41, url: 'http://local/runtime/blender.js', frameId: 4, runtimeRunId: 'runtime-owned' };
  assert.equal(expectRuntimeCancellationRequest(during, intent), true);
  assert.equal(during.expectedAbort.kind, 'run-cancel');
  assert.equal(during.expectedAbort.runId, 12);
  during.failure = 'net::ERR_ABORTED';
  assert.doesNotThrow(() => assertRequestFailure(during));

  const before = { requestId: 39, url: during.url, frameId: 4, runtimeRunId: 'runtime-owned', failure: 'net::ERR_ABORTED' };
  const wrongFrame = { requestId: 42, url: during.url, frameId: 5, runtimeRunId: 'runtime-owned', failure: 'net::ERR_ABORTED' };
  const wrongRun = { requestId: 42, url: during.url, frameId: 4, runtimeRunId: 'unrelated-runtime', failure: 'net::ERR_ABORTED' };
  assert.equal(expectRuntimeCancellationRequest(before, intent), false);
  assert.equal(expectRuntimeCancellationRequest(wrongFrame, intent), false);
  assert.equal(expectRuntimeCancellationRequest(wrongRun, intent), false);
  assert.throws(() => assertRequestFailure(before), /without a recorded cause/);
  assert.throws(() => assertRequestFailure(wrongFrame), /without a recorded cause/);
  assert.throws(() => assertRequestFailure(wrongRun), /without a recorded cause/);

  closeRuntimeCancellationIntent(intent, 42);
  const afterWithinWindow = { requestId: 42, url: during.url, frameId: 4, runtimeRunId: 'runtime-owned', failure: 'net::ERR_ABORTED' };
  const after = { requestId: 43, url: during.url, frameId: 4, runtimeRunId: 'runtime-owned', failure: 'net::ERR_ABORTED' };
  assert.equal(expectRuntimeCancellationRequest(afterWithinWindow, intent), false);
  assert.equal(expectRuntimeCancellationRequest(after, intent), false);
  assert.throws(() => assertRequestFailure(afterWithinWindow), /without a recorded cause/);
  assert.throws(() => assertRequestFailure(after), /without a recorded cause/);
});

test('response headers leave the exact request pending until a terminal lifecycle event', () => {
  const superseded = { requestId: 21, url: 'http://local/examples.json', frameId: 1, documentGeneration: 4, settled: false };
  recordRequestLifecycle(superseded, 'response');
  assert.equal(superseded.responseReceived, true);
  assert.equal(superseded.settled, false, 'response headers do not finish a streaming body');
  expectAbortedRequest(superseded,
    { kind: 'document-replaced', frameId: 1, documentGeneration: 4, navigationId: 5 });
  recordRequestLifecycle(superseded, 'requestfailed', { failure: 'net::ERR_ABORTED' });
  assert.doesNotThrow(() => assertRequestFailure(superseded));
  assert.equal(superseded.settled, true);

  const unrelated = { requestId: 22, url: superseded.url, frameId: 1, documentGeneration: 4, settled: false };
  recordRequestLifecycle(unrelated, 'response');
  recordRequestLifecycle(unrelated, 'requestfailed', { failure: 'net::ERR_ABORTED' });
  assert.throws(() => assertRequestFailure(unrelated), /without a recorded cause/);
});

test('only the exact injected 503 request can explain its failed fetch abort', () => {
  const injected = { requestId: 31, url: 'http://local/compiler/cache-manifest.json', frameId: 1, documentGeneration: 4, runId: 9, settled: false };
  recordRequestLifecycle(injected, 'response', { status: 503 });
  const routeToken = {
    kind: 'compiler-manifest-http-503', url: injected.url, status: 503, token: 'fixture-token-1', consumed: false,
    expectedFrameId: 1, expectedDocumentGeneration: 4, expectedRunId: 9, expectedRuntimeRunId: null,
  };
  const consumed = consumeInjectedFailureToken([routeToken], injected, { token: routeToken.token, status: 503 });
  assert.equal(consumed.pageRequestId, injected.requestId);
  recordRequestLifecycle(injected, 'requestfailed', { failure: 'net::ERR_ABORTED' });
  assert.doesNotThrow(() => assertRequestFailure(injected));

  const sameUrlUnrelated = { ...injected, requestId: 32, runId: 10, expectedAbort: injected.expectedAbort };
  assert.throws(() => assertRequestFailure(sameUrlUnrelated), /exact request/);
  const noRouteIdentity = { requestId: 33, url: injected.url, frameId: 1, documentGeneration: 4, runId: 9, settled: true, failure: 'net::ERR_ABORTED', responseStatus: 503 };
  assert.throws(() => assertRequestFailure(noRouteIdentity), /without a recorded cause/);
  const laterSameUrl = { requestId: 34, url: injected.url, frameId: 1, documentGeneration: 4, runId: 10, settled: false };
  recordRequestLifecycle(laterSameUrl, 'response', { status: 503 });
  assert.throws(() => consumeInjectedFailureToken([routeToken], laterSameUrl,
    { token: 'unrelated-response-token', status: 503 }), /exactly one configured route/);
  const differentRunToken = { ...routeToken, token: 'fixture-token-different-run', consumed: false, expectedRunId: 11 };
  assert.throws(() => consumeInjectedFailureToken([differentRunToken], injected,
    { token: differentRunToken.token, status: 503 }), /exact affected app or runtime run/);
  const differentDocumentToken = { ...routeToken, token: 'fixture-token-different-document', consumed: false, expectedDocumentGeneration: 3 };
  assert.throws(() => consumeInjectedFailureToken([differentDocumentToken], injected,
    { token: differentDocumentToken.token, status: 503 }), /expected page document/);
  const differentFrameToken = { ...routeToken, token: 'fixture-token-different-frame', consumed: false, expectedFrameId: 2 };
  assert.throws(() => consumeInjectedFailureToken([differentFrameToken], injected,
    { token: differentFrameToken.token, status: 503 }), /expected page frame/);
  assert.throws(() => consumeInjectedFailureToken([routeToken, { ...routeToken }], injected,
    { token: routeToken.token, status: 503 }), /exactly one configured route/);
  const freshToken = { ...routeToken, token: 'fixture-token-2', consumed: false };
  assert.throws(() => consumeInjectedFailureToken([freshToken], injected,
    { token: freshToken.token, status: 200 }), /configured status/);
  assert.throws(() => consumeInjectedFailureToken([routeToken], injected,
    { status: 503 }), /carry its unique fixture token/);
  assert.throws(() => consumeInjectedFailureToken([routeToken], injected,
    { token: routeToken.token, status: 503 }), /only once/);
});

test('reader ERR_ABORTED needs one exact completed pinned-input consumer', () => {
  const record = {
    requestId: 41, url: 'http://local/compiler/assets/rustc_opt.wasm.br', method: 'GET', resourceType: 'fetch',
    frameId: 1, documentGeneration: 5, runId: 9, captureStartRequestId: 40,
    responseStatus: 200, fromServiceWorker: true, failure: 'net::ERR_ABORTED',
  };
  const proof = {
    requestCandidateCount: 1, fetchCandidateCount: 1, readCompletionCount: 1, consumerCount: 1,
    url: record.url, frameId: 1, documentGeneration: 5, runId: 9, captureStartRequestId: 40,
    fetchId: 3, fetchResponseStatus: 200, readCompleted: true, bytesRead: 19774341,
    expectedBytes: 19774341, verifiedConsumer: true, signalAborted: false,
    consumer: { name: 'retry-after-compiler-manifest-503', state: 'Complete', runId: 9, compilerVersion: 'rustc 1.83.0-dev' },
  };
  expectCompletedPinnedInputAbort(record, proof);
  assert.equal(record.failure, 'net::ERR_ABORTED', 'browser telemetry remains present in the report');
  assert.doesNotThrow(() => assertRequestFailure(record));

  const rejects = (changes, message) => {
    const candidate = { ...record, expectedAbort: undefined };
    const evidence = { ...proof, ...changes };
    assert.throws(() => expectCompletedPinnedInputAbort(candidate, evidence), message);
    assert.equal(candidate.expectedAbort, undefined, 'rejected evidence must not classify the abort');
  };
  rejects({ requestCandidateCount: 2 }, /exactly one Playwright Request/);
  rejects({ fetchCandidateCount: 2 }, /one instrumented fetch/);
  rejects({ readCompletionCount: 0, readCompleted: false }, /one full reader completion/);
  rejects({ bytesRead: proof.bytesRead - 1 }, /exact pinned byte count/);
  rejects({ consumerCount: 2 }, /one successful pinned-input consumer/);
  rejects({ frameId: 2 }, /exact frame/);
  rejects({ documentGeneration: 4 }, /exact document/);
  rejects({ runId: 10 }, /exact app run/);
  rejects({ signalAborted: true }, /not have an aborted fetch signal/);
  rejects({ verifiedConsumer: false }, /complete pinned compiler verification/);
  const anotherPath = { ...record, requestId: 42, url: 'http://local/compiler/brotli-dec-wasm/pkg/brotli_dec_wasm_bg.wasm' };
  assert.throws(() => expectCompletedPinnedInputAbort(anotherPath, proof), /exact full URL/);
  const nonServiceWorker = { ...record, fromServiceWorker: false };
  assert.throws(() => expectCompletedPinnedInputAbort(nonServiceWorker, proof), /service-worker response path/);
  assert.throws(() => expectCompletedPinnedInputAbort({ ...record, expectedAbort: undefined }, { ...proof, consumer: undefined }), /name the successful consumer/);
  assert.throws(() => expectCompletedPinnedInputAbort({ ...record, expectedAbort: undefined }, { ...proof, consumer: { ...proof.consumer, runId: 10 } }), /exact app run/);
});

test('completed pinned-input proof builder rejects ambiguous and incomplete request traces', () => {
  const record = {
    requestId: 41, url: 'http://local/compiler/assets/rustc_opt.wasm.br', method: 'GET', resourceType: 'fetch',
    frameId: 1, documentGeneration: 5, runId: 9, captureStartRequestId: 40,
    responseStatus: 200, fromServiceWorker: true, failure: 'net::ERR_ABORTED',
  };
  const request = { ...record };
  const fetch = (event, extra = {}) => ({ event, fetchId: 3, url: record.url, frameId: 1, documentGeneration: 5, appRunId: 9, captureStartRequestId: 40, ...extra });
  const reader = (event, extra = {}) => ({ event, fetchId: 3, url: record.url, frameId: 1, documentGeneration: 5, appRunId: 9, captureStartRequestId: 40, ...extra });
  const phase = { name: 'pinned-input-run', runId: 9, frameId: 1, documentGeneration: 5, state: 'Complete', diagnostics: '[compile] Success · rustc 1.83.0-dev' };
  const evidence = {
    requests: [request], fetchEvents: [fetch('start'), fetch('response', { status: 200, signalAborted: false })],
    readerEvents: [reader('read-complete', { bytesRead: 19774341, signalAborted: false })], phases: [phase], expectedBytes: 19774341,
  };
  const proof = buildCompletedPinnedInputProof(record, evidence);
  assert.ok(proof);
  assert.doesNotThrow(() => expectCompletedPinnedInputAbort({ ...record }, proof));
  const rejects = (change) => assert.equal(buildCompletedPinnedInputProof(record, change(evidence)), null);
  rejects(value => ({ ...value, requests: [...value.requests, { ...request, requestId: 42 }] }));
  rejects(value => ({ ...value, fetchEvents: [...value.fetchEvents, fetch('start', { fetchId: 4 })] }));
  rejects(value => ({ ...value, fetchEvents: [...value.fetchEvents, fetch('rejected')] }));
  rejects(value => ({ ...value, readerEvents: [...value.readerEvents, reader('read-error')] }));
  rejects(value => ({ ...value, readerEvents: [...value.readerEvents, reader('reader-cancel')] }));
  rejects(value => ({ ...value, readerEvents: [reader('read-complete', { bytesRead: 19774340, signalAborted: false })] }));
  rejects(value => ({ ...value, readerEvents: [reader('read-complete', { bytesRead: 19774341, signalAborted: true })] }));
  rejects(value => ({ ...value, phases: [...value.phases, { ...phase, name: 'duplicate-consumer' }] }));
  rejects(value => ({ ...value, fetchEvents: [fetch('start', { frameId: 2 }), fetch('response', { frameId: 2, status: 200 })] }));
  rejects(value => ({ ...value, requests: [{ ...request, documentGeneration: 4 }] }));
  assert.equal(buildCompletedPinnedInputProof({ ...record, expectedAbort: { kind: 'run-cancel' } }, evidence), null);
});

test('startup abort proof requires exact manifest/helper/library EOF and same-document ready', () => {
  const sha256 = 'a'.repeat(64);
  const librarySha256 = 'b'.repeat(64);
  const expectedInputs = {
    'examples-manifest': { url: 'http://local/blr/examples.json', size: 13503 },
    'blr-helper': { url: `http://local/blr/blr_demo.rs?v=${sha256}`, size: 15626, sha256 },
    'blr-library': { url: `http://local/blr/libblr.rlib?v=${librarySha256}`, size: 23456, sha256: librarySha256 },
  };
  const manifest = { requestId: 71, url: expectedInputs['examples-manifest'].url, method: 'GET', resourceType: 'fetch', frameId: 1, documentGeneration: 4, runId: null, captureStartRequestId: null, responseStatus: 200, fromServiceWorker: true, failure: 'net::ERR_ABORTED' };
  const helper = { ...manifest, requestId: 72, url: expectedInputs['blr-helper'].url, failure: undefined };
  const library = { ...manifest, requestId: 73, url: expectedInputs['blr-library'].url, failure: undefined };
  const requests = [manifest, helper, library];
  const fetchEvents = [];
  const readerEvents = [];
  for (const [index, input] of Object.values(expectedInputs).entries()) {
    const fetchId = index + 1;
    const identity = { fetchId, url: input.url, frameId: 1, documentGeneration: 4, appRunId: null, runtimeRunId: null, captureStartRequestId: null };
    fetchEvents.push({ ...identity, event: 'start', eventSequence: 1 + index * 4 }, { ...identity, event: 'response', status: 200, signalAborted: false, eventSequence: 2 + index * 4 });
    readerEvents.push({ ...identity, event: 'read-complete', bytesRead: input.size, signalAborted: false, eventSequence: 3 + index * 4 });
  }
  const readyEvents = [{ frameId: 1, documentGeneration: 4, ready: true, eventSequence: 14, requestCount: 73 }];
  const evidence = { requests, fetchEvents, readerEvents, readyEvents, expectedInputs };
  const proof = buildCompletedPrepareInputProof(manifest, evidence);
  assert.ok(proof);
  assert.doesNotThrow(() => expectCompletedPrepareInputAbort({ ...manifest }, proof));
  const rejects = change => assert.equal(buildCompletedPrepareInputProof(manifest, change(evidence)), null);
  rejects(value => ({ ...value, requests: [...value.requests, { ...manifest, requestId: 74 }] }));
  rejects(value => ({ ...value, requests: value.requests.filter(item => item.requestId !== 72) }));
  rejects(value => ({ ...value, fetchEvents: [...value.fetchEvents, { ...value.fetchEvents[0], fetchId: 3 }] }));
  rejects(value => ({ ...value, readerEvents: value.readerEvents.map(event => event.url === expectedInputs['blr-helper'].url ? { ...event, bytesRead: 15625 } : event) }));
  rejects(value => ({ ...value, readerEvents: [...value.readerEvents, { ...value.readerEvents[0], event: 'reader-cancel' }] }));
  rejects(value => ({ ...value, fetchEvents: value.fetchEvents.map(event => event.url === expectedInputs['blr-helper'].url ? { ...event, signalAborted: true } : event) }));
  rejects(value => ({ ...value, readyEvents: [{ ...readyEvents[0], eventSequence: 6 }] }));
  rejects(value => ({ ...value, readyEvents: [{ ...readyEvents[0], documentGeneration: 3 }] }));
  rejects(value => ({ ...value, expectedInputs: { ...expectedInputs, 'blr-library': { ...expectedInputs['blr-library'], sha256: 'c'.repeat(64) } } }));
  rejects(value => ({ ...value, expectedInputs: { ...expectedInputs, 'blr-library': undefined } }));
});

test('decoder Worker proof binds the complete two-request and two-consumer set', () => {
  const record = { requestId: 51, url: 'http://local/blr/compiler/brotli-dec-wasm/pkg/brotli_dec_wasm_bg.wasm', method: 'GET', resourceType: 'fetch', responseStatus: 200, fromServiceWorker: true, failure: 'net::ERR_ABORTED', settled: true, frameId: 1, documentGeneration: 5, runId: 9, captureStartRequestId: 40 };
  const worker = {
    id: 'decoder-worker-1', name: 'blr-pinned-toolchain-decoder|decoder-worker-1', scriptUrl: 'http://local/blr/compiler/decode-worker.js?v=abc', targetUrl: 'http://local/blr/compiler/decode-worker.js?v=abc',
    frameId: 1, documentGeneration: 5, runId: 9, captureStartRequestId: 40, expectedAsset: 'rustc',
    init: { asset: 'rustc', decoderUrl: record.url, decoderBytes: 208439, decoderSha256: '79b29cb1790560f0a0f32b4a31d935e2782875e4a367fde23c81d986b327ec3f' },
    messages: [
      { phase: 'fetch', asset: 'brotli-decoder', state: 'update', loadedBytes: 208439, totalBytes: 208439 },
      { phase: 'verify', asset: 'brotli-decoder', state: 'start', loadedBytes: 208439 },
      { phase: 'verify', asset: 'brotli-decoder', state: 'complete', loadedBytes: 208439 },
      { type: 'ready' }, { phase: 'decode', state: 'complete', asset: 'rustc' }, { type: 'result', byteLength: 1234 },
    ],
  };
  const secondWorker = { ...worker, id: 'decoder-worker-2', name: 'blr-pinned-toolchain-decoder|decoder-worker-2', expectedAsset: 'sysroot', init: { ...worker.init, asset: 'sysroot' }, messages: worker.messages.map(message => ({ ...message, asset: message.asset === 'rustc' ? 'sysroot' : message.asset })) };
  const request = { url: record.url, method: 'GET', requestId: 'cdp-1', response: { status: 200, fromServiceWorker: true }, terminal: { event: 'Network.loadingFailed', errorText: 'net::ERR_ABORTED', canceled: true } };
  const secondRequest = { ...request, requestId: 'cdp-2' };
  const supportRequests = [
    { requestId: 'module-js', url: 'http://local/blr/compiler/brotli-dec-wasm/pkg/brotli_dec_wasm.js', method: 'GET' },
    { requestId: 'asset-loader', url: 'http://local/blr/compiler/asset-loading.js', method: 'GET' },
  ];
  const secondRecord = { ...record, requestId: 52 };
  const target = { type: 'worker', workerName: worker.name, targetUrl: worker.targetUrl, targetId: 'target-1', requests: [...supportRequests, request] };
  const secondTarget = { type: 'worker', workerName: secondWorker.name, targetUrl: secondWorker.targetUrl, targetId: 'target-2', requests: [...supportRequests, secondRequest] };
  const input = { requests: [record, secondRecord], workers: [worker, secondWorker], targets: [target, secondTarget], expectedBytes: 208439, expectedSha256: worker.init.decoderSha256 };
  const proof = buildCompletedDecoderWorkerProof(record, input);
  assert.ok(proof);
  const classified = { ...record };
  expectCompletedDecoderWorkerAbort(classified, proof);
  assert.doesNotThrow(() => assertRequestFailure(classified));
  const secondClassified = { ...secondRecord };
  expectCompletedDecoderWorkerAbort(secondClassified, buildCompletedDecoderWorkerProof(secondRecord, input));
  assert.doesNotThrow(() => assertRequestFailure(secondClassified));
  const mixedRecord = { ...secondRecord, failure: undefined };
  const mixedInput = { ...input, requests: [record, mixedRecord] };
  const mixedProof = buildCompletedDecoderWorkerProof(record, mixedInput);
  assert.ok(mixedProof, 'a complete outer request group may contain one normal sibling and one aborted member');
  assert.deepEqual(mixedProof.pageRequestStates, [{ requestId: 51, failure: 'net::ERR_ABORTED' }, { requestId: 52, failure: null }]);
  expectCompletedDecoderWorkerAbort({ ...record }, mixedProof);
  assert.equal(mixedRecord.expectedAbort, undefined, 'the normally finished sibling must remain ordinary');
  assert.equal(buildCompletedDecoderWorkerProof(mixedRecord, mixedInput), null, 'a normally finished page Request receives no abort classification');
  const finishedPair = { ...input, requests: [{ ...record, failure: undefined }, mixedRecord] };
  assert.equal(buildCompletedDecoderWorkerProof(finishedPair.requests[0], finishedPair), null, 'a fully successful page request group needs no abort proof');
  const mixedTargetInput = { ...mixedInput, targets: mixedInput.targets.map((item, index) => index === 1
    ? { ...item, requests: item.requests.map(requestItem => requestItem.url === record.url
      ? { ...requestItem, terminal: { event: 'Network.loadingFinished', encodedDataLength: 0 } } : requestItem) }
    : item) };
  assert.ok(buildCompletedDecoderWorkerProof(record, mixedTargetInput), 'an exact inner request may finish normally after its complete consumer proof');
  const rejects = (change) => assert.equal(buildCompletedDecoderWorkerProof(record, change(input)), null);
  rejects(value => ({ ...value, requests: [record] }));
  rejects(value => ({ ...value, requests: [...value.requests, { ...record, requestId: 53 }] }));
  rejects(value => ({ ...value, requests: [...value.requests, { ...record, requestId: 54, failure: undefined }] }));
  rejects(value => ({ ...value, requests: [...value.requests, { ...record, requestId: 55, failure: 'net::ERR_CONNECTION_RESET' }] }));
  rejects(value => ({ ...value, requests: value.requests.map((item, index) => index ? { ...item, settled: false } : item) }));
  rejects(value => ({ ...value, requests: value.requests.map(item => ({ ...item, requestId: 51 })) }));
  rejects(value => ({ ...value, requests: value.requests.map((item, index) => index ? { ...item, runId: 10 } : item) }));
  rejects(value => ({ ...value, targets: [...value.targets, { ...target, targetId: 'duplicate-target' }] }));
  rejects(value => ({ ...value, targets: [...value.targets, { ...target, workerName: 'unmatched-decoder-worker', targetId: 'unmatched-target' }] }));
  rejects(value => ({ ...value, workers: [...value.workers, { ...worker, id: 'extra-worker', name: 'blr-pinned-toolchain-decoder|extra-worker' }] }));
  rejects(value => ({ ...value, targets: value.targets.map(item => item.targetId === 'target-2' ? { ...item, requests: [] } : item) }));
  rejects(value => ({ ...value, targets: value.targets.map(item => item.targetId === 'target-1' ? { ...item, workerName: 'wrong-name' } : item) }));
  rejects(value => ({ ...value, targets: value.targets.map(item => item.targetId === 'target-1' ? { ...item, requests: [...item.requests, request] } : item) }));
  rejects(value => ({ ...value, targets: value.targets.map(item => item.targetId === 'target-1' ? { ...item, requests: [{ ...request, response: { status: 200, fromServiceWorker: false } }] } : item) }));
  rejects(value => ({ ...value, targets: value.targets.map(item => item.targetId === 'target-1' ? { ...item, requests: [{ ...request, terminal: null }] } : item) }));
  rejects(value => ({ ...value, targets: value.targets.map(item => item.targetId === 'target-1' ? { ...item, requests: [{ ...request, terminal: { event: 'Network.loadingFailed', errorText: 'net::ERR_CONNECTION_RESET', canceled: false } }] } : item) }));
  rejects(value => ({ ...value, workers: value.workers.map(item => ({ ...item, init: { ...item.init, decoderSha256: '0'.repeat(64) } })) }));
  rejects(value => ({ ...value, workers: value.workers.map(item => ({ ...item, messages: item.messages.filter(message => message.phase !== 'verify') })) }));
  rejects(value => ({ ...value, workers: value.workers.map(item => ({ ...item, messages: item.messages.filter(message => message.type !== 'result') })) }));
  rejects(value => ({ ...value, workers: value.workers.map(item => ({ ...item, frameId: 2 })) }));
});

test('decoder Worker proof replays the frozen full3 mixed page and CDP terminal projection', () => {
  const url = 'http://127.0.0.1:4173/blr/compiler/brotli-dec-wasm/pkg/brotli_dec_wasm_bg.wasm';
  const scriptUrl = 'http://127.0.0.1:4173/blr/compiler/decode-worker.js?blr_app=e2a62bff4571b535bf49f8c5ef61b635947d79f33e7cf6e17d4d5c5fd7887e4b';
  const sha256 = '79b29cb1790560f0a0f32b4a31d935e2782875e4a367fde23c81d986b327ec3f';
  const aborted = { requestId: 186, url, method: 'GET', resourceType: 'fetch', responseStatus: 200, fromServiceWorker: true, failure: 'net::ERR_ABORTED', settled: true, frameId: 1, documentGeneration: 6, runId: 1, captureStartRequestId: 180 };
  const finished = { ...aborted, requestId: 190, failure: undefined };
  const messages = asset => [
    { phase: 'fetch', asset: 'brotli-decoder', state: 'update', loadedBytes: 208439, totalBytes: 208439 },
    { phase: 'verify', asset: 'brotli-decoder', state: 'start', loadedBytes: 208439 },
    { phase: 'verify', asset: 'brotli-decoder', state: 'complete', loadedBytes: 208439 },
    { type: 'ready' }, { phase: 'decode', state: 'complete', asset },
    { type: 'result', byteLength: asset === 'sysroot' ? 74096640 : 95343874 },
  ];
  const workers = [
    { id: 'decoder-worker-8982a2c8-5874-4c57-a839-e820ff44b9d5', name: 'blr-pinned-toolchain-decoder|decoder-worker-8982a2c8-5874-4c57-a839-e820ff44b9d5', expectedAsset: 'sysroot' },
    { id: 'decoder-worker-e9a2cb06-8222-422d-bd3c-cab8df9f2e20', name: 'blr-pinned-toolchain-decoder|decoder-worker-e9a2cb06-8222-422d-bd3c-cab8df9f2e20', expectedAsset: 'rustc' },
  ].map(worker => ({ ...worker, scriptUrl, targetUrl: scriptUrl, frameId: 1, documentGeneration: 6, runId: 1, captureStartRequestId: 180,
    init: { type: 'init', asset: worker.expectedAsset, decoderUrl: url, decoderBytes: 208439, decoderSha256: sha256 },
    messages: messages(worker.expectedAsset) }));
  const cdpRequest = (requestId, terminal) => ({ requestId, url, method: 'GET', response: { status: 200, fromServiceWorker: true }, terminal });
  const targets = [
    { targetId: '69CBA99694C351F9A7A302431FD6E957', type: 'worker', workerName: workers[0].name, targetUrl: scriptUrl,
      requests: [cdpRequest('110.194', { event: 'Network.loadingFailed', errorText: 'net::ERR_ABORTED', canceled: true })] },
    { targetId: 'ED724D27E236CB3818C25543116554E9', type: 'worker', workerName: workers[1].name, targetUrl: scriptUrl,
      requests: [cdpRequest('110.198', { event: 'Network.loadingFinished', encodedDataLength: 0 })] },
  ];
  const input = { requests: [aborted, finished], workers, targets, expectedBytes: 208439, expectedSha256: sha256 };
  const proof = buildCompletedDecoderWorkerProof(aborted, input);
  assert.ok(proof);
  assert.deepEqual(proof.pageRequestStates, [{ requestId: 186, failure: 'net::ERR_ABORTED' }, { requestId: 190, failure: null }]);
  const classified = { ...aborted };
  expectCompletedDecoderWorkerAbort(classified, proof);
  assert.doesNotThrow(() => assertRequestFailure(classified));
  assert.equal(finished.expectedAbort, undefined);
});

test('runtime asset proof binds one iframe request to verified same-run Blender result', () => {
  const frame = 'http://local/blr/runtime-frame.html?run=runtime-1';
  const runtimeRunId = 'runtime-1';
  const assets = {
    'manifest.json': { url: 'http://local/blr/runtime/manifest.json', size: 428, sha256: '4'.repeat(64) },
    'blender.js': { url: 'http://local/blr/runtime/blender.js?v=1111111111111111111111111111111111111111111111111111111111111111', size: 224813, sha256: '1'.repeat(64) },
    'blender.wasm.gz': { url: 'http://local/blr/runtime/blender.wasm.gz?v=2222222222222222222222222222222222222222222222222222222222222222', size: 33039789, sha256: '2'.repeat(64) },
    'blender.wasm': { size: 100000000, sha256: '3'.repeat(64) },
  };
  const record = { requestId: 61, url: assets['blender.js'].url, method: 'GET', resourceType: 'fetch', frame, frameId: 2, runtimeRunId, responseStatus: 200, fromServiceWorker: true, failure: 'net::ERR_ABORTED' };
  const manifestRecord = { ...record, requestId: 63, url: assets['manifest.json'].url, failure: undefined };
  const requests = [record, { ...record, requestId: 62, url: assets['blender.wasm.gz'].url, responseStatus: 200, failure: undefined }, manifestRecord];
  const fetchEvents = [
    { event: 'start', fetchId: 1, url: record.url, frameId: 2, runtimeRunId },
    { event: 'response', fetchId: 1, url: record.url, frameId: 2, runtimeRunId, status: 200, signalAborted: false },
    { event: 'start', fetchId: 2, url: assets['blender.wasm.gz'].url, frameId: 2, runtimeRunId },
    { event: 'response', fetchId: 2, url: assets['blender.wasm.gz'].url, frameId: 2, runtimeRunId, status: 200, signalAborted: false },
    { event: 'start', fetchId: 3, url: assets['manifest.json'].url, frameId: 2, runtimeRunId },
    { event: 'response', fetchId: 3, url: assets['manifest.json'].url, frameId: 2, runtimeRunId, status: 200, signalAborted: false },
  ];
  const readerEvents = [
    { event: 'read-complete', fetchId: 1, url: record.url, frameId: 2, runtimeRunId, bytesRead: 224813, signalAborted: false },
    { event: 'read-complete', fetchId: 2, url: assets['blender.wasm.gz'].url, frameId: 2, runtimeRunId, bytesRead: 33039789, signalAborted: false },
    { event: 'read-complete', fetchId: 3, url: assets['manifest.json'].url, frameId: 2, runtimeRunId, bytesRead: 428, sha256: '4'.repeat(64), signalAborted: false },
  ];
  const progress = (phase, asset, state, loadedBytes, totalBytes = loadedBytes) => ({ channel: 'blr-scene-v1', runId: runtimeRunId, type: 'progress', progress: { phase, asset, state, loadedBytes, totalBytes, error: null }, __acceptanceSourceUrl: frame });
  const phase = { runtimeEvents: [
    progress('fetch', 'runtime/manifest.json', 'complete', 428, null),
    progress('fetch', 'blender.js', 'complete', 224813), progress('verify', 'blender.js', 'complete', null),
    progress('fetch', 'blender.wasm.gz', 'complete', 33039789), progress('verify', 'blender.wasm.gz', 'complete', null),
    progress('unpack', 'blender.wasm', 'complete', 100000000), progress('verify', 'blender.wasm', 'complete', null),
    { runId: runtimeRunId, type: 'exit', status: 0, __acceptanceSourceUrl: frame },
    { runId: runtimeRunId, type: 'result', scene: { schema: 'blr-scene-v1', objects: [{ name: 'cube' }] }, identity: { module: '_blr_browser_probe', origin: 'built-in', has_file: false, blender_version: [5, 2, 2], blender_build_hash: 'd13f752e3b9c', inventory_unchanged: true }, __acceptanceSourceUrl: frame },
  ] };
  const evidence = { requests, fetchEvents, readerEvents, phases: [phase], expectedRuntimeAssets: assets };
  const proof = buildCompletedRuntimeAssetProof(record, evidence);
  assert.ok(proof);
  const classified = { ...record };
  expectCompletedRuntimeAssetAbort(classified, proof);
  assert.doesNotThrow(() => assertRequestFailure(classified));
  const manifestAbort = { ...manifestRecord, failure: 'net::ERR_ABORTED' };
  const manifestProof = buildCompletedRuntimeAssetProof(manifestAbort, evidence);
  assert.ok(manifestProof);
  const manifestClassified = { ...manifestAbort };
  expectCompletedRuntimeAssetAbort(manifestClassified, manifestProof);
  assert.doesNotThrow(() => assertRequestFailure(manifestClassified));
  const rejects = change => assert.equal(buildCompletedRuntimeAssetProof(record, change(evidence)), null);
  rejects(value => ({ ...value, requests: [...value.requests, { ...record, requestId: 63 }] }));
  rejects(value => ({ ...value, fetchEvents: [...value.fetchEvents, { ...fetchEvents[0], fetchId: 3 }] }));
  rejects(value => ({ ...value, readerEvents: [{ ...readerEvents[0], bytesRead: 224812 }, readerEvents[1]] }));
  rejects(value => ({ ...value, readerEvents: [...value.readerEvents, { ...readerEvents[0], event: 'reader-cancel' }] }));
  rejects(value => ({ ...value, fetchEvents: value.fetchEvents.map(event => event.fetchId === 1 ? { ...event, frameId: 4 } : event) }));
  rejects(value => ({ ...value, readerEvents: value.readerEvents.map(event => event.fetchId === 1 ? { ...event, runtimeRunId: 'other-run' } : event) }));
  rejects(value => ({ ...value, expectedRuntimeAssets: { ...assets, 'blender.js': { ...assets['blender.js'], sha256: '4'.repeat(64) } } }));
  rejects(value => ({ ...value, phases: [{ runtimeEvents: phase.runtimeEvents.filter(event => event.progress?.asset !== 'blender.wasm' || event.progress.phase !== 'verify') }] }));
  rejects(value => ({ ...value, phases: [{ runtimeEvents: phase.runtimeEvents.filter(event => event.type !== 'result') }] }));
  assert.equal(buildCompletedRuntimeAssetProof(manifestAbort, { ...evidence, readerEvents: readerEvents.map(event => event.fetchId === 3 ? { ...event, sha256: '5'.repeat(64) } : event) }), null);
  assert.equal(buildCompletedRuntimeAssetProof(manifestAbort, { ...evidence, fetchEvents: [...fetchEvents, { ...fetchEvents[4], fetchId: 4 }] }), null);
  assert.equal(buildCompletedRuntimeAssetProof(manifestAbort, { ...evidence, requests: [...requests, { ...manifestRecord, requestId: 64 }] }), null);
  assert.equal(buildCompletedRuntimeAssetProof(manifestAbort, { ...evidence, phases: [{ runtimeEvents: phase.runtimeEvents.filter(event => event.progress?.asset !== 'runtime/manifest.json') }] }), null);
  assert.equal(buildCompletedRuntimeAssetProof(manifestAbort, { ...evidence, readerEvents: readerEvents.map(event => event.fetchId === 3 ? { ...event, frameId: 9 } : event) }), null);
  assert.equal(buildCompletedRuntimeAssetProof(manifestAbort, { ...evidence, readerEvents: readerEvents.map(event => event.fetchId === 3 ? { ...event, runtimeRunId: 'other-run' } : event) }), null);
  rejects(value => ({ ...value, phases: [{ runtimeEvents: phase.runtimeEvents.map(event => event.type === 'result' ? { ...event, identity: { ...event.identity, inventory_unchanged: false } } : event) }] }));
  rejects(value => ({ ...value, phases: [{ runtimeEvents: phase.runtimeEvents.map(event => ({ ...event, __acceptanceSourceUrl: 'http://local/other-frame' })) }] }));
});

test('canceled-run manifest proof binds a pinned EOF read to the recorded cancellation', () => {
  const frame = 'http://local/blr/runtime-frame.html?run=runtime-1';
  const runtimeRunId = 'runtime-1';
  const assets = {
    'manifest.json': { url: 'http://local/blr/runtime/manifest.json', size: 428, sha256: '4'.repeat(64) },
    'blender.js': { url: 'http://local/blr/runtime/blender.js?v=1111111111111111111111111111111111111111111111111111111111111111', size: 224813, sha256: '1'.repeat(64) },
    'blender.wasm.gz': { url: 'http://local/blr/runtime/blender.wasm.gz?v=2222222222222222222222222222222222222222222222222222222222222222', size: 33039789, sha256: '2'.repeat(64) },
    'blender.wasm': { size: 100000000, sha256: '3'.repeat(64) },
  };
  const record = { requestId: 71, url: assets['manifest.json'].url, method: 'GET', resourceType: 'fetch', frame, frameId: 2, runtimeRunId, responseStatus: 200, fromServiceWorker: true, failure: 'net::ERR_ABORTED' };
  const loader = { ...record, requestId: 72, url: assets['blender.js'].url, expectedAbort: { kind: 'run-cancel', requestId: 72, frameId: 2, runId: 9, runtimeRunId } };
  const evidence = {
    requests: [record, loader],
    fetchEvents: [
      { event: 'start', fetchId: 1, url: record.url, frameId: 2, runtimeRunId },
      { event: 'response', fetchId: 1, url: record.url, frameId: 2, runtimeRunId, status: 200, signalAborted: false },
      { event: 'start', fetchId: 2, url: loader.url, frameId: 2, runtimeRunId },
    ],
    readerEvents: [{ event: 'read-complete', fetchId: 1, url: record.url, frameId: 2, runtimeRunId, bytesRead: 428, sha256: '4'.repeat(64), signalAborted: false }],
    expectedRuntimeAssets: assets,
    cancellation: { runId: runtimeRunId, appRunId: 9, frameId: 2, status: 'Canceled', frameRemoved: true },
  };
  const proof = buildCanceledRunRuntimeManifestProof(record, evidence);
  assert.equal(proof?.kind, 'canceled-run-runtime-manifest');
  const classified = { ...record };
  expectCanceledRunRuntimeManifestAbort(classified, proof);
  assert.doesNotThrow(() => assertRequestFailure(classified));
  assert.throws(() => assertRequestFailure({ ...classified, expectedAbort: { ...classified.expectedAbort, cancelStatus: 'Ready' } }));
  assert.throws(() => expectCanceledRunRuntimeManifestAbort({ ...loader }, proof));
  const rejects = change => assert.equal(buildCanceledRunRuntimeManifestProof(record, change(evidence)), null);
  rejects(value => ({ ...value, cancellation: undefined }));
  rejects(value => ({ ...value, cancellation: { ...value.cancellation, runId: 'other-run' } }));
  rejects(value => ({ ...value, cancellation: { ...value.cancellation, frameId: 4 } }));
  rejects(value => ({ ...value, cancellation: { ...value.cancellation, frameRemoved: false } }));
  rejects(value => ({ ...value, readerEvents: [{ ...value.readerEvents[0], sha256: '5'.repeat(64) }] }));
  rejects(value => ({ ...value, readerEvents: [{ ...value.readerEvents[0], bytesRead: 427 }] }));
  rejects(value => ({ ...value, readerEvents: [] }));
  rejects(value => ({ ...value, readerEvents: [...value.readerEvents, { ...value.readerEvents[0], event: 'reader-cancel' }] }));
  rejects(value => ({ ...value, fetchEvents: [...value.fetchEvents, { ...value.fetchEvents[0], event: 'rejected' }] }));
  rejects(value => ({ ...value, requests: [...value.requests, { ...record, requestId: 73 }] }));
  assert.equal(buildCanceledRunRuntimeManifestProof(loader, evidence), null);
  rejects(value => ({ ...value, cancellation: { ...value.cancellation, status: 'Ready' } }));
  rejects(value => ({ ...value, readerEvents: [{ ...value.readerEvents[0], signalAborted: true }] }));
  rejects(value => ({ ...value, fetchEvents: value.fetchEvents.map(event => event.fetchId === 1 ? { ...event, frameId: 4 } : event) }));
  rejects(value => ({ ...value, readerEvents: [{ ...value.readerEvents[0], runtimeRunId: 'other-run' }] }));
  const versioned = { ...record, url: `${record.url}?v=${'4'.repeat(64)}` };
  assert.equal(buildCanceledRunRuntimeManifestProof(versioned, { ...evidence, expectedRuntimeAssets: { ...assets, 'manifest.json': { ...assets['manifest.json'], url: versioned.url } }, requests: [versioned, loader] }), null);
  assert.throws(() => expectCanceledRunRuntimeManifestAbort({ ...record }, { ...proof, url: loader.url }));
  assert.throws(() => expectCanceledRunRuntimeManifestAbort({ ...record }, { ...proof, requestId: 72 }));
  assert.equal(buildCanceledRunRuntimeManifestProof({ ...record, fromServiceWorker: false }, evidence), null);
  assert.equal(buildCanceledRunRuntimeManifestProof({ ...record, failure: 'net::ERR_FAILED' }, evidence), null);
});

test('unexpectedFailingResponses keeps every 4xx/5xx the run did not expect', () => {
  const ok = { url: '/app.js', status: 200 };
  const redirect = { url: '/old', status: 304 };
  const notFound = { url: '/missing.js', status: 404 };
  const injected = { url: '/compiler/manifest.json', status: 503 };
  const crashed = { url: '/runtime/blender.wasm', status: 500 };
  const responses = [ok, redirect, notFound, injected, crashed];
  assert.deepEqual(unexpectedFailingResponses(responses), [notFound, injected, crashed]);
  assert.deepEqual(unexpectedFailingResponses(responses, [injected]), [notFound, crashed]);
  assert.deepEqual(unexpectedFailingResponses([ok, redirect]), []);
});
