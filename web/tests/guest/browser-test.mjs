import assert from "node:assert/strict";
import fs from "node:fs/promises";
import http from "node:http";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import {
  assertLineLimitFixtureFailure,
  assertOutputLimitFixtureFailure,
  assertPanicFixtureFailure,
} from "./failure-oracle.mjs";

const testDir = path.dirname(fileURLToPath(import.meta.url));
const webDir = path.resolve(testDir, "../..");
const playwrightSpecifier = process.argv[2] || process.env.PLAYWRIGHT_MODULE || "playwright";
const { chromium } = await import(playwrightSpecifier.startsWith(".") || path.isAbsolute(playwrightSpecifier)
  ? pathToFileURL(path.resolve(playwrightSpecifier)).href
  : playwrightSpecifier);
const mime = { ".html": "text/html; charset=utf-8", ".js": "text/javascript; charset=utf-8", ".wasm": "application/wasm" };
const server = http.createServer(async (request, response) => {
  try {
    const url = new URL(request.url, "http://127.0.0.1");
    if (url.pathname === "/favicon.ico") {
      response.writeHead(204).end();
      return;
    }
    const compilerRequest = url.pathname.startsWith("/compiler/");
    const testRequest = url.pathname.startsWith("/tests/guest/");
    if (!compilerRequest && !testRequest) throw new Error("outside compiler test roots");
    const root = path.resolve(webDir, compilerRequest ? "site/compiler" : "tests/guest");
    const prefix = compilerRequest ? "/compiler/" : "/tests/guest/";
    const file = path.resolve(root, decodeURIComponent(url.pathname.slice(prefix.length)));
    if (!file.startsWith(root + path.sep)) throw new Error("path traversal");
    const body = await fs.readFile(file);
    response.writeHead(200, { "content-type": mime[path.extname(file)] || "application/octet-stream", "cache-control": "no-store" });
    response.end(body);
  } catch {
    response.writeHead(404);
    response.end();
  }
});
await new Promise((resolve, reject) => server.listen(0, "127.0.0.1", error => error ? reject(error) : resolve()));
const address = server.address();
const browser = await chromium.launch({
  ...(process.env.CHROME_EXECUTABLE ? { executablePath: process.env.CHROME_EXECUTABLE } : {}),
  headless: true,
  args: ["--no-sandbox", "--disable-dev-shm-usage"],
});
try {
  const page = await browser.newPage();
  const pageErrors = [];
  const consoleErrors = [];
  const workerEvents = [];
  const failedRequests = [];
  page.on("pageerror", error => pageErrors.push(error.message));
  page.on("console", message => { if (message.type() === "error") consoleErrors.push(message.text()); });
  page.on("worker", worker => {
    workerEvents.push({ type: "created", url: worker.url() });
    worker.on("console", message => { if (message.type() === "error") consoleErrors.push(`worker: ${message.text()}`); });
  });
  page.on("requestfailed", request => failedRequests.push({ url: request.url(), failure: request.failure()?.errorText }));
  await page.addInitScript(() => {
    window.__workerTerminationCalls = [];
    window.__workerCreationCalls = [];
    const NativeWorker = window.Worker;
    window.Worker = new Proxy(NativeWorker, {
      construct(target, args, newTarget) {
        const worker = Reflect.construct(target, args, newTarget);
        window.__workerCreationCalls.push(String(args[0]));
        const terminate = worker.terminate.bind(worker);
        let terminationRecorded = false;
        worker.terminate = (...terminateArgs) => {
          if (!terminationRecorded) {
            terminationRecorded = true;
            window.__workerTerminationCalls.push(String(args[0]));
          }
          return terminate(...terminateArgs);
        };
        return worker;
      },
    });
  });
  await page.goto(`http://127.0.0.1:${address.port}/tests/guest/browser-test.html`);
  await page.waitForFunction(() => window.__guestTestResult || window.__guestTestFailure, null, { timeout: 15000 });
  const result = await page.evaluate(() => ({ result: window.__guestTestResult, failure: window.__guestTestFailure }));
  assert.equal(result.failure, undefined, JSON.stringify({ failure: result.failure, pageErrors, consoleErrors, workerEvents, failedRequests }));
  const cases = result.result;
  const workerLifecycle = await page.evaluate(() => ({
    created: window.__workerCreationCalls,
    terminated: window.__workerTerminationCalls,
  }));
  const workerTerminationCalls = workerLifecycle.terminated;
  assert.equal(workerTerminationCalls.length, workerLifecycle.created.length, "every constructed browser Worker must receive a real terminate() call");
  assert.match(cases.stdout.stdout, /BLR_WASI_STDOUT=ok/);
  assert.match(cases.stdout.stderr, /BLR_WASI_STDERR=ok/);
  assert.ok(cases.outputEvents.some(event => event.stream === "stdout" && event.text.includes("BLR_WASI_STDOUT=ok")));
  assert.ok(cases.outputEvents.some(event => event.stream === "stderr" && event.text.includes("BLR_WASI_STDERR=ok")));
  assert.equal(cases.stdout.exitCode, 0);
  assert.equal(cases.procExit.exitCode, 7);
  assertPanicFixtureFailure(cases.panic);
  assert.equal(cases.abort.name, "AbortError");
  assert.equal(cases.abort.boundary.workerTerminated, true);
  assert.equal(cases.startupInclusiveTimeout.name, "TimeoutError");
  assert.equal(cases.startupInclusiveTimeout.boundary.termination, "timeout");
  assert.match(cases.retry.stdout, /BLR_WASI_STDOUT=ok/);
  assertOutputLimitFixtureFailure(cases.outputLimit);
  assertLineLimitFixtureFailure(cases.lineLimit);
  for (const key of ["host-import", "filesystem-import", "unbounded-memory", "over-cap-memory", "shared-memory", "memory64"]) {
    assert.match(cases[key], /^guest rejected:/, `${key} must be rejected before guest code runs`);
  }
  assert.deepEqual(pageErrors, []);
  assert.deepEqual(consoleErrors, []);
  process.stdout.write(`${JSON.stringify({ passed: true, cases, workerLifecycle, workerEvents, pageErrors, consoleErrors }, null, 2)}\n`);
} finally {
  await browser.close();
  await new Promise(resolve => server.close(resolve));
}
