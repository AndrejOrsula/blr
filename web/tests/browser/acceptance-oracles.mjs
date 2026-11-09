import assert from 'node:assert/strict';

const PINNED_COMPILER = 'rustc 1.83.0-dev';

export function assertSuccessfulRunToolchainEvidence(label, language, diagnostics, pythonVersion) {
  if (language === 'rust') {
    const compilerLine = diagnostics.split('\n').findLast(line => line.startsWith('[compile] Success'));
    assert.ok(compilerLine, `${label}: compile success must expose the actual compiler version`);
    assert.match(compilerLine, new RegExp(PINNED_COMPILER.replaceAll('.', '\\.')),
      `${label}: must report the pinned compiler implementation/version`);
    return { language, compilerLine };
  }
  assert.equal(language, 'python', `${label}: successful run must identify Rust or Python`);
  assert.match(pythonVersion || '', /^3\.13\./,
    `${label}: Python run must report Blender's embedded Python runtime`);
  return { language, pythonVersion };
}

export async function waitForInjectedFailureRunCapture(injection, getCapture, timeoutMs = 5000) {
  assert.ok(Number.isSafeInteger(timeoutMs) && timeoutMs > 0, 'injected failure capture timeout must be positive');
  const deadline = Date.now() + timeoutMs;
  while (Date.now() <= deadline) {
    const capture = getCapture();
    assert.ok(capture && capture.startRequestId === injection.captureStartRequestId,
      'injected failure must remain attached to its exact active app run capture');
    if (Number.isSafeInteger(capture.runId)) {
      assert.equal(injection.expectedRunId, capture.runId,
        'injected failure must carry the exact captured app run ID before release');
      return capture.runId;
    }
    await new Promise(resolve => setTimeout(resolve, 5));
  }
  throw new Error('injected failure was not released because its exact app run ID was not captured');
}

export function assertRustFixtureDiagnostics(label, stage, diagnostics, expectedMessage, compileEvidence = {}) {
  assert.match(diagnostics, expectedMessage, `${label}: expected fixture-specific error`);
  if (stage === 'compile-failure') {
    assert.equal(compileEvidence.state, 'error', `${label}: compile stage must fail`);
    assert.match(compileEvidence.label || '', /Compilation failed/, `${label}: compile stage must report compilation failure`);
    assert.match(diagnostics, /^.*\[error\] Rust compilation failed with exit code 1\./m,
      `${label}: must fail during Rust compilation`);
    assert.doesNotMatch(diagnostics, /^\[compile\] Success|^\[guest\]/m,
      `${label}: compile-failure fixture must not reach the guest`);
    return;
  }

  assert.ok(['guest-failure', 'guest-policy-failure', 'scene-output-failure', 'bridge-validation-failure'].includes(stage), `${label}: unknown expected fixture stage`);
  assert.equal(compileEvidence.pinnedCompilerVersion, PINNED_COMPILER,
    `${label}: must use the pinned Rust compiler`);
  if (stage === 'guest-failure') {
    assert.equal(compileEvidence.state, 'complete', `${label}: Rust compilation must succeed before guest execution`);
    assert.match(compileEvidence.label || '', /Rust compiled; guest execution failed/,
      `${label}: compile stage must prove the guest ran after successful compilation`);
    assert.match(diagnostics, /^\[guest boundary\].*"termination":"(?!completed")[a-z-]+"/m,
      `${label}: expected a guest runtime failure`);
    assert.match(diagnostics, /^\[error\] Rust guest run failed with exit code 1\./m,
      `${label}: expected the guest failure stage`);
    assert.doesNotMatch(diagnostics, /^\[guest\] Completed · exit 0\./m,
      `${label}: guest failure must not be a scene-validation failure`);
    return;
  }

  if (stage === 'guest-policy-failure') {
    assert.equal(compileEvidence.state, 'complete', `${label}: Rust compilation must succeed before guest policy inspection`);
    assert.match(compileEvidence.label || '', /Rust compiled; guest execution failed/,
      `${label}: compile stage must prove the guest was attempted after successful compilation`);
    assert.match(diagnostics, /^\[error\] Rust guest run failed with exit code 1\./m,
      `${label}: expected the guest-policy failure stage`);
    assert.equal(compileEvidence.guestWorkerDelta, 0, `${label}: rejected guest must not create a Worker`);
    assert.doesNotMatch(diagnostics, /^\[guest boundary\]/m,
      `${label}: policy rejection must occur before a guest boundary starts`);
    return;
  }

  assert.match(diagnostics, /^\[compile\] Success · rustc 1\.83\.0-dev$/m,
    `${label}: scene validation requires a successful pinned compile`);
  assert.match(diagnostics, /^\[guest boundary\].*"termination":"completed"/m,
    `${label}: scene validation requires a completed guest`);
  assert.match(diagnostics, /^\[guest\] Completed · exit 0\./m,
    `${label}: scene validation requires guest exit 0`);
  assert.match(diagnostics, /^\[error\] (?!Rust guest run failed).+/m,
    `${label}: expected rejection after guest execution`);
  if (stage === 'scene-output-failure') {
    assert.equal(compileEvidence.state, 'error', `${label}: malformed scene output must fail in app parsing`);
    assert.match(compileEvidence.label || '', /Scene-command output was invalid/,
      `${label}: malformed scene output must be rejected by the Rust output parser`);
    return;
  }

  assert.equal(compileEvidence.state, 'complete', `${label}: bridge preflight must follow successful Rust execution`);
  assert.match(compileEvidence.label || '', /Rust rustc 1\.83\.0-dev succeeded/,
    `${label}: bridge preflight must retain successful pinned compile evidence`);
  assert.match(diagnostics, /^\[runtime\] Running rust in isolated headless Blender\./m,
    `${label}: expected the browser bridge validation call`);
  assert.equal(compileEvidence.runtimeRequestDelta, 0,
    `${label}: bridge validation must reject before Blender runtime assets are requested`);
}
export function expectAbortedRequest(record, cause) {
  assert.ok(Number.isSafeInteger(record?.requestId), 'expected abort must identify one request');
  assert.ok(Number.isSafeInteger(record?.frameId), 'expected abort must identify its frame');
  assert.ok(cause && cause.frameId === record.frameId, 'abort cause must name the request frame');
  if (cause.kind === 'run-cancel') {
    const sameAppRun = Number.isSafeInteger(record.runId) && record.runId === cause.runId;
    const sameRuntimeRun = typeof record.runtimeRunId === 'string' && record.runtimeRunId === cause.runtimeRunId;
    assert.ok(sameAppRun || sameRuntimeRun, 'run cancellation must identify the affected app or runtime run');
  } else if (cause.kind === 'runtime-frame-detached') {
    assert.ok(typeof record.runtimeRunId === 'string' && record.runtimeRunId === cause.runtimeRunId,
      'frame teardown must identify the affected runtime run');
  } else if (cause.kind === 'document-replaced') {
    assert.ok(Number.isSafeInteger(record.documentGeneration)
      && record.documentGeneration === cause.documentGeneration,
    'navigation supersession must identify the affected document');
  } else {
    assert.fail(`unknown abort cause: ${cause.kind}`);
  }
  record.expectedAbort = { ...cause, requestId: record.requestId, frameId: record.frameId };
}

export function createRuntimeCancellationIntent({ firstRequestId, runId, runtimeRunId, frameId }) {
  assert.ok(Number.isSafeInteger(firstRequestId), 'cancellation intent must capture its first possible request ID');
  assert.ok(Number.isSafeInteger(runId), 'cancellation intent must name the owning app run');
  assert.equal(typeof runtimeRunId, 'string');
  assert.ok(runtimeRunId.length > 0, 'cancellation intent must name the exact runtime run');
  assert.ok(Number.isSafeInteger(frameId), 'cancellation intent must name the exact runtime frame');
  return { firstRequestId, lastRequestId: null, runId, runtimeRunId, frameId, active: true };
}

export function closeRuntimeCancellationIntent(intent, lastRequestId) {
  assert.equal(intent?.active, true, 'only an active cancellation intent can close');
  assert.ok(Number.isSafeInteger(lastRequestId) && lastRequestId >= intent.firstRequestId - 1,
    'cancellation intent must record its final request-ID boundary');
  intent.lastRequestId = lastRequestId;
  intent.active = false;
}

export function expectRuntimeCancellationRequest(record, intent) {
  if (!intent?.active) return false;
  const requestId = record?.requestId;
  if (!Number.isSafeInteger(requestId) || requestId < intent.firstRequestId
    || record.frameId !== intent.frameId || record.runtimeRunId !== intent.runtimeRunId) return false;
  assert.equal(record.expectedAbort, undefined, 'cancellation intent cannot overwrite another request cause');
  expectAbortedRequest(record, {
    kind: 'run-cancel', frameId: intent.frameId, runId: intent.runId, runtimeRunId: intent.runtimeRunId,
  });
  return true;
}

export function recordRequestLifecycle(record, event, details = {}) {
  if (event === 'response') {
    record.responseReceived = true;
    record.responseStatus = details.status;
    return;
  }
  if (event === 'requestfinished') {
    record.settled = true;
    return;
  }
  if (event === 'requestfailed') {
    record.failure = details.failure || 'unknown';
    record.settled = true;
    return;
  }
  assert.fail(`unknown request lifecycle event: ${event}`);
}

export function expectInjectedFailureAbort(record, details) {
  assert.ok(Number.isSafeInteger(record?.requestId), 'injected failure must identify one request');
  assert.ok(Number.isSafeInteger(record?.frameId), 'injected failure must identify its frame');
  assert.ok(Number.isSafeInteger(record.documentGeneration), 'injected failure must identify its document');
  assert.equal(details?.status, 503, 'only the configured injected 503 can explain this abort');
  assert.equal(details?.responseToken, details?.expectedToken, 'outer response must carry the unique injected-failure token');
  assert.equal(details?.candidateCount, 1, 'injected-failure token must resolve to one route and one page Request');
  assert.equal(details?.requestId, record.requestId, 'injected failure must bind the exact page Request identity');
  assert.equal(details?.expectedFrameId, record.frameId, 'injected failure must bind the route’s expected page frame');
  assert.equal(details?.expectedDocumentGeneration, record.documentGeneration, 'injected failure must bind the route’s expected page document');
  const appRun = Number.isSafeInteger(record.runId) && record.runId === details?.expectedRunId;
  const runtimeRun = typeof record.runtimeRunId === 'string' && record.runtimeRunId === details?.expectedRuntimeRunId;
  assert.ok(appRun || runtimeRun, 'injected failure must identify the exact affected app or runtime run');
  assert.equal(details?.url, record.url, 'injected failure must bind the exact page Request URL');
  record.injectedResponseToken = details.responseToken;
  record.expectedAbort = {
    kind: 'injected-http-failure', requestId: record.requestId, frameId: record.frameId,
    documentGeneration: record.documentGeneration, runId: record.runId, runtimeRunId: record.runtimeRunId, status: details.status,
    expectedFrameId: details.expectedFrameId, expectedDocumentGeneration: details.expectedDocumentGeneration,
    expectedRunId: details.expectedRunId, expectedRuntimeRunId: details.expectedRuntimeRunId,
    name: details.name, responseToken: details.responseToken, url: record.url,
  };
}

export function consumeInjectedFailureToken(tokens, record, response) {
  const token = response?.token;
  assert.equal(typeof token, 'string', 'injected 503 response must carry its unique fixture token');
  const matches = tokens.filter(item => item.token === token);
  assert.equal(matches.length, 1, 'injected response token must identify exactly one configured route');
  const injection = matches[0];
  assert.equal(injection.consumed, false, 'injected response token may be consumed only once');
  assert.equal(response.status, injection.status, 'injected response token must accompany the configured status');
  assert.equal(record.url, injection.url, 'injected response token must accompany the configured URL');
  assert.equal(record.responseStatus, injection.status, 'exact page Request must have the configured response status');
  expectInjectedFailureAbort(record, {
    kind: injection.kind, status: injection.status, name: injection.name,
    responseToken: token, expectedToken: injection.token, candidateCount: matches.length,
    requestId: record.requestId, expectedFrameId: injection.expectedFrameId,
    expectedDocumentGeneration: injection.expectedDocumentGeneration,
    expectedRunId: injection.expectedRunId, expectedRuntimeRunId: injection.expectedRuntimeRunId,
    url: record.url,
  });
  injection.consumed = true;
  injection.pageRequestId = record.requestId;
  return injection;
}

export function buildCompletedPinnedInputProof(record, { requests, fetchEvents, readerEvents, phases, expectedBytes }) {
  if (!Number.isSafeInteger(expectedBytes) || expectedBytes <= 0
    || record?.failure !== 'net::ERR_ABORTED' || record.expectedAbort) return null;
  const sameIdentity = item => item.url === record.url && item.frameId === record.frameId
    && item.documentGeneration === record.documentGeneration && item.appRunId === record.runId
    && item.captureStartRequestId === record.captureStartRequestId;
  const requestCandidates = requests.filter(item => item.url === record.url && item.method === 'GET'
    && item.resourceType === 'fetch' && item.frameId === record.frameId
    && item.documentGeneration === record.documentGeneration && item.runId === record.runId
    && item.captureStartRequestId === record.captureStartRequestId);
  const fetchStarts = fetchEvents.filter(item => item.event === 'start' && sameIdentity(item));
  if (requestCandidates.length !== 1 || fetchStarts.length !== 1) return null;
  const fetchId = fetchStarts[0].fetchId;
  const exactFetchEvents = fetchEvents.filter(item => item.fetchId === fetchId && sameIdentity(item));
  const responses = exactFetchEvents.filter(item => item.event === 'response' && item.status === 200);
  const readers = readerEvents.filter(item => item.fetchId === fetchId && sameIdentity(item));
  const completions = readers.filter(item => item.event === 'read-complete');
  if (responses.length !== 1 || exactFetchEvents.some(item => item.event === 'rejected')
    || completions.length !== 1 || completions[0].bytesRead !== expectedBytes || completions[0].signalAborted !== false
    || readers.some(item => item.event === 'read-error' || item.event === 'reader-cancel')) return null;
  const consumers = phases.filter(phase => phase.runId === record.runId && phase.frameId === record.frameId
    && phase.documentGeneration === record.documentGeneration && phase.state !== 'Canceled'
    && /^\[compile\] Success · rustc 1\.83\.0-dev$/m.test(phase.diagnostics || ''));
  if (consumers.length !== 1) return null;
  const consumer = consumers[0];
  const read = completions[0];
  return {
    requestCandidateCount: requestCandidates.length, fetchCandidateCount: fetchStarts.length,
    readCompletionCount: completions.length, consumerCount: consumers.length,
    url: record.url, frameId: record.frameId, documentGeneration: record.documentGeneration,
    runId: record.runId, captureStartRequestId: record.captureStartRequestId,
    fetchId, fetchResponseStatus: responses[0].status, readCompleted: true,
    bytesRead: read.bytesRead, expectedBytes, signalAborted: read.signalAborted,
    verifiedConsumer: true,
    consumer: { name: consumer.name, state: consumer.state, runId: consumer.runId, compilerVersion: 'rustc 1.83.0-dev' },
  };
}

export function expectCompletedPinnedInputAbort(record, proof) {
  assert.ok(Number.isSafeInteger(record?.requestId), 'completed pinned input must identify one failed Request');
  assert.equal(record.failure, 'net::ERR_ABORTED', 'completed pinned input classification applies only to the observed abort');
  assert.equal(record.method, 'GET', 'pinned input must use the expected GET request');
  assert.equal(record.resourceType, 'fetch', 'pinned input must be an application fetch');
  assert.equal(record.responseStatus, 200, 'pinned input must have returned HTTP 200');
  assert.equal(record.fromServiceWorker, true, 'pinned input must match the observed service-worker response path');
  assert.equal(proof?.requestCandidateCount, 1, 'fetch observer must map to exactly one Playwright Request');
  assert.equal(proof?.fetchCandidateCount, 1, 'one instrumented fetch must map to the Request');
  assert.equal(proof?.readCompletionCount, 1, 'one full reader completion must map to the fetch');
  assert.equal(proof?.consumerCount, 1, 'one successful pinned-input consumer must map to the Request run');
  assert.equal(proof?.url, record.url, 'pinned input proof must identify the exact full URL');
  assert.equal(proof?.frameId, record.frameId, 'pinned input proof must identify the exact frame');
  assert.equal(proof?.documentGeneration, record.documentGeneration, 'pinned input proof must identify the exact document');
  assert.equal(proof?.runId, record.runId, 'pinned input proof must identify the exact app run');
  assert.equal(proof?.captureStartRequestId, record.captureStartRequestId, 'pinned input proof must belong to the exact captured run invocation');
  assert.ok(Number.isSafeInteger(proof?.fetchId), 'pinned input proof must identify one instrumented fetch');
  assert.equal(proof?.fetchResponseStatus, 200, 'instrumented fetch must resolve with HTTP 200');
  assert.equal(proof?.readCompleted, true, 'instrumented response body must reach EOF');
  assert.ok(Number.isSafeInteger(proof?.bytesRead) && proof.bytesRead > 0, 'pinned input proof must record body bytes read');
  assert.equal(proof.bytesRead, proof.expectedBytes, 'full response body must equal the exact pinned byte count');
  assert.equal(proof?.verifiedConsumer, true, 'same run must complete pinned compiler verification and compilation');
  assert.ok(typeof proof?.consumer?.name === 'string' && proof.consumer.name.length > 0,
    'pinned-input proof must name the successful consumer run');
  assert.equal(proof.consumer.runId, proof.runId, 'successful consumer must be the exact app run');
  assert.notEqual(proof.consumer.state, 'Canceled', 'successful consumer must not be canceled');
  assert.equal(proof.consumer.compilerVersion, PINNED_COMPILER,
    'successful consumer must prove the pinned compiler version');
  assert.equal(proof?.signalAborted, false, 'successful reader must not have an aborted fetch signal');
  assert.equal(record.expectedAbort, undefined, 'completed pinned input cannot replace a separately recorded cause');
  record.expectedAbort = {
    kind: 'completed-pinned-input', requestId: record.requestId, url: record.url,
    frameId: record.frameId, documentGeneration: record.documentGeneration, runId: record.runId,
    captureStartRequestId: record.captureStartRequestId,
    fetchId: proof.fetchId, bytesRead: proof.bytesRead, expectedBytes: proof.expectedBytes,
    consumer: proof.consumer,
  };
}

export function buildCompletedPrepareInputProof(record, { requests, fetchEvents, readerEvents, readyEvents, expectedInputs }) {
  if (record?.failure !== 'net::ERR_ABORTED' || record.runId != null || record.captureStartRequestId != null) return null;
  const entries = Object.entries(expectedInputs || {});
  const requiredAssets = ['examples-manifest', 'blr-helper', 'blr-library'];
  if (entries.length !== requiredAssets.length || requiredAssets.some(asset => !expectedInputs?.[asset])
    || entries.some(([asset]) => !requiredAssets.includes(asset))
    || !entries.some(([, input]) => input.url === record.url)) return null;
  const matchesIdentity = item => item.frameId === record.frameId && item.documentGeneration === record.documentGeneration;
  const proofs = [];
  for (const [asset, input] of entries) {
    if (!Number.isSafeInteger(input.size) || !input.url) return null;
    if (asset !== 'examples-manifest' && new URL(input.url).searchParams.get('v') !== input.sha256) return null;
    const candidates = requests.filter(item => item.url === input.url && item.method === 'GET'
      && item.resourceType === 'fetch' && matchesIdentity(item) && item.runId == null && item.captureStartRequestId == null);
    if (candidates.length !== 1 || candidates[0].responseStatus !== 200 || candidates[0].fromServiceWorker !== true) return null;
    const identity = item => item.url === input.url && matchesIdentity(item) && item.appRunId == null
      && item.runtimeRunId == null && item.captureStartRequestId == null;
    const starts = fetchEvents.filter(item => item.event === 'start' && identity(item));
    if (starts.length !== 1) return null;
    const fetchId = starts[0].fetchId;
    const observedFetches = fetchEvents.filter(item => item.fetchId === fetchId && identity(item));
    const responses = observedFetches.filter(item => item.event === 'response' && item.status === 200 && item.signalAborted === false);
    const readers = readerEvents.filter(item => item.fetchId === fetchId && identity(item));
    const completed = readers.filter(item => item.event === 'read-complete' && item.bytesRead === input.size && item.signalAborted === false);
    if (responses.length !== 1 || observedFetches.some(item => item.event === 'rejected') || completed.length !== 1
      || readers.some(item => item.event === 'read-error' || item.event === 'reader-cancel')) return null;
    proofs.push({ asset, requestId: candidates[0].requestId, url: input.url, fetchId, bytesRead: completed[0].bytesRead,
      expectedBytes: input.size, sha256: asset === 'examples-manifest' ? null : input.sha256,
      eofEventSequence: completed[0].eventSequence });
  }
  const requestIds = proofs.map(item => item.requestId);
  const fetchIds = proofs.map(item => item.fetchId);
  if (new Set(requestIds).size !== requiredAssets.length || new Set(fetchIds).size !== requiredAssets.length
    || !requestIds.includes(record.requestId)) return null;
  const lastEof = Math.max(...proofs.map(item => item.eofEventSequence));
  const ready = readyEvents.filter(item => item.frameId === record.frameId && item.documentGeneration === record.documentGeneration
    && item.ready === true && item.eventSequence > lastEof && item.requestCount >= Math.max(...requestIds));
  if (ready.length !== 1) return null;
  return { kind: 'completed-prepare-input', requestId: record.requestId, requestIds, fetchIds,
    url: record.url, frameId: record.frameId, documentGeneration: record.documentGeneration,
    inputs: proofs, readyEventSequence: ready[0].eventSequence, successfulPrepare: true };
}

export function expectCompletedPrepareInputAbort(record, proof) {
  assert.equal(record.failure, 'net::ERR_ABORTED', 'prepare-input proof applies only to an observed abort');
  assert.equal(record.expectedAbort, undefined, 'prepare-input proof cannot replace a separately recorded cause');
  assert.equal(proof?.kind, 'completed-prepare-input', 'prepare-input proof must name its consumer stage');
  assert.ok(Array.isArray(proof?.requestIds) && proof.requestIds.includes(record.requestId) && proof.requestIds.length === 3,
    'prepare-input proof must include exactly the manifest, helper and authoring-library Requests');
  assert.equal(proof?.frameId, record.frameId, 'prepare-input proof must bind the exact frame');
  assert.equal(proof?.documentGeneration, record.documentGeneration, 'prepare-input proof must bind the exact document');
  assert.equal(proof?.successfulPrepare, true, 'same document must finish prepare and become ready');
  assert.ok(proof.inputs.some(input => input.asset === 'examples-manifest' && input.bytesRead === input.expectedBytes),
    'prepare must consume the exact manifest body');
  for (const asset of ['blr-helper', 'blr-library']) {
    assert.ok(proof.inputs.some(input => input.asset === asset && input.bytesRead === input.expectedBytes
      && input.sha256 === new URL(input.url).searchParams.get('v')),
    `prepare must consume the exact ${asset} version validated against the manifest digest`);
  }
  record.expectedAbort = { ...proof };
}

export function buildCompletedDecoderWorkerProof(record, { requests, workers, targets, expectedBytes, expectedSha256 }) {
  if (record?.failure !== 'net::ERR_ABORTED' || !Number.isSafeInteger(expectedBytes) || typeof expectedSha256 !== 'string') return null;
  const sameIdentity = item => item.url === record.url && item.method === 'GET' && item.resourceType === 'fetch'
    && item.frameId === record.frameId && item.documentGeneration === record.documentGeneration
    && item.runId === record.runId && item.captureStartRequestId === record.captureStartRequestId;
  const pageRequests = requests.filter(sameIdentity);
  if (pageRequests.length !== 2 || !pageRequests.some(item => item.requestId === record.requestId)
    || new Set(pageRequests.map(item => item.requestId)).size !== 2
    || pageRequests.some(item => item.settled !== true || item.responseStatus !== 200 || item.fromServiceWorker !== true
      || (item.failure != null && item.failure !== 'net::ERR_ABORTED'))) return null;
  const allDecoderWorkers = workers.filter(worker => {
    try { return new URL(worker.scriptUrl).pathname.endsWith('/compiler/decode-worker.js'); } catch { return false; }
  });
  const allDecoderTargets = targets.filter(target => {
    try { return target.type === 'worker' && new URL(target.targetUrl).pathname.endsWith('/compiler/decode-worker.js'); } catch { return false; }
  });
  if (allDecoderWorkers.length !== allDecoderTargets.length
    || new Set(allDecoderWorkers.map(worker => worker.id)).size !== allDecoderWorkers.length
    || new Set(allDecoderTargets.map(target => target.targetId)).size !== allDecoderTargets.length
    || new Set(allDecoderWorkers.map(worker => worker.name)).size !== allDecoderWorkers.length
    || new Set(allDecoderTargets.map(target => target.workerName)).size !== allDecoderTargets.length
    || allDecoderWorkers.some(worker => !allDecoderTargets.some(target => worker.name === target.workerName && worker.targetUrl === target.targetUrl))) return null;
  const pageWorkers = workers.filter(worker => worker.scriptUrl === worker.targetUrl
    && new URL(worker.scriptUrl).pathname.endsWith('/compiler/decode-worker.js')
    && worker.frameId === record.frameId && worker.documentGeneration === record.documentGeneration
    && worker.runId === record.runId && worker.captureStartRequestId === record.captureStartRequestId
    && worker.name?.startsWith('blr-pinned-toolchain-decoder|') && worker.name.endsWith(worker.id));
  if (pageWorkers.length !== 2 || new Set(pageWorkers.map(worker => worker.id)).size !== 2
    || new Set(pageWorkers.map(worker => worker.expectedAsset)).size !== 2
    || !['rustc', 'sysroot'].every(asset => pageWorkers.some(worker => worker.expectedAsset === asset))) return null;
  const decoderTargets = allDecoderTargets.filter(target => pageWorkers.some(worker => worker.name === target.workerName));
  if (decoderTargets.length !== 2 || new Set(decoderTargets.map(target => target.targetId)).size !== 2) return null;
  const workerConsumers = [];
  for (const worker of pageWorkers) {
    if (workers.filter(item => item.id === worker.id).length !== 1) return null;
    const ownedTargets = decoderTargets.filter(target => target.workerName === worker.name && target.targetUrl === worker.scriptUrl);
    if (ownedTargets.length !== 1) return null;
    const target = ownedTargets[0];
    const matchingRequests = target.requests.filter(item => item.url === worker.init?.decoderUrl && item.method === 'GET');
    if (matchingRequests.length !== 1) return null;
    const request = matchingRequests[0];
    if (request.url !== record.url || request.method !== 'GET'
      || request.response?.status !== 200 || request.response?.fromServiceWorker !== true) return null;
    const completedNormally = request.terminal?.event === 'Network.loadingFinished'
      && request.terminal.errorText == null && request.terminal.canceled !== true;
    const canceledAfterResponse = request.terminal?.event === 'Network.loadingFailed'
      && request.terminal.errorText === 'net::ERR_ABORTED' && request.terminal.canceled === true;
    if (!completedNormally && !canceledAfterResponse) return null;
    if (worker.init?.decoderUrl !== record.url || worker.init?.decoderBytes !== expectedBytes
      || worker.init?.decoderSha256 !== expectedSha256 || worker.init?.asset !== worker.expectedAsset) return null;
    const messages = worker.messages;
    const lastRead = messages.findLastIndex(item => item.phase === 'fetch' && item.asset === 'brotli-decoder'
      && item.state === 'update' && item.loadedBytes === expectedBytes && item.totalBytes === expectedBytes);
    const verifyStart = messages.findIndex(item => item.phase === 'verify' && item.asset === 'brotli-decoder'
      && item.state === 'start' && item.loadedBytes === expectedBytes);
    const verifyComplete = messages.findIndex(item => item.phase === 'verify' && item.asset === 'brotli-decoder'
      && item.state === 'complete' && item.loadedBytes === expectedBytes);
    const ready = messages.findIndex(item => item.type === 'ready');
    const decodeComplete = messages.findIndex(item => item.phase === 'decode' && item.state === 'complete' && item.asset === worker.init.asset);
    const result = messages.findIndex(item => item.type === 'result' && item.byteLength > 0);
    if (lastRead < 0 || verifyStart <= lastRead || verifyComplete <= verifyStart || ready <= verifyComplete
      || decodeComplete <= ready || result <= decodeComplete) return null;
    workerConsumers.push({ workerId: worker.id, targetId: target.targetId, cdpRequestId: request.requestId,
      asset: worker.init.asset, bytes: expectedBytes, sha256: expectedSha256 });
  }
  if (new Set(workerConsumers.map(item => item.cdpRequestId)).size !== 2) return null;
  return {
    kind: 'completed-decoder-worker', requestId: record.requestId,
    pageRequestIds: pageRequests.map(item => item.requestId),
    pageRequestStates: pageRequests.map(item => ({ requestId: item.requestId, failure: item.failure || null })), url: record.url,
    frameId: record.frameId, documentGeneration: record.documentGeneration, runId: record.runId,
    captureStartRequestId: record.captureStartRequestId, workerConsumers,
    responseStatus: 200, fromServiceWorker: true, consumerComplete: true,
  };
}

export function expectCompletedDecoderWorkerAbort(record, proof) {
  assert.equal(record.failure, 'net::ERR_ABORTED', 'decoder-worker classification applies only to an observed abort');
  assert.equal(record.expectedAbort, undefined, 'decoder-worker proof cannot replace a separately recorded cause');
  assert.equal(proof?.requestId, record.requestId, 'decoder proof must bind the exact page Request');
  assert.equal(proof?.url, record.url, 'decoder proof must bind the exact full URL');
  assert.equal(proof?.frameId, record.frameId, 'decoder proof must bind the exact frame');
  assert.equal(proof?.documentGeneration, record.documentGeneration, 'decoder proof must bind the exact document');
  assert.equal(proof?.runId, record.runId, 'decoder proof must bind the exact app run');
  assert.equal(proof?.captureStartRequestId, record.captureStartRequestId, 'decoder proof must bind the captured run invocation');
  assert.ok(Array.isArray(proof?.pageRequestIds) && proof.pageRequestIds.includes(record.requestId)
    && proof.pageRequestIds.length === 2 && Array.isArray(proof?.workerConsumers) && proof.workerConsumers.length === 2,
  'decoder proof must bind the complete two-request/two-worker consumer set');
  assert.ok(Array.isArray(proof.pageRequestStates) && proof.pageRequestStates.length === 2
    && proof.pageRequestStates.some(item => item.requestId === record.requestId && item.failure === 'net::ERR_ABORTED')
    && proof.pageRequestStates.every(item => item.failure === null || item.failure === 'net::ERR_ABORTED'),
  'decoder proof must record both terminal page request states and classify only this failed member');
  assert.equal(proof?.responseStatus, 200, 'decoder response must be HTTP 200');
  assert.equal(proof?.fromServiceWorker, true, 'decoder response must follow the observed service-worker path');
  assert.equal(proof?.consumerComplete, true, 'same Worker must complete pinned verification and decode');
  record.expectedAbort = { ...proof };
}

function completedRuntimeAssetRead(record, { requests, fetchEvents, readerEvents, expectedRuntimeAssets }) {
  if (record?.failure !== 'net::ERR_ABORTED' || !record.runtimeRunId
    || !['manifest.json', 'blender.js', 'blender.wasm.gz'].some(name => record.url === expectedRuntimeAssets?.[name]?.url)) return null;
  const verifiedAsset = new URL(record.url).pathname.split('/').at(-1);
  const assetMetadata = expectedRuntimeAssets[verifiedAsset];
  if (record.responseStatus !== 200 || record.fromServiceWorker !== true) return null;
  const identity = item => item.url === record.url && item.frameId === record.frameId && item.runtimeRunId === record.runtimeRunId;
  const requestCandidates = requests.filter(item => identity(item) && item.method === 'GET' && item.resourceType === 'fetch');
  const starts = fetchEvents.filter(item => item.event === 'start' && identity(item));
  if (requestCandidates.length !== 1 || requestCandidates[0].requestId !== record.requestId || starts.length !== 1) return null;
  const fetchId = starts[0].fetchId;
  const events = fetchEvents.filter(item => item.fetchId === fetchId && identity(item));
  const responses = events.filter(item => item.event === 'response' && item.status === 200 && item.signalAborted === false);
  const readers = readerEvents.filter(item => item.fetchId === fetchId && identity(item));
  const eof = readers.filter(item => item.event === 'read-complete');
  if (responses.length !== 1 || events.some(item => item.event === 'rejected') || eof.length !== 1
    || eof[0].bytesRead !== assetMetadata.size || eof[0].signalAborted !== false
    || readers.some(item => item.event === 'read-error' || item.event === 'reader-cancel')) return null;
  if (verifiedAsset === 'manifest.json' && eof[0].sha256 !== assetMetadata.sha256) return null;
  return { verifiedAsset, assetMetadata, fetchId, eof: eof[0] };
}

export function buildCompletedRuntimeAssetProof(record, { requests, fetchEvents, readerEvents, phases, expectedRuntimeAssets }) {
  const read = completedRuntimeAssetRead(record, { requests, fetchEvents, readerEvents, expectedRuntimeAssets });
  if (!read) return null;
  const { verifiedAsset, assetMetadata, fetchId } = read;
  const eof = [read.eof];
  const runtimeEvents = phases.flatMap(phase => phase.runtimeEvents || []).filter(event => event.runId === record.runtimeRunId
    && event.__acceptanceSourceUrl === record.frame);
  const progress = runtimeEvents.filter(event => event.type === 'progress').map(event => event.progress);
  for (const name of ['blender.js', 'blender.wasm.gz']) {
    const metadata = expectedRuntimeAssets[name];
    if (!Number.isSafeInteger(metadata?.size) || !/^[a-f0-9]{64}$/.test(metadata.sha256 || '')) return null;
    const runRequests = requests.filter(item => item.url === metadata.url && item.frameId === record.frameId
      && item.runtimeRunId === record.runtimeRunId && item.method === 'GET' && item.resourceType === 'fetch');
    const complete = progress.filter(item => item?.phase === 'fetch' && item.asset === name && item.state === 'complete'
      && item.loadedBytes === metadata.size && item.totalBytes === metadata.size && item.error == null);
    const verify = progress.filter(item => item?.phase === 'verify' && item.asset === name && item.state === 'complete' && item.error == null);
    if (runRequests.length !== 1 || runRequests[0].responseStatus !== 200 || complete.length !== 1 || verify.length !== 1) return null;
  }
  const manifestMetadata = expectedRuntimeAssets['manifest.json'];
  const manifestRequests = requests.filter(item => item.url === manifestMetadata?.url && item.frameId === record.frameId
    && item.runtimeRunId === record.runtimeRunId && item.method === 'GET' && item.resourceType === 'fetch');
  const manifestComplete = progress.filter(item => item?.phase === 'fetch' && item.asset === 'runtime/manifest.json'
    && item.state === 'complete' && item.loadedBytes === manifestMetadata?.size && item.error == null);
  if (manifestRequests.length !== 1 || manifestRequests[0].responseStatus !== 200 || manifestComplete.length !== 1) return null;
  const wasmEntries = runtimeEvents.filter(event => event.type === 'progress' && event.progress?.phase === 'unpack'
    && event.progress.asset === 'blender.wasm' && event.progress.state === 'complete'
    && event.progress.loadedBytes === expectedRuntimeAssets['blender.wasm'].size
    && event.progress.totalBytes === expectedRuntimeAssets['blender.wasm'].size);
  const wasmVerifies = runtimeEvents.filter(event => event.type === 'progress' && event.progress?.phase === 'verify'
    && event.progress.asset === 'blender.wasm' && event.progress.state === 'complete' && event.progress.error == null);
  const exits = runtimeEvents.filter(event => event.type === 'exit' && event.status === 0);
  const results = runtimeEvents.filter(event => event.type === 'result' && event.scene?.schema === 'blr-scene-v1'
    && Array.isArray(event.scene.objects) && event.scene.objects.length > 0
    && event.identity?.module === '_blr_browser_probe' && event.identity?.origin === 'built-in'
    && event.identity?.has_file === false && event.identity?.blender_version?.join('.') === '5.2.2'
    && event.identity?.blender_build_hash === 'd13f752e3b9c' && event.identity?.inventory_unchanged === true);
  if (wasmEntries.length !== 1 || wasmVerifies.length !== 1 || exits.length !== 1 || results.length !== 1) return null;
  const urlHash = new URL(record.url).searchParams.get('v');
  if (verifiedAsset === 'manifest.json') {
    if (urlHash !== null || !/^[a-f0-9]{64}$/.test(eof[0].sha256 || '')) return null;
  } else if (urlHash !== assetMetadata.sha256) return null;
  return { kind: 'completed-runtime-asset', requestId: record.requestId, url: record.url,
    frameId: record.frameId, runtimeRunId: record.runtimeRunId, fetchId, bytesRead: eof[0].bytesRead,
    expectedBytes: assetMetadata.size, expectedSha256: assetMetadata.sha256, asset: verifiedAsset, responseStatus: 200,
    assetVerified: true, manifestBytesVerified: verifiedAsset !== 'manifest.json' || eof[0].sha256 === assetMetadata.sha256,
    unpackVerified: true, expectedWasmBytes: expectedRuntimeAssets['blender.wasm'].size,
    expectedWasmSha256: expectedRuntimeAssets['blender.wasm'].sha256,
    runtimeExitStatus: exits[0].status, resultOk: true };
}

// Chromium can report a service-worker fetch as ERR_ABORTED after its body reached EOF. A canceled
// Blender run cannot supply the same-run exit and result that buildCompletedRuntimeAssetProof
// requires, so its runtime manifest is classified only when the exact iframe fetch read the
// artifact-pinned manifest bytes and hash and the recorded cancellation owns that run and frame.
export function buildCanceledRunRuntimeManifestProof(record, { requests, fetchEvents, readerEvents, expectedRuntimeAssets, cancellation }) {
  if (record?.url !== expectedRuntimeAssets?.['manifest.json']?.url || new URL(record.url).searchParams.has('v')) return null;
  if (cancellation?.status !== 'Canceled' || cancellation.frameRemoved !== true || !Number.isSafeInteger(cancellation.frameId)
    || record.runtimeRunId !== cancellation.runId || record.frameId !== cancellation.frameId) return null;
  const read = completedRuntimeAssetRead(record, { requests, fetchEvents, readerEvents, expectedRuntimeAssets });
  if (!read || !/^[a-f0-9]{64}$/.test(read.eof.sha256 || '')) return null;
  return { kind: 'canceled-run-runtime-manifest', requestId: record.requestId, url: record.url, frameId: record.frameId,
    runtimeRunId: record.runtimeRunId, fetchId: read.fetchId, bytesRead: read.eof.bytesRead,
    expectedBytes: read.assetMetadata.size, expectedSha256: read.assetMetadata.sha256, responseStatus: 200,
    manifestBytesVerified: read.eof.sha256 === read.assetMetadata.sha256, cancelStatus: cancellation.status };
}

export function expectCanceledRunRuntimeManifestAbort(record, proof) {
  assert.equal(record.failure, 'net::ERR_ABORTED', 'canceled-run manifest classification applies only to an observed abort');
  assert.equal(record.expectedAbort, undefined, 'canceled-run manifest proof cannot replace a separately recorded cause');
  assert.equal(proof?.kind, 'canceled-run-runtime-manifest', 'canceled-run manifest proof must carry its kind');
  assert.equal(proof?.requestId, record.requestId, 'canceled-run manifest proof must bind the exact page Request');
  assert.equal(proof?.url, record.url, 'canceled-run manifest proof must bind the exact manifest URL');
  assert.equal(proof?.frameId, record.frameId, 'canceled-run manifest proof must bind the exact iframe');
  assert.equal(proof?.runtimeRunId, record.runtimeRunId, 'canceled-run manifest proof must bind the exact runtime run');
  assert.equal(proof?.bytesRead, proof?.expectedBytes, 'canceled-run manifest must reach its pinned EOF');
  assert.equal(proof?.manifestBytesVerified, true, 'canceled-run manifest body must match its artifact SHA-256');
  record.expectedAbort = { ...proof };
}

export function expectCompletedRuntimeAssetAbort(record, proof) {
  assert.equal(record.failure, 'net::ERR_ABORTED', 'runtime asset classification applies only to an observed abort');
  assert.equal(record.expectedAbort, undefined, 'runtime proof cannot replace a separately recorded cause');
  assert.equal(proof?.requestId, record.requestId, 'runtime proof must bind the exact page Request');
  assert.equal(proof?.url, record.url, 'runtime proof must bind the exact asset URL');
  assert.equal(proof?.frameId, record.frameId, 'runtime proof must bind the exact iframe');
  assert.equal(proof?.runtimeRunId, record.runtimeRunId, 'runtime proof must bind the exact runtime run');
  assert.equal(proof?.bytesRead, proof?.expectedBytes, 'runtime proof must consume the exact pinned byte count');
  if (proof?.asset === 'manifest.json') {
    assert.equal(new URL(record.url).searchParams.get('v'), null, 'runtime manifest URL must be the exact unversioned path');
    assert.equal(proof?.manifestBytesVerified, true, 'runtime manifest body must match its artifact SHA-256');
  } else {
    assert.equal(proof?.expectedSha256, new URL(record.url).searchParams.get('v'), 'runtime URL must carry its exact manifest digest');
  }
  assert.equal(proof?.assetVerified, true, 'runtime manifest asset hash must verify');
  assert.equal(proof?.unpackVerified, true, 'decompressed Blender Wasm must verify');
  assert.ok(Number.isSafeInteger(proof?.expectedWasmBytes) && /^[a-f0-9]{64}$/.test(proof?.expectedWasmSha256 || ''),
    'runtime proof must identify the exact decompressed Wasm pin');
  assert.equal(proof?.runtimeExitStatus, 0, 'same runtime must exit successfully');
  assert.equal(proof?.resultOk, true, 'same runtime must return a successful result');
  record.expectedAbort = { ...proof };
}

export function assertRequestFailure(record) {
  if (!record.failure) return;
  if (record.failure !== 'net::ERR_ABORTED') {
    assert.fail(`request ${record.requestId} failed: ${record.failure}`);
  }
  const cause = record.expectedAbort;
  assert.ok(cause, `request ${record.requestId} aborted without a recorded cause: ${record.url}`);
  assert.equal(cause.requestId, record.requestId, 'abort cause must identify this exact request');
  assert.equal(cause.frameId, record.frameId, 'abort cause must identify this exact frame');
  if (cause.kind === 'run-cancel') {
    assert.ok((record.runId === cause.runId) || (record.runtimeRunId === cause.runtimeRunId),
      `request ${record.requestId} does not belong to the canceled run`);
  } else if (cause.kind === 'runtime-frame-detached') {
    assert.equal(record.runtimeRunId, cause.runtimeRunId, `request ${record.requestId} belongs to another runtime frame`);
  } else if (cause.kind === 'document-replaced') {
    assert.equal(record.documentGeneration, cause.documentGeneration,
      `request ${record.requestId} belongs to another document`);
  } else if (cause.kind === 'injected-http-failure') {
    assert.ok((Number.isSafeInteger(cause.expectedRunId) && record.runId === cause.expectedRunId)
      || (typeof cause.expectedRuntimeRunId === 'string' && record.runtimeRunId === cause.expectedRuntimeRunId),
    `request ${record.requestId} belongs to another app or runtime run`);
    assert.equal(record.frameId, cause.expectedFrameId, `request ${record.requestId} belongs to another injected-route frame`);
    assert.equal(record.documentGeneration, cause.documentGeneration, `request ${record.requestId} belongs to another document`);
    assert.equal(record.url, cause.url, `request ${record.requestId} has another URL`);
    assert.equal(record.responseStatus, cause.status, `request ${record.requestId} lacks the recorded injected HTTP response`);
    assert.equal(record.injectedResponseToken, cause.responseToken, `request ${record.requestId} lacks its exact injected response token`);
    assert.ok(typeof cause.responseToken === 'string' && cause.responseToken.length > 0,
      `request ${record.requestId} lacks the unique injected response token`);
  } else if (cause.kind === 'completed-pinned-input') {
    assert.equal(record.url, cause.url, `request ${record.requestId} has another pinned input URL`);
    assert.equal(record.documentGeneration, cause.documentGeneration, `request ${record.requestId} belongs to another document`);
    assert.equal(record.runId, cause.runId, `request ${record.requestId} belongs to another pinned-input run`);
    assert.ok(Number.isSafeInteger(cause.fetchId), `request ${record.requestId} lacks its exact fetch identity`);
    assert.equal(cause.bytesRead, cause.expectedBytes, `request ${record.requestId} lacks complete pinned body consumption`);
  } else if (cause.kind === 'completed-prepare-input') {
    assert.equal(record.url, cause.url, `request ${record.requestId} has another prepare input URL`);
    assert.equal(record.frameId, cause.frameId, `request ${record.requestId} belongs to another prepare frame`);
    assert.equal(record.documentGeneration, cause.documentGeneration, `request ${record.requestId} belongs to another prepare document`);
    assert.ok(Array.isArray(cause.requestIds) && cause.requestIds.includes(record.requestId) && cause.requestIds.length === 3,
      `request ${record.requestId} lacks the exact manifest/helper/library request group`);
    assert.equal(cause.successfulPrepare, true, `request ${record.requestId} lacks same-document prepare readiness`);
  } else if (cause.kind === 'completed-decoder-worker') {
    assert.equal(record.url, cause.url, `request ${record.requestId} has another decoder URL`);
    assert.equal(record.documentGeneration, cause.documentGeneration, `request ${record.requestId} belongs to another document`);
    assert.equal(record.runId, cause.runId, `request ${record.requestId} belongs to another decoder run`);
    assert.equal(record.captureStartRequestId, cause.captureStartRequestId, `request ${record.requestId} belongs to another captured run`);
    assert.ok(Array.isArray(cause.pageRequestIds) && cause.pageRequestIds.includes(record.requestId)
      && cause.pageRequestIds.length === 2 && Array.isArray(cause.workerConsumers) && cause.workerConsumers.length === 2,
    `request ${record.requestId} lacks the complete decoder request/consumer group`);
    assert.equal(cause.consumerComplete, true, `request ${record.requestId} lacks completed decoder consumption`);
  } else if (cause.kind === 'canceled-run-runtime-manifest') {
    assert.equal(record.url, cause.url, `request ${record.requestId} has another runtime manifest URL`);
    assert.equal(record.runtimeRunId, cause.runtimeRunId, `request ${record.requestId} belongs to another runtime run`);
    assert.equal(record.responseStatus, 200, `request ${record.requestId} lacks its successful manifest response`);
    assert.equal(record.fromServiceWorker, true, `request ${record.requestId} lacks its exact service-worker response`);
    assert.equal(cause.bytesRead, cause.expectedBytes, `request ${record.requestId} lacks its full pinned manifest body`);
    assert.equal(cause.manifestBytesVerified, true, `request ${record.requestId} lacks exact runtime manifest byte hash verification`);
    assert.equal(cause.cancelStatus, 'Canceled', `request ${record.requestId} lacks its recorded run cancellation`);
  } else if (cause.kind === 'completed-runtime-asset') {
    assert.equal(record.url, cause.url, `request ${record.requestId} has another runtime asset URL`);
    assert.equal(record.frameId, cause.frameId, `request ${record.requestId} belongs to another runtime iframe`);
    assert.equal(record.runtimeRunId, cause.runtimeRunId, `request ${record.requestId} belongs to another runtime run`);
    assert.equal(record.responseStatus, 200, `request ${record.requestId} lacks its successful runtime response`);
    assert.equal(record.fromServiceWorker, true, `request ${record.requestId} lacks its exact service-worker response`);
    assert.equal(cause.bytesRead, cause.expectedBytes, `request ${record.requestId} lacks its full pinned asset body`);
    assert.equal(cause.assetVerified, true, `request ${record.requestId} lacks runtime manifest verification`);
    assert.equal(cause.unpackVerified, true, `request ${record.requestId} lacks decompressed Wasm verification`);
    assert.equal(cause.runtimeExitStatus, 0, `request ${record.requestId} lacks same-run success`);
    assert.equal(cause.resultOk, true, `request ${record.requestId} lacks a successful scene result`);
    if (cause.asset === 'manifest.json') assert.equal(cause.manifestBytesVerified, true,
      `request ${record.requestId} lacks exact runtime manifest byte hash verification`);
  } else {
    assert.fail(`unknown abort cause: ${cause.kind}`);
  }
}

export function unexpectedFailingResponses(responses, expected = []) {
  return responses.filter(item => item.status >= 400 && !expected.includes(item));
}
