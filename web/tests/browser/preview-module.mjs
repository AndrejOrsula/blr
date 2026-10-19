import { randomUUID } from 'node:crypto';

const GRAPH_REVISION = /^[a-f0-9]{64}$/;

function parseVersionedUrl(value) {
  try { return new URL(value); }
  catch { return null; }
}

export function appGraphRevisionFromResponses(responses, base) {
  const baseUrl = parseVersionedUrl(base);
  if (!baseUrl) throw new Error('invalid browser acceptance base URL');
  const appPath = new URL('app.js', baseUrl).pathname;
  const revisions = new Set();
  for (const response of responses) {
    const url = parseVersionedUrl(response.url);
    if (response.status !== 200 || !url || url.origin !== baseUrl.origin || url.pathname !== appPath) continue;
    const values = url.searchParams.getAll('blr_app');
    if (values.length !== 1 || [...url.searchParams.keys()].length !== 1 || !GRAPH_REVISION.test(values[0])) {
      throw new Error(`app graph response has an invalid revision URL: ${response.url}`);
    }
    revisions.add(values[0]);
  }
  if (revisions.size !== 1) throw new Error(`expected one app graph revision, observed ${revisions.size}`);
  return revisions.values().next().value;
}

export function createPreviewModuleUrlMatcher(base, revision) {
  const baseUrl = parseVersionedUrl(base);
  if (!baseUrl) throw new Error('invalid browser acceptance base URL');
  if (!GRAPH_REVISION.test(revision || '')) throw new Error('invalid app graph revision');
  const modulePath = new URL('vendor/model-viewer.min.js', baseUrl).pathname;
  return (value) => {
    const url = parseVersionedUrl(value);
    if (!url || url.origin !== baseUrl.origin || url.pathname !== modulePath) return false;
    const revisions = url.searchParams.getAll('blr_app');
    return revisions.length === 1 && [...url.searchParams.keys()].length === 1 && revisions[0] === revision;
  };
}

export function createPreviewModuleFailureHandler(matches, expectedFailures, injectedFailureTokens = [], getInjectionScope = () => ({})) {
  let matchedRequestCount = 0;
  return {
    get matchedRequestCount() { return matchedRequestCount; },
    async handle(route) {
      const url = route.request().url();
      if (!matches(url)) return route.continue();
      matchedRequestCount += 1;
      if (matchedRequestCount === 1) {
        const injection = { kind: 'preview-module-http-503', url, status: 503, token: randomUUID(), consumed: false, ...getInjectionScope() };
        injectedFailureTokens.push(injection);
        expectedFailures.push({ ...injection, consoleMessage: 'Chromium emits one expected failed-resource console error for the injected 503.' });
        return route.fulfill({ status: 503, contentType: 'text/plain', headers: { 'x-blr-acceptance-failure-token': injection.token }, body: 'acceptance injected preview module failure' });
      }
      return route.continue();
    },
  };
}

export function selectPreviewModuleResponses(responses, matches, status) {
  return responses.filter((response) => response.status === status && matches(response.url));
}

export function selectPreviewModuleResponsesForPhase(responses, requests, matches, status, phase) {
  const requestById = new Map(requests.map((request) => [request.requestId, request]));
  return responses.filter((response) => {
    if (response.status !== status || !matches(response.url)) return false;
    const request = requestById.get(response.requestId);
    return request?.runId === phase.runId
      && request.frameId === phase.frameId
      && request.documentGeneration === phase.documentGeneration;
  });
}

export function selectPreviewModuleConsoleErrors(consoleEntries, matches) {
  return consoleEntries.filter((entry) => entry.type === 'error'
    && /Failed to load resource: the server responded with a status of 503 \(Service Unavailable\)/.test(entry.text)
    && matches(entry.location?.url));
}
