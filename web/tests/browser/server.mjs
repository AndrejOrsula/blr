import http from 'node:http';
import { createWriteStream } from 'node:fs';
import { readFile, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { createHash } from 'node:crypto';
import { resolveArtifactFile } from './artifact-path.mjs';
import { assertServedArtifactBytes, loadArtifactInventory } from './artifact-inventory.mjs';

const root = process.env.ARTIFACT_ROOT || '/artifact';
const logPath = process.env.SERVER_REQUEST_LOG || '/evidence/server-requests.jsonl';
const port = Number(process.env.ARTIFACT_SERVER_PORT || 4173);
const expectedManifestSha256 = process.env.ARTIFACT_MANIFEST_SHA256;
if (!/^[a-f0-9]{64}$/.test(expectedManifestSha256 || '')) throw new Error('runner artifact manifest digest is missing or malformed');
const inventory = await loadArtifactInventory(root, { verifyFiles: false, expectedManifestSha256 });
await writeFile(logPath, '');
const log = createWriteStream(logPath, { flags: 'a' });
const mime = new Map([
  ['.css', 'text/css; charset=utf-8'], ['.html', 'text/html; charset=utf-8'],
  ['.js', 'text/javascript; charset=utf-8'], ['.mjs', 'text/javascript; charset=utf-8'],
  ['.json', 'application/json; charset=utf-8'], ['.wasm', 'application/wasm'],
]);

function logResponse(request, response, record) {
  let completed = false;
  response.once('finish', () => {
    completed = true;
    log.write(`${JSON.stringify({ ...record, complete: true })}\n`);
  });
  response.once('close', () => {
    if (!completed) log.write(`${JSON.stringify({ ...record, complete: false })}\n`);
  });
}

const server = http.createServer(async (request, response) => {
  try {
    const url = new URL(request.url || '/', 'http://127.0.0.1:4173');
    if (!url.pathname.startsWith('/blr/')) return response.writeHead(404).end('not found');
    let relative;
    try { relative = decodeURIComponent(url.pathname.slice('/blr/'.length)) || 'index.html'; }
    catch {
      const record = { method: request.method, url: `${url.pathname}${url.search}`, referer: request.headers.referer || null, status: 404, bytes: 0, sha256: null, inventorySha256: null, inventoryMatch: false };
      logResponse(request, response, record);
      return response.writeHead(404).end('not found');
    }
    const expected = inventory.byPath[relative];
    if (!expected) {
      const record = { method: request.method, url: `${url.pathname}${url.search}`, referer: request.headers.referer || null, path: relative, status: 404, bytes: 0, sha256: null, inventorySha256: null, inventoryMatch: false };
      logResponse(request, response, record);
      return response.writeHead(404).end('not found');
    }
    const file = await resolveArtifactFile(root, relative);
    if (!file) {
      const record = { method: request.method, url: `${url.pathname}${url.search}`, referer: request.headers.referer || null, path: relative, status: 404, bytes: 0, sha256: null, inventorySha256: expected.sha256, inventoryMatch: false };
      logResponse(request, response, record);
      return response.writeHead(404).end('not found');
    }
    const body = await readFile(file);
    let actual;
    try { actual = assertServedArtifactBytes(inventory, relative, body); }
    catch {
      const record = {
        method: request.method, url: `${url.pathname}${url.search}`, referer: request.headers.referer || null,
        path: relative, status: 500, bytes: body.byteLength,
        sha256: createHash('sha256').update(body).digest('hex'), inventorySha256: expected.sha256, inventoryMatch: false,
      };
      logResponse(request, response, record);
      return response.writeHead(500).end('artifact integrity failure');
    }
    const record = {
      method: request.method, url: `${url.pathname}${url.search}`, referer: request.headers.referer || null,
      path: relative, status: 200, bytes: actual.size, sha256: actual.sha256,
      inventorySha256: expected.sha256, inventoryMatch: true,
    };
    logResponse(request, response, record);
    response.writeHead(200, {
      'Content-Type': mime.get(path.extname(file)) || 'application/octet-stream',
      'Content-Length': body.byteLength, 'Cache-Control': 'no-store', 'X-Content-Type-Options': 'nosniff',
    });
    response.end(body);
  } catch {
    const url = new URL(request.url || '/', 'http://127.0.0.1:4173');
    logResponse(request, response, { method: request.method, url: `${url.pathname}${url.search}`, referer: request.headers.referer || null, status: 500, bytes: 0, sha256: null, inventorySha256: null, inventoryMatch: false });
    response.writeHead(404).end('not found');
  }
});
server.listen(port, '127.0.0.1');
process.on('SIGTERM', () => server.close(() => log.end(() => process.exit(0))));
