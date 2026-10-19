import assert from 'node:assert/strict';
import {
  appGraphRevisionFromResponses,
  createPreviewModuleFailureHandler,
  createPreviewModuleUrlMatcher,
  selectPreviewModuleConsoleErrors,
  selectPreviewModuleResponses,
  selectPreviewModuleResponsesForPhase,
} from './preview-module.mjs';

const base = 'http://127.0.0.1:4173/blr/';
const revision = 'fe2424e19037e1e8e7d38a3c9db9c0b23a65146b5a381da78ddc353447f3e9ba';
const moduleUrl = `${base}vendor/model-viewer.min.js?blr_app=${revision}`;
const matcher = createPreviewModuleUrlMatcher(base, revision);
const appResponses = [
  { url: `${base}app.js?blr_app=${revision}`, status: 200 },
  { url: `${base}app.js?blr_app=${revision}`, status: 200 },
];

assert.equal(appGraphRevisionFromResponses(appResponses, base), revision);
assert.equal(matcher(moduleUrl), true, 'captured graph-versioned module URL must match');
assert.equal(matcher(`${base}vendor/model-viewer.min.js`), false, 'legacy unversioned module URL must not match');
assert.equal(matcher(`${base}vendor/model-viewer.min.js?blr_app=${'0'.repeat(64)}`), false, 'another graph revision must not match');
assert.equal(matcher(`http://localhost:4173/blr/vendor/model-viewer.min.js?blr_app=${revision}`), false, 'another origin must not match');
assert.equal(matcher(`${base}vendor/model-viewer.min.js?blr_app=${revision}&blr_app=${revision}`), false, 'duplicate revision parameters must not match');
assert.equal(matcher(`${base}vendor/model-viewer.min.js?blr_app=${revision}&cache=1`), false, 'extra query parameters must not match');
assert.equal(matcher(`${base}vendor/other.js?blr_app=${revision}`), false, 'another pathname must not match');
assert.throws(() => appGraphRevisionFromResponses([
  { url: `${base}app.js?blr_app=${revision}&blr_app=${revision}`, status: 200 },
], base), /invalid revision URL/);
assert.throws(() => appGraphRevisionFromResponses([
  { url: `${base}app.js?blr_app=${revision}`, status: 200 },
  { url: `${base}app.js?blr_app=${'0'.repeat(64)}`, status: 200 },
], base), /expected one app graph revision/);

const expectedFailures = [];
const injectedFailureTokens = [];
const routeScope = { captureStartRequestId: 12, expectedFrameId: 3, expectedDocumentGeneration: 5, expectedRunId: 7, expectedRuntimeRunId: null };
const handler = createPreviewModuleFailureHandler(matcher, expectedFailures, injectedFailureTokens, () => routeScope);
const calls = [];
async function mockRoute(url) {
  return handler.handle({
    request: () => ({ url: () => url }),
    continue: async () => { calls.push({ url, status: 200 }); },
    fulfill: async ({ status, headers }) => { calls.push({ url, status, headers }); },
  });
}

await mockRoute(`${base}vendor/model-viewer.min.js?blr_app=${revision}&blr_app=${revision}`);
await mockRoute(moduleUrl);
await mockRoute(moduleUrl);
assert.equal(handler.matchedRequestCount, 2, 'only exact graph-versioned routes count as injection attempts');
assert.deepEqual(calls, [
  { url: `${base}vendor/model-viewer.min.js?blr_app=${revision}&blr_app=${revision}`, status: 200 },
  { url: moduleUrl, status: 503, headers: { 'x-blr-acceptance-failure-token': injectedFailureTokens[0].token } },
  { url: moduleUrl, status: 200 },
]);
assert.deepEqual(expectedFailures.map(({ url, status }) => ({ url, status })), [{ url: moduleUrl, status: 503 }]);
assert.equal(injectedFailureTokens.length, 1);
assert.equal(injectedFailureTokens[0].kind, 'preview-module-http-503');
assert.equal(injectedFailureTokens[0].consumed, false, 'route setup does not claim a page Request before the response event');
assert.deepEqual(Object.fromEntries(Object.keys(routeScope).map(key => [key, injectedFailureTokens[0][key]])), routeScope,
  'injected failure route captures the expected app run, frame, and document');
const responseRecords = calls.map(({ url, status }) => ({ url, status }));
assert.equal(selectPreviewModuleResponses(responseRecords, matcher, 503).length, 1, 'classifier must find exactly the injected versioned 503');
assert.equal(selectPreviewModuleResponses(responseRecords, matcher, 200).length, 1, 'classifier must find exactly one recovery response');
const phase = { runId: 7, frameId: 3, documentGeneration: 5 };
const scopedRequests = [
  { requestId: 1, ...phase },
  { requestId: 2, runId: 7, frameId: 3, documentGeneration: 6 },
  { requestId: 3, runId: 8, frameId: 3, documentGeneration: 5 },
];
const scopedResponses = [1, 2, 3].map(requestId => ({ requestId, url: moduleUrl, status: 200 }));
assert.deepEqual(selectPreviewModuleResponsesForPhase(scopedResponses, scopedRequests, matcher, 200, phase), [scopedResponses[0]],
  'recovery count must include only the exact successful run, frame, and document phase');
assert.equal(selectPreviewModuleResponses([{ url: `${base}vendor/model-viewer.min.js`, status: 503 }], matcher, 503).length, 0, 'classifier must reject an unversioned response');
const consoleError = 'Failed to load resource: the server responded with a status of 503 (Service Unavailable)';
assert.equal(selectPreviewModuleConsoleErrors([
  { type: 'error', text: consoleError, location: { url: moduleUrl } },
  { type: 'error', text: consoleError, location: { url: `${base}vendor/model-viewer.min.js` } },
  { type: 'error', text: 'different error', location: { url: moduleUrl } },
], matcher).length, 1, 'console classifier must accept only the exact versioned 503');
process.stdout.write('browser preview module URL contract: PASS\n');
