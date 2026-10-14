import fs from "node:fs/promises";
import { createReadStream } from "node:fs";
import { execFileSync } from "node:child_process";
import http from "node:http";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const options = new Map();
for (let index = 2; index < process.argv.length; index++) {
  const option = process.argv[index];
  if (!option.startsWith("--") || !process.argv[index + 1]) throw new Error(`invalid argument: ${option}`);
  options.set(option.slice(2), process.argv[++index]);
}
const assetsDir = options.get("assets-dir");
if (!assetsDir) throw new Error("usage: node direct-host-browser-smoke.mjs --assets-dir DIR [--playwright-module PATH]");
const here = path.dirname(fileURLToPath(import.meta.url));
const webDir = path.resolve(here, "../..");
const compilerDir = path.join(webDir, "site/compiler");
const playwrightSpecifier = options.get("playwright-module") || process.env.PLAYWRIGHT_MODULE || "playwright";
const { chromium } = await import(playwrightSpecifier.startsWith(".") || path.isAbsolute(playwrightSpecifier)
  ? pathToFileURL(path.resolve(playwrightSpecifier)).href
  : playwrightSpecifier);
const tool = path.join(assetsDir, "rustc_opt.wasm.gz");
const fixtures = new Map();
for (const name of ["boundary-guards", "stdout-cap"]) {
  const wat = await fs.readFile(path.join(here, `${name}.wat`));
  fixtures.set(`/${name}.wasm`, execFileSync("wasm-tools", ["parse", "-"], { input: wat, maxBuffer: 1024 * 1024 }));
}
const allowed = new Map([
  ["/compiler/direct-host/index.js", path.join(compilerDir, "direct-host/index.js")],
  ["/compiler/direct-host/worker.js", path.join(compilerDir, "direct-host/worker.js")],
  ["/compiler/browser-wasi-shim/dist/index.js", path.join(compilerDir, "browser-wasi-shim/dist/index.js")],
  ...["wasi.js", "wasi_defs.js", "fs_mem.js", "fs_opfs.js", "strace.js", "fd.js", "debug.js"].map((name) => [
    `/compiler/browser-wasi-shim/dist/${name}`,
    path.join(compilerDir, `browser-wasi-shim/dist/${name}`),
  ]),
  ["/rustc_opt.wasm.gz", tool],
  ["/wasm32-wasip1.tar.gz", path.join(assetsDir, "wasm32-wasip1.tar.gz")],
]);
const page = `<!doctype html><meta charset="utf-8"><script type="module">
import { runWasiTool } from "/compiler/direct-host/index.js";
import { OpenFile } from "/compiler/browser-wasi-shim/dist/index.js";
const NativeWorker = globalThis.Worker;
window.__workerStats = { created: 0, terminated: 0 };
window.Worker = class extends NativeWorker {
  constructor(...args) { super(...args); this.__hostTerminated = false; window.__workerStats.created++; }
  terminate() { if (!this.__hostTerminated) { this.__hostTerminated = true; window.__workerStats.terminated++; } return super.terminate(); }
};
const NativeTextDecoder = globalThis.TextDecoder;
window.__largeDecodeCount = 0;
window.TextDecoder = class extends NativeTextDecoder {
  decode(input, ...args) {
    if (ArrayBuffer.isView(input) && input.byteLength > 2 * 1024 * 1024) window.__largeDecodeCount++;
    return super.decode(input, ...args);
  }
};
const report = { stage: "module-ready", outputs: [], result: null, error: null };
window.__hostSmoke = report;
try {
  if (!crossOriginIsolated || typeof SharedArrayBuffer !== "function") throw new Error("cross-origin isolation missing");
  report.stage = "download-rustc";
  const response = await fetch("/rustc_opt.wasm.gz");
  if (!response.ok) throw new Error("rustc module fetch returned " + response.status);
  const compressed = await response.arrayBuffer();
  const moduleBytes = new Uint8Array(await new Response(new Blob([compressed]).stream().pipeThrough(new DecompressionStream("gzip"))).arrayBuffer());
  report.moduleBytes = moduleBytes.byteLength;
  report.stage = "run-rustc-version";
  report.version = await runWasiTool({
    moduleBytes,
    args: ["rustc", "--version"],
    files: { "tmp/.keep": new Uint8Array(), "target/.keep": new Uint8Array() },
    timeoutMs: 180000,
    onOutput: (chunk) => { report.outputs.push(chunk); },
  });
  report.stage = "download-sysroot";
  const sysrootResponse = await fetch("/wasm32-wasip1.tar.gz");
  if (!sysrootResponse.ok) throw new Error("sysroot fetch returned " + sysrootResponse.status);
  const tarBytes = new Uint8Array(await new Response(new Blob([await sysrootResponse.arrayBuffer()]).stream().pipeThrough(new DecompressionStream("gzip"))).arrayBuffer());
  const decoder = new TextDecoder();
  const field = (start, length) => decoder.decode(tarBytes.subarray(start, start + length)).replace(/\\0.*$/s, "");
  const files = {
    "tmp/.keep": new Uint8Array(),
    "target/.keep": new Uint8Array(),
    "src/main.rs": new TextEncoder().encode('fn main() { println!("DIRECT_WASI_COMPILE_OK"); }'),
  };
  const sysrootPrefix = "sysroot/lib/rustlib/wasm32-wasip1/lib/";
  for (let offset = 0; offset + 512 <= tarBytes.byteLength;) {
    const header = tarBytes.subarray(offset, offset + 512);
    if (header.every((byte) => byte === 0)) break;
    const name = field(offset, 100);
    const parent = field(offset + 345, 155);
    const entry = parent ? parent + "/" + name : name;
    const size = Number.parseInt(field(offset + 124, 12).trim(), 8);
    const type = header[156];
    if (!Number.isSafeInteger(size) || size < 0 || offset + 512 + size > tarBytes.byteLength) throw new Error("invalid sysroot tar entry " + entry);
    if (type === 0 || type === 48) files[sysrootPrefix + entry] = tarBytes.slice(offset + 512, offset + 512 + size);
    else if (!(type === 53 && size === 0)) throw new Error("unexpected sysroot entry type " + type + " at " + entry);
    offset += 512 + Math.ceil(size / 512) * 512;
  }
  report.sysrootFiles = Object.keys(files).filter((name) => name.startsWith(sysrootPrefix)).length;
  report.stage = "compile-rust-file";
  report.result = await runWasiTool({
    moduleBytes,
    args: ["rustc", "src/main.rs", "--sysroot", "sysroot", "--target", "wasm32-wasip1", "--emit=obj", "-o", "target/main.o"],
    files,
    timeoutMs: 180000,
    onOutput: (chunk) => { report.outputs.push(chunk); },
    onTrace: (call) => { report.trace = [...(report.trace || []).slice(-79), call]; },
  });
  report.stage = "cancel-during-startup";
  const controller = new AbortController();
  const abortRun = runWasiTool({ moduleBytes, args: ["rustc", "--version"], files: {}, signal: controller.signal, timeoutMs: 180000 });
  await new Promise((resolve) => setTimeout(resolve, 0));
  controller.abort();
  try {
    await abortRun;
    throw new Error("aborted compiler run unexpectedly completed");
  } catch (error) {
    if (error?.name !== "AbortError") throw error;
    report.startupCancellationName = error.name;
  }
  report.stage = "capture-rustc-diagnostic";
  const diagnosticOutput = [];
  let diagnosticFailure = "";
  try {
    await runWasiTool({
      moduleBytes,
      args: ["rustc", "src/main.rs", "--sysroot", "sysroot", "--target", "wasm32-wasip1", "--emit=obj", "-o", "target/invalid.o"],
      files: { ...files, "src/main.rs": new TextEncoder().encode("fn main( {") },
      timeoutMs: 180000,
      onOutput: (chunk) => diagnosticOutput.push(chunk),
    });
  } catch (error) {
    diagnosticFailure = error instanceof Error ? error.message : String(error);
  }
  report.diagnostic = { failure: diagnosticFailure, output: diagnosticOutput };
  if (!diagnosticOutput.some((chunk) => chunk.text.includes("error:"))) throw new Error("rustc diagnostic was not captured");
  report.stage = "check-filesystem-guards";
  const guardTrace = [];
  const existingSysroot = new Uint8Array([83, 89, 83]);
  const guardResponse = await fetch("/boundary-guards.wasm");
  const originalSetSize = OpenFile.prototype.fd_filestat_set_size;
  window.__sizeMutationCalls = 0;
  OpenFile.prototype.fd_filestat_set_size = function () { window.__sizeMutationCalls++; return 0; };
  let guard;
  try {
    guard = await runWasiTool({
      moduleBytes: new Uint8Array(await guardResponse.arrayBuffer()),
      args: ["boundary-guards"],
      files: { "sysroot/existing.rlib": existingSysroot, "target/.keep": new Uint8Array() },
      onTrace: (call) => guardTrace.push(call),
    });
  } finally {
    OpenFile.prototype.fd_filestat_set_size = originalSetSize;
  }
  const pathResults = guardTrace.filter((call) => call.name === "path_open").map((call) => call.result);
  const growthResult = guardTrace.find((call) => call.name === "fd_filestat_set_size")?.result;
  const existingAfter = guard.files["/sysroot/existing.rlib"];
  report.filesystemGuards = {
    exitCode: guard.exitCode,
    existingSysrootBytes: existingAfter ? Array.from(existingAfter) : null,
    newSysrootCreated: Object.hasOwn(guard.files, "/sysroot/new.rlib"),
    targetOutBytes: guard.files["/target/out"]?.byteLength ?? null,
    pathOpenResults: pathResults,
    oversizeSetSizeErrno: growthResult,
    hostPathLengthErrno: pathResults.at(-1),
    sizeShimCalls: window.__sizeMutationCalls,
  };
  if (guard.exitCode !== 0 || existingAfter?.length !== 3 || existingAfter[0] !== 83 || existingAfter[1] !== 89 || existingAfter[2] !== 83 || report.filesystemGuards.newSysrootCreated || report.filesystemGuards.targetOutBytes !== 0 || !pathResults.includes(63) || !pathResults.includes(69) || growthResult !== 22 || report.filesystemGuards.hostPathLengthErrno !== 21 || window.__sizeMutationCalls !== 0) throw new Error("filesystem guard fixture failed its assertions");
  if (window.__workerStats.created !== window.__workerStats.terminated) throw new Error("filesystem guard workers were not terminated");
  report.stage = "check-stdout-cap";
  const outputTrace = [];
  const largeDecodeStart = window.__largeDecodeCount;
  const nativeSlice = Uint8Array.prototype.slice;
  window.__largeSliceCount = 0;
  Uint8Array.prototype.slice = function (start, end) {
    const from = start === undefined ? 0 : start < 0 ? Math.max(this.length + start, 0) : Math.min(start, this.length);
    const to = end === undefined ? this.length : end < 0 ? Math.max(this.length + end, 0) : Math.min(end, this.length);
    if (to - from > 2 * 1024 * 1024) window.__largeSliceCount++;
    return nativeSlice.call(this, start, end);
  };
  const outputResponse = await fetch("/stdout-cap.wasm");
  let outputGuard;
  try {
    outputGuard = await runWasiTool({
      moduleBytes: new Uint8Array(await outputResponse.arrayBuffer()),
      args: ["stdout-cap"],
      files: {},
      onTrace: (call) => outputTrace.push(call),
    });
  } finally {
    Uint8Array.prototype.slice = nativeSlice;
  }
  const writeResult = outputTrace.find((call) => call.name === "fd_write")?.result;
  report.stdoutGuard = {
    exitCode: outputGuard.exitCode,
    stdoutBytes: new TextEncoder().encode(outputGuard.stdout).byteLength,
    fdWriteErrno: writeResult,
    largeDecoderCalls: window.__largeDecodeCount - largeDecodeStart,
    largeByteSlices: window.__largeSliceCount,
  };
  if (outputGuard.exitCode !== 0 || outputGuard.stdout !== "" || writeResult !== 22 || report.stdoutGuard.largeDecoderCalls !== 0 || report.stdoutGuard.largeByteSlices !== 0) throw new Error("stdout cap fixture failed its assertions");
  if (window.__workerStats.created !== window.__workerStats.terminated) throw new Error("stdout fixture workers were not terminated");
  report.workerStats = { ...window.__workerStats };
  report.stage = "complete";
} catch (error) {
  report.error = error instanceof Error ? error.stack || error.message : String(error);
  report.stage = "failed";
}
</script>`;
const requests = [];
const server = http.createServer(async (request, response) => {
  const url = new URL(request.url || "/", "http://127.0.0.1");
  requests.push({ method: request.method, path: url.pathname });
  console.log(`request ${url.pathname}`);
  response.setHeader("Cross-Origin-Opener-Policy", "same-origin");
  response.setHeader("Cross-Origin-Embedder-Policy", "require-corp");
  response.setHeader("Cross-Origin-Resource-Policy", "same-origin");
  response.setHeader("X-Content-Type-Options", "nosniff");
  if (url.pathname === "/") {
    response.writeHead(200, { "Content-Type": "text/html; charset=utf-8" }).end(page);
    return;
  }
  const fixture = fixtures.get(url.pathname);
  if (fixture) {
    response.writeHead(200, { "Content-Type": "application/wasm", "Content-Length": fixture.byteLength, "Cache-Control": "no-store" }).end(fixture);
    return;
  }
  const filename = allowed.get(url.pathname);
  if (!filename) {
    response.writeHead(404).end("not found");
    return;
  }
  try {
    const stat = await fs.stat(filename);
    response.writeHead(200, {
      "Content-Type": url.pathname.endsWith(".gz") ? "application/gzip" : "text/javascript; charset=utf-8",
      "Content-Length": stat.size,
      "Cache-Control": "no-store",
    });
    createReadStream(filename).pipe(response);
  } catch {
    response.writeHead(404).end("not found");
  }
});

await new Promise((resolve, reject) => server.listen(0, "127.0.0.1", (error) => error ? reject(error) : resolve()));
const address = server.address();
const origin = `http://127.0.0.1:${address.port}`;
const browser = await chromium.launch({
  ...(process.env.CHROME_EXECUTABLE ? { executablePath: process.env.CHROME_EXECUTABLE } : {}),
  headless: true,
  args: ["--no-sandbox", "--disable-setuid-sandbox", "--disable-dev-shm-usage", "--disable-background-networking"],
});
try {
  const context = await browser.newContext();
  const page = await context.newPage();
  const external = [];
  const errors = [];
  await page.route("**/*", async (route) => {
    const target = new URL(route.request().url());
    if (target.origin !== origin) {
      external.push(target.href);
      await route.abort();
    } else await route.continue();
  });
  page.on("pageerror", (error) => { errors.push(error.stack || error.message); console.log(`pageerror ${error.message}`); });
  page.on("console", (message) => { if (message.type() === "error") { errors.push(message.text()); console.log(`console-error ${message.text()}`); } });
  const nav = await page.goto(origin, { waitUntil: "load", timeout: 30000 });
  const progress = setInterval(async () => {
    try { console.log(`browser-stage ${JSON.stringify(await page.evaluate(() => window.__hostSmoke))}`); } catch { /* page may have closed */ }
  }, 10000);
  try { await page.waitForFunction(() => window.__hostSmoke?.stage === "complete" || window.__hostSmoke?.stage === "failed", null, { timeout: 300000 }); }
  finally { clearInterval(progress); }
  const result = await page.evaluate(() => window.__hostSmoke);
  const report = {
    status: nav.status(), origin,
    crossOriginIsolated: await page.evaluate(() => crossOriginIsolated),
    result: {
      ...result,
      version: result.version && { exitCode: result.version.exitCode, stdout: result.version.stdout, stderr: result.version.stderr },
      result: result.result && { exitCode: result.result.exitCode, stdout: result.result.stdout, stderr: result.result.stderr, files: Object.fromEntries(Object.entries(result.result.files).map(([name, bytes]) => [name, bytes.byteLength])) },
    },
    requests, externalRequests: external, browserErrors: errors,
  };
  const json = JSON.stringify(report, (_, value) => typeof value === "bigint" ? value.toString() : value, 2);
  console.log(json);
  if (result.stage !== "complete" || result.startupCancellationName !== "AbortError" || !result.diagnostic?.output?.some((chunk) => chunk.text.includes("error:")) || result.version?.exitCode !== 0 || !result.version?.stdout.includes("rustc ") || result.result?.exitCode !== 0 || !(result.result?.files["/target/main.o"]?.byteLength > 0) || result.stdoutGuard?.fdWriteErrno !== 22 || result.filesystemGuards?.oversizeSetSizeErrno !== 22 || await page.evaluate(() => window.__workerStats.created !== window.__workerStats.terminated) || external.length || errors.length) process.exitCode = 1;
  await context.close();
} finally {
  await browser.close();
  await new Promise((resolve, reject) => server.close((error) => error ? reject(error) : resolve()));
}
