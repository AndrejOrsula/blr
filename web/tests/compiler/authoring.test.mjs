import assert from "node:assert/strict";
import fs from "node:fs/promises";
import http from "node:http";
import path from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";

const webRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const siteRoot = path.join(webRoot, "site");
const guestRoot = path.join(webRoot, "guest");
const cacheRoot = process.env.BLR_WASI_COMPILER_CACHE;
const rustcPath = cacheRoot && path.join(cacheRoot, "assets/rustc_opt.wasm.br");
const sysrootPath = cacheRoot && path.join(cacheRoot, "assets/wasm32-wasip1.tar.br");
const decoderPath = cacheRoot && path.join(cacheRoot, "brotli-dec-wasm/pkg/brotli_dec_wasm_bg.wasm");
const playwrightSpecifier = process.env.PLAYWRIGHT_MODULE || "playwright";

const pinnedCompilerAvailable = Boolean(cacheRoot && await Promise.all([rustcPath, sysrootPath, decoderPath].map(async (filename) => {
  try { await fs.access(filename); return true; } catch { return false; }
})).then((available) => available.every(Boolean)));

test("pinned browser rustc compiles blr-authored sources and preserves user diagnostics", {
  skip: !pinnedCompilerAvailable && "set BLR_WASI_COMPILER_CACHE to the acquired pinned compiler assets",
}, async () => {
  const { chromium } = await import(playwrightSpecifier.startsWith(".") || path.isAbsolute(playwrightSpecifier)
    ? pathToFileURL(path.resolve(playwrightSpecifier)).href
    : playwrightSpecifier);
  let authoringHtml;
  const server = http.createServer(async (request, response) => {
    const pathname = new URL(request.url || "/", "http://localhost").pathname;
    response.setHeader("Cross-Origin-Opener-Policy", "same-origin");
    response.setHeader("Cross-Origin-Embedder-Policy", "require-corp");
    response.setHeader("Cross-Origin-Resource-Policy", "same-origin");
    response.setHeader("X-Content-Type-Options", "nosniff");
    if (pathname === "/__authoring_test__" && authoringHtml) {
      response.writeHead(200, { "Content-Type": "text/html; charset=utf-8" }).end(authoringHtml);
      return;
    }
    let filename;
    if (pathname === "/examples.json") filename = path.join(guestRoot, "examples.json");
    else if (pathname === "/blr_demo.rs") filename = path.join(guestRoot, "blr_demo.rs");
    else if (pathname === "/libblr.rlib") filename = path.join(guestRoot, "libblr.rlib");
    else if (pathname === "/compiler/assets/rustc_opt.wasm.br") filename = rustcPath;
    else if (pathname === "/compiler/assets/wasm32-wasip1.tar.br") filename = sysrootPath;
    else if (pathname === "/compiler/brotli-dec-wasm/pkg/brotli_dec_wasm_bg.wasm") filename = decoderPath;
    else {
      const relative = pathname === "/" ? "index.html" : pathname.slice(1);
      filename = path.resolve(siteRoot, relative);
      if (filename !== siteRoot && !filename.startsWith(`${siteRoot}${path.sep}`)) filename = undefined;
    }
    if (!filename) {
      response.writeHead(404).end("not found");
      return;
    }
    try {
      const bytes = await fs.readFile(filename);
      const type = filename.endsWith(".html") ? "text/html; charset=utf-8"
        : filename.endsWith(".js") || filename.endsWith(".mjs") ? "text/javascript; charset=utf-8"
          : filename.endsWith(".json") ? "application/json"
            : filename.endsWith(".wasm") ? "application/wasm"
              : "application/octet-stream";
      response.writeHead(200, { "Content-Type": type, "Content-Length": bytes.byteLength, "Cache-Control": "no-store" }).end(bytes);
    } catch {
      response.writeHead(404).end("not found");
    }
  });
  await new Promise((resolve, reject) => server.listen(0, "127.0.0.1", (error) => error ? reject(error) : resolve()));
  const origin = `http://127.0.0.1:${server.address().port}`;
  let browser;
  try {
    browser = await chromium.launch({
      ...(process.env.CHROME_EXECUTABLE ? { executablePath: process.env.CHROME_EXECUTABLE } : {}),
      headless: true,
      args: ["--no-sandbox", "--disable-setuid-sandbox", "--disable-dev-shm-usage", "--disable-background-networking"],
    });
    const page = await browser.newPage();
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.stack || error.message));
    page.on("console", (message) => { if (message.type() === "error") errors.push(message.text()); });
    await page.route("**/*", async (route) => new URL(route.request().url()).origin === origin
      ? route.continue()
      : route.abort());
    authoringHtml = `<!doctype html><meta charset="utf-8"><script type="module">
      import { compileRust, loadExampleInputs } from "/compiler.js";
      const NativeWorker = globalThis.Worker;
      window.compilerWorkers = { created: 0, starts: 0, threads: 0 };
      globalThis.Worker = class extends NativeWorker {
        constructor(url, options) {
          super(url, options);
          this.__compilerWorker = options?.name === "blr-rust-compiler";
          if (this.__compilerWorker) window.compilerWorkers.created++;
        }
        postMessage(message, options) {
          if (this.__compilerWorker && message?.type === "start") window.compilerWorkers.starts++;
          if (this.__compilerWorker && message?.type === "thread") window.compilerWorkers.threads++;
          return options === undefined ? super.postMessage(message) : super.postMessage(message, options);
        }
      };
      window.authoringResult = { stage: "loading" };
      try {
        const onProgress = (progress) => { window.authoringResult = { ...window.authoringResult, progress }; };
        const inputs = await loadExampleInputs({ onProgress });
        const output = [];
        const compiledExamples = [];
        for (const example of inputs.examples) {
          window.authoringResult = { stage: "compile-example", id: example.id };
          const compiledExample = await compileRust(example.source, {
            entryPoint: example.rustEntryPoint,
            exampleInputs: inputs,
            onStatus: (status) => { window.authoringResult = { ...window.authoringResult, status }; },
            onProgress,
            onOutput: (record) => output.push(record),
          });
          if (!compiledExample.ok || !compiledExample.stdout.includes("BLR_SCENE_COMMANDS ")) {
            throw new Error(example.id + " failed: " + compiledExample.stderr);
          }
          compiledExamples.push(compiledExample);
        }
        window.authoringResult = { stage: "diagnostic" };
        const invalid = await compileRust('fn main() {\\n    let value: u32 = "bad";\\n}', {
          exampleInputs: inputs,
          onStatus: (status) => { window.authoringResult = { ...window.authoringResult, status }; },
          onProgress,
        });
        const mainProgram = await compileRust("fn main() {}", { exampleInputs: inputs, onProgress, onOutput: (record) => output.push(record) });
        const legacyModule = await compileRust(
          'mod blr_demo;\\nfn main() -> Result<(), blr_demo::Error> {\\n    let mut scene = blr_demo::Scene::new();\\n    scene.add(blr_demo::Object::cube("legacy", 1.0))?;\\n    scene.emit()\\n}',
          { exampleInputs: inputs, onProgress, onOutput: (record) => output.push(record) },
        );
        const blrRoot = await compileRust(
          'use blr::domain::SceneRecipe;\\nfn main() { let _scene = SceneRecipe::new(); }',
          { exampleInputs: inputs, onProgress, onOutput: (record) => output.push(record) },
        );
        const tamperedInputs = { ...inputs, library: inputs.library.slice() };
        tamperedInputs.library[0] ^= 0xff;
        let tamperedLibraryRejected = false;
        try {
          await compileRust("fn main() {}", { exampleInputs: tamperedInputs, onProgress });
        } catch (error) {
          tamperedLibraryRejected = /does not match/.test(error.message);
        }
        window.authoringResult = {
          stage: "complete", librarySha256: inputs.librarySha256, compilerWorkers, output,
          compiledExamples, invalid, mainProgram, legacyModule, blrRoot, tamperedLibraryRejected,
        };
      } catch (error) {
        window.authoringResult = { stage: "failed", error: error.stack || error.message, compilerWorkers };
      }
    </script>`;
    await page.goto(`${origin}/__authoring_test__`, { waitUntil: "load", timeout: 30_000 });
    await page.waitForTimeout(1_000);
    assert.deepEqual(errors, [], errors.join("\n"));
    const deadline = Date.now() + 300_000;
    let result;
    while (Date.now() < deadline) {
      result = await page.evaluate(() => window.authoringResult);
      if (result?.stage === "complete" || result?.stage === "failed") break;
      process.stdout.write(`authoring probe: ${JSON.stringify({ stage: result?.stage, id: result?.id, status: result?.status, progress: result?.progress && { phase: result.progress.phase, asset: result.progress.asset, state: result.progress.state } })}\n`);
      await page.waitForTimeout(5_000);
    }
    assert.ok(result?.stage === "complete" || result?.stage === "failed", `authoring probe timed out: ${JSON.stringify(result)}`);
    assert.equal(result.stage, "complete", result.error);
    assert.equal(result.compiledExamples.length, 4);
    assert.equal(result.compiledExamples.every((compiled) => compiled.ok), true);
    assert.equal(result.invalid.ok, false);
    assert.match(result.invalid.stderr, /(?:\/src\/)?main\.rs:2:/, result.invalid.stderr);
    assert.doesNotMatch(result.invalid.stderr, /blr_demo\.rs/);
    assert.equal(result.output.some((record) => /warning:/.test(record.text)), false, "bundled helper or examples emitted warnings");
    assert.equal(result.mainProgram.ok, true, result.mainProgram.stderr);
    assert.equal(result.legacyModule.ok, true, result.legacyModule.stderr);
    assert.equal(result.blrRoot.ok, true, result.blrRoot.stderr);
    assert.equal(result.tamperedLibraryRejected, true);
    assert.equal(result.compilerWorkers.starts, 8, "one worker per each of four examples, diagnostic, main, and two legacy drafts");
    assert.equal(result.compilerWorkers.created, result.compilerWorkers.starts + result.compilerWorkers.threads);
    assert.deepEqual(errors, []);
  } finally {
    try {
      await browser?.close();
    } finally {
      if (server.listening) await new Promise((resolve, reject) => server.close((error) => error ? reject(error) : resolve()));
    }
  }
});
