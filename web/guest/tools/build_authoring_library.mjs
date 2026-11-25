#!/usr/bin/env node
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs/promises";
import http from "node:http";
import path from "node:path";
import { createRequire } from "node:module";
import { pathToFileURL, fileURLToPath } from "node:url";

const scriptPath = fileURLToPath(import.meta.url);
const repoRoot = path.resolve(path.dirname(scriptPath), "../../..");
const siteRoot = path.join(repoRoot, "web/site");
const guestRoot = path.join(repoRoot, "web/guest");
const toolchainVersion = "rustc 1.83.0-dev";
const target = "wasm32-wasip1";
const receiptSchema = "blr-browser-authoring-library-v1";
const receiptName = "libblr.build.json";
const libraryName = "libblr.rlib";
const maxLibraryBytes = 16 * 1024 * 1024;
const maxDiagnosticBytes = 64 * 1024;
const compilerSourcePaths = [
  "web/guest/adapter.rs",
  "crates/blr/src/domain/primitives.rs",
  "crates/blr/src/domain/scene.rs",
  "web/guest/blr_demo.rs",
];
const sourcePaths = [
  "web/guest/adapter.rs",
  "crates/blr/src/domain/primitives.rs",
  "crates/blr/src/domain/scene.rs",
  "web/guest/blr_demo.rs",
  "web/guest/tools/build_authoring_library.mjs",
  "web/site/compiler-inputs.js",
  "web/site/compiler/cache-manifest.json",
  "web/site/compiler/asset-loading.js",
  "web/site/compiler/decode-worker.js",
  "web/site/compiler/brotli-dec-wasm/pkg/brotli_dec_wasm.js",
  "web/site/compiler/direct-host/index.js",
  "web/site/compiler/direct-host/worker.js",
  "web/site/compiler/guest/runner.js",
  "web/site/compiler/guest/wasm-policy.js",
  "web/site/compiler/guest/worker.js",
  "web/site/compiler/browser-wasi-shim/dist/debug.js",
  "web/site/compiler/browser-wasi-shim/dist/fd.js",
  "web/site/compiler/browser-wasi-shim/dist/fs_mem.js",
  "web/site/compiler/browser-wasi-shim/dist/fs_opfs.js",
  "web/site/compiler/browser-wasi-shim/dist/index.js",
  "web/site/compiler/browser-wasi-shim/dist/strace.js",
  "web/site/compiler/browser-wasi-shim/dist/wasi.js",
  "web/site/compiler/browser-wasi-shim/dist/wasi_defs.js",
];
const harnessPaths = [
  "web/site/compiler/cache-manifest.json",
  "web/assets.lock.json",
  "web/site/compiler/direct-host/index.js",
  "web/site/compiler/guest/runner.js",
  "web/site/compiler-inputs.js",
];
const harnessModuleEntries = harnessPaths.filter((name) => name.endsWith(".js"));
const playwrightLockPath = "scripts/asset_tools/package-lock.json";

function fail(message) {
  throw new Error(message);
}

function sha256(bytes) {
  return createHash("sha256").update(bytes).digest("hex");
}

function parseArgs(args) {
  const options = { check: false, out: guestRoot };
  for (let index = 0; index < args.length; index += 1) {
    const arg = args[index];
    if (arg === "--check") options.check = true;
    else if (arg === "--compiler-cache" || arg === "--node-modules" || arg === "--chrome-executable" || arg === "--out") {
      const value = args[index + 1];
      if (!value || value.startsWith("--")) fail(`${arg} requires a value`);
      options[arg.slice(2).replaceAll("-", "_")] = value;
      index += 1;
    } else if (arg === "--help" || arg === "-h") {
      options.help = true;
    } else {
      fail(`unknown argument: ${arg}`);
    }
  }
  options.out = path.resolve(options.out);
  if (options.compiler_cache) options.compiler_cache = path.resolve(options.compiler_cache);
  if (options.node_modules) options.node_modules = path.resolve(options.node_modules);
  if (options.chrome_executable) options.chrome_executable = path.resolve(options.chrome_executable);
  return options;
}

function printHelp() {
  process.stdout.write(`Usage: node web/guest/tools/build_authoring_library.mjs [options]\n\n\
  --compiler-cache DIR  Existing pinned compiler cache containing assets/ and brotli-dec-wasm/\n\
  --node-modules DIR    Directory used to resolve the Playwright package\n\
  --chrome-executable FILE  Optional Chrome/Chromium executable\n\
  --out DIR             Output directory (default: web/guest)\n\
  --check               Verify receipt, current inputs, compiler pins, and binary without compiling\n`);
}

async function compilerPins() {
  const manifestPath = path.join(siteRoot, "compiler/cache-manifest.json");
  const lockPath = path.join(repoRoot, "web/assets.lock.json");
  const manifest = JSON.parse(await fs.readFile(manifestPath, "utf8"));
  const lock = JSON.parse(await fs.readFile(lockPath, "utf8"));
  if (manifest.schema !== "blr-rust-compiler-assets-v1"
    || manifest.compilerVersion !== toolchainVersion || manifest.target !== target) {
    fail("compiler cache manifest has the wrong pinned toolchain identity");
  }
  const locked = new Map(lock.cache?.compilerAssets?.map((entry) => [entry.path, entry]));
  const manifestAssets = new Map(manifest.assets?.map((entry) => [entry.file, entry]));
  const expected = [
    ["compiler/assets/rustc_opt.wasm.br", "assets/rustc_opt.wasm.br"],
    ["compiler/assets/wasm32-wasip1.tar.br", "assets/wasm32-wasip1.tar.br"],
    ["compiler/brotli-dec-wasm/pkg/brotli_dec_wasm_bg.wasm", "brotli-dec-wasm/pkg/brotli_dec_wasm_bg.wasm"],
  ];
  const pins = new Map();
  for (const [manifestPathname, cachePathname] of expected) {
    const fromManifest = manifestAssets.get(manifestPathname);
    const fromLock = locked.get(manifestPathname);
    if (!fromManifest || !fromLock
      || fromManifest.bytes !== fromLock.size || fromManifest.sha256 !== fromLock.sha256
      || !Number.isSafeInteger(fromManifest.bytes) || fromManifest.bytes <= 0
      || !/^[a-f0-9]{64}$/.test(fromManifest.sha256 || "")) {
      fail(`compiler pin disagrees between cache manifest and asset lock: ${manifestPathname}`);
    }
    pins.set(cachePathname, { bytes: fromManifest.bytes, sha256: fromManifest.sha256 });
  }
  if (manifestAssets.size !== expected.length) fail("compiler cache manifest contains unexpected assets");
  return { manifest, pins };
}

async function currentInputs(pins) {
  const result = [];
  const bytesByPath = new Map();
  for (const relativePath of sourcePaths) {
    const bytes = await fs.readFile(path.join(repoRoot, relativePath));
    bytesByPath.set(relativePath, bytes);
    result.push({ path: relativePath, size: bytes.byteLength, sha256: sha256(bytes) });
  }
  for (const [relativePath, pin] of pins) {
    result.push({ path: `compiler-cache/${relativePath}`, size: pin.bytes, sha256: pin.sha256 });
  }
  return { inputs: result, bytesByPath };
}

async function currentHarnessInputs(compilerCache) {
  const buffers = await harnessModuleClosure();
  const files = [];
  for (const relativePath of harnessPaths.filter((name) => !name.endsWith(".js"))) {
    buffers.set(relativePath, await fs.readFile(path.join(repoRoot, relativePath)));
  }
  for (const relativePath of [...buffers.keys()].sort()) {
    const bytes = buffers.get(relativePath);
    files.push({ path: relativePath, size: bytes.byteLength, sha256: sha256(bytes) });
  }
  const lock = JSON.parse(await fs.readFile(path.join(repoRoot, playwrightLockPath), "utf8"));
  const playwrightVersion = lock.packages?.["node_modules/playwright"]?.version;
  const nodeVersion = lock.packages?.[""]?.engines?.node;
  if (typeof playwrightVersion !== "string" || !playwrightVersion) fail("Playwright version is missing from its package lock");
  if (typeof nodeVersion !== "string" || nodeVersion !== process.versions.node) {
    fail(`Node version ${process.versions.node} does not match its package lock pin ${nodeVersion || "(missing)"}`);
  }
  const compilerManifest = JSON.parse(buffers.get("web/site/compiler/cache-manifest.json").toString("utf8"));
  const decoder = compilerManifest.assets?.find((asset) => asset.file === "compiler/brotli-dec-wasm/pkg/brotli_dec_wasm_bg.wasm");
  if (!decoder || !Number.isSafeInteger(decoder.bytes) || !/^[a-f0-9]{64}$/.test(decoder.sha256 || "")) {
    fail("pinned compiler manifest is missing the decoder asset identity");
  }
  const decoderAsset = { path: decoder.file, size: decoder.bytes, sha256: decoder.sha256 };
  if (compilerCache) {
    const relativeCachePath = decoder.file.replace(/^compiler\//, "");
    const bytes = await fs.readFile(path.join(compilerCache, relativeCachePath));
    if (bytes.byteLength !== decoderAsset.size || sha256(bytes) !== decoderAsset.sha256) {
      fail(`cached compiler input does not match its pinned digest: ${relativeCachePath}`);
    }
    decoderAsset.size = bytes.byteLength;
    decoderAsset.sha256 = sha256(bytes);
  }
  return {
    receipt: { files, decoderAsset, nodeVersion, playwrightVersion },
    buffers,
    playwrightVersion,
  };
}

async function harnessModuleClosure() {
  const discovered = new Map();
  const pending = [...harnessModuleEntries];
  while (pending.length) {
    const relativePath = pending.pop();
    if (discovered.has(relativePath)) continue;
    const absolutePath = path.join(repoRoot, relativePath);
    const bytes = await fs.readFile(absolutePath);
    const source = bytes.toString("utf8");
    discovered.set(relativePath, bytes);
    const references = [
      ...source.matchAll(/(?:^|[;}]|\*\/)[ \t]*(?:import|export)\b\s*(?:[^'\";]*?\bfrom\s*)?['\"]([^'\"]+)['\"]/gm),
      ...source.matchAll(/\bimport\s*\(\s*['\"]([^'\"]+)['\"]\s*\)/g),
      ...source.matchAll(/\b(?:new\s+Worker|importScripts)\s*\(\s*(?:new\s+URL\s*\(\s*)?['\"]([^'\"]+\.js)['\"]/g),
    ];
    for (const [, specifier] of references) {
      if (!specifier.startsWith(".")) fail(`unresolved harness module reference: ${relativePath} -> ${specifier}`);
      const resolved = path.posix.normalize(path.posix.join(path.posix.dirname(relativePath.slice("web/site/".length)), specifier));
      const siteRelative = `web/site/${resolved}`;
      if (resolved.startsWith("../") || !siteRelative.endsWith(".js")) fail(`unresolved harness module reference: ${relativePath} -> ${specifier}`);
      try { await fs.access(path.join(repoRoot, siteRelative)); }
      catch { fail(`unresolved harness module reference: ${relativePath} -> ${specifier}`); }
      if (!discovered.has(siteRelative)) pending.push(siteRelative);
    }
  }
  return discovered;
}

function sourceDigest(inputs) {
  const canonical = inputs.map(({ path: name, size, sha256: digest }) => `${name}\0${size}\0${digest}\n`).join("");
  return sha256(Buffer.from(canonical, "utf8"));
}

async function verifyReceipt(outDir, compilerCache) {
  const { manifest, pins } = await compilerPins();
  const receiptPath = path.join(outDir, receiptName);
  const libraryPath = path.join(outDir, libraryName);
  const receipt = JSON.parse(await fs.readFile(receiptPath, "utf8"));
  const { inputs } = await currentInputs(pins);
  const harness = (await currentHarnessInputs(compilerCache)).receipt;
  if (receipt.schema !== receiptSchema
    || receipt.compiler?.version !== toolchainVersion || receipt.compiler?.target !== target
    || receipt.compiler?.rustcAssetSha256 !== pins.get("assets/rustc_opt.wasm.br")?.sha256
    || receipt.compiler?.sysrootAssetSha256 !== pins.get("assets/wasm32-wasip1.tar.br")?.sha256
    || !/^[a-f0-9]{64}$/.test(receipt.compilerRawSha256 || "")
    || receipt.output?.file !== libraryName
    || !Number.isSafeInteger(receipt.output?.bytes) || receipt.output.bytes <= 0
    || receipt.output.bytes > maxLibraryBytes
    || !/^[a-f0-9]{64}$/.test(receipt.output?.sha256 || "")
    || !Array.isArray(receipt.inputs) || JSON.stringify(receipt.inputs) !== JSON.stringify(inputs)
    || receipt.sourceDigest !== sourceDigest(inputs)
    || JSON.stringify(receipt.harness) !== JSON.stringify(harness)) {
    fail("authoring library receipt does not match current inputs and pinned compiler identity");
  }
  const libraryStat = await fs.stat(libraryPath);
  if (!libraryStat.isFile()) fail("authoring library output is not a regular file");
  if (libraryStat.size > maxLibraryBytes) fail(`authoring library binary exceeds ${maxLibraryBytes} bytes`);
  if (libraryStat.size !== receipt.output.bytes) fail("authoring library binary size does not match its receipt");
  const library = await fs.readFile(libraryPath);
  if (library.byteLength !== receipt.output.bytes || sha256(library) !== receipt.output.sha256) {
    fail("authoring library binary does not match its receipt");
  }
  return { receipt, libraryPath, receiptPath };
}

async function validateCompilerCache(cacheDir, pins) {
  if (!cacheDir) fail("build requires --compiler-cache DIR");
  const bytesByAsset = new Map();
  for (const [relativePath, pin] of pins) {
    const bytes = await fs.readFile(path.join(cacheDir, relativePath));
    if (bytes.byteLength !== pin.bytes || sha256(bytes) !== pin.sha256) {
      fail(`cached compiler input does not match its pinned digest: ${relativePath}`);
    }
    bytesByAsset.set(relativePath, bytes);
  }
  return bytesByAsset;
}

async function playwrightModule(options, pinnedVersion) {
  let resolved;
  if (process.env.PLAYWRIGHT_MODULE) {
    const requested = process.env.PLAYWRIGHT_MODULE;
    if (path.isAbsolute(requested) || requested.startsWith(".")) {
      resolved = path.resolve(requested);
    } else {
      const resolver = createRequire(path.join(repoRoot, "__blr_authoring_builder__.cjs"));
      resolved = resolver.resolve(requested);
    }
  } else {
    if (!options.node_modules) fail("build requires --node-modules DIR or PLAYWRIGHT_MODULE");
    const resolver = createRequire(path.join(options.node_modules, "__blr_authoring_builder__.cjs"));
    resolved = resolver.resolve("playwright");
  }
  let directory = path.dirname(resolved);
  let installedVersion;
  for (let depth = 0; depth < 8; depth += 1) {
    try {
      const packageJson = JSON.parse(await fs.readFile(path.join(directory, "package.json"), "utf8"));
      if (packageJson.name === "playwright") {
        installedVersion = packageJson.version;
        break;
      }
    } catch {}
    const parent = path.dirname(directory);
    if (parent === directory) break;
    directory = parent;
  }
  if (installedVersion !== pinnedVersion) fail(`Playwright version ${installedVersion || "unknown"} does not match pinned ${pinnedVersion}`);
  return import(pathToFileURL(resolved).href);
}

function safeSiteFile(pathname) {
  const relative = pathname === "/" ? "index.html" : pathname.slice(1);
  const filename = path.resolve(siteRoot, relative);
  return filename === siteRoot || filename.startsWith(`${siteRoot}${path.sep}`) ? filename : undefined;
}

async function compileAndProbe(options, pinInfo, cacheAssets, sourceBytes, harnessInputs) {
  const helperBytes = sourceBytes.get("web/guest/blr_demo.rs");
  const dummyLibrary = Uint8Array.of(0);
  const dummyLibraryDigest = sha256(dummyLibrary);
  const helperDigest = sha256(helperBytes);
  const serializedFiles = Object.fromEntries(compilerSourcePaths.map((name) => [name, sourceBytes.get(name).toString("base64")]));
  const bootstrap = {
    manifest: {
      schema: "blr-rust-demo-examples-v2",
      compilerTarget: target,
      helperModule: "blr_demo.rs",
      helperSha256: helperDigest,
      authoringLibrary: {
        file: libraryName,
        bytes: dummyLibrary.byteLength,
        sha256: dummyLibraryDigest,
        compilerVersion: toolchainVersion,
        target,
        rustcAssetSha256: pinInfo.pins.get("assets/rustc_opt.wasm.br").sha256,
        sysrootAssetSha256: pinInfo.pins.get("assets/wasm32-wasip1.tar.br").sha256,
      },
      examples: [{ id: "builder-probe", source: "fn main() {}", rustEntryPoint: "scene" }],
    },
    helper: helperBytes,
    library: dummyLibrary,
  };
  const bootstrapForPage = {
    manifest: bootstrap.manifest,
    helper: Buffer.from(bootstrap.helper).toString("base64"),
    library: Buffer.from(bootstrap.library).toString("base64"),
  };
  const moduleFilesForPage = JSON.stringify(serializedFiles);
  const bootstrapJson = JSON.stringify(bootstrapForPage);
  const consumerSource = [
    "use blr::domain::{MeshPrimitive, MeshRecipe, SceneRecipe};",
    "fn main() {",
    "    let mut scene = SceneRecipe::new();",
    "    scene.add(MeshRecipe::new(\"BLR_PRIVATE_API_RLIB_MARKER\", MeshPrimitive::Cube { size: 2.0, calc_uvs: true })).expect(\"recipe insertion should succeed\");",
    "    blr::browser::submit(&scene).unwrap();",
    "}",
  ].join("\n");
  const libraryArgs = [
    "rustc", "/web/guest/adapter.rs", "--sysroot", "/sysroot", "--target", target,
    "--edition=2021", "--crate-name", "blr", "--crate-type=rlib",
    "--remap-path-prefix=/web/guest=blr-api/web/guest",
    "--remap-path-prefix=/crates/blr/src/domain=blr-api/domain",
    "-C", "debuginfo=0", "-o", "/target/libblr.rlib",
  ];
  const consumerArgs = [
    "rustc", "/src/main.rs", "--sysroot", "/sysroot", "--target", target, "--edition=2021",
    "--extern", "blr=/target/libblr.rlib", "--remap-path-prefix=/src=consumer-src",
    "-Clinker=wasm-ld", "-C", "link-arg=--max-memory=268435456", "-o", "/target/main.wasm",
  ];

  let pageHtml;
  const server = http.createServer(async (request, response) => {
    const pathname = new URL(request.url || "/", "http://localhost").pathname;
    response.setHeader("Cross-Origin-Opener-Policy", "same-origin");
    response.setHeader("Cross-Origin-Embedder-Policy", "require-corp");
    response.setHeader("Cross-Origin-Resource-Policy", "same-origin");
    response.setHeader("X-Content-Type-Options", "nosniff");
    if (pathname === "/__blr_library_builder__" && pageHtml) {
      return response.writeHead(200, { "Content-Type": "text/html; charset=utf-8" }).end(pageHtml);
    }
    if (pathname === "/favicon.ico") return response.writeHead(204).end();
    const filename = safeSiteFile(pathname);
    if (!filename) return response.writeHead(404).end("not found");
    const cacheNames = {
      "/compiler/assets/rustc_opt.wasm.br": "assets/rustc_opt.wasm.br",
      "/compiler/assets/wasm32-wasip1.tar.br": "assets/wasm32-wasip1.tar.br",
      "/compiler/brotli-dec-wasm/pkg/brotli_dec_wasm_bg.wasm": "brotli-dec-wasm/pkg/brotli_dec_wasm_bg.wasm",
    };
    const siteRelative = path.relative(siteRoot, filename).split(path.sep).join("/");
    const bytes = cacheNames[pathname]
      ? cacheAssets.get(cacheNames[pathname])
      : harnessInputs.buffers.get(`web/site/${siteRelative}`);
    if (!bytes) return response.writeHead(404).end("not found");
    const contentType = filename.endsWith(".html") ? "text/html; charset=utf-8"
      : filename.endsWith(".js") || filename.endsWith(".mjs") ? "text/javascript; charset=utf-8"
        : filename.endsWith(".json") ? "application/json"
          : filename.endsWith(".wasm") ? "application/wasm" : "application/octet-stream";
    response.writeHead(200, { "Content-Type": contentType, "Content-Length": bytes.byteLength, "Cache-Control": "no-store" }).end(bytes);
  });
  await new Promise((resolve, reject) => server.listen(0, "127.0.0.1", (error) => error ? reject(error) : resolve()));

  let browser;
  const browserErrors = [];
  try {
    const playwright = await playwrightModule(options, harnessInputs.playwrightVersion);
    const chromium = playwright.chromium ?? playwright.default?.chromium;
    if (!chromium) fail("Playwright module does not export chromium");
    browser = await chromium.launch({
      ...(options.chrome_executable ? { executablePath: options.chrome_executable } : {}),
      headless: true,
      args: ["--no-sandbox", "--disable-setuid-sandbox", "--disable-dev-shm-usage", "--disable-background-networking"],
    });
    const page = await browser.newPage();
    page.on("pageerror", (error) => browserErrors.push(error.stack || error.message));
    page.on("console", (message) => { if (message.type() === "error") browserErrors.push(message.text()); });
    const origin = `http://127.0.0.1:${server.address().port}`;
    pageHtml = `<!doctype html><meta charset="utf-8"><script type="module">
      import { runWasiTool } from "/compiler/direct-host/index.js";
      import { runGuest } from "/compiler/guest/runner.js";
      import { loadPinnedInputs, PINNED_TOOLCHAIN } from "/compiler-inputs.js";
      const decode = (value) => Uint8Array.from(atob(value), (character) => character.charCodeAt(0));
      const bootstrap = ${bootstrapJson};
      const bootstrapInputs = { ...bootstrap, helper: decode(bootstrap.helper), library: decode(bootstrap.library) };
      const sourceFiles = ${moduleFilesForPage};
      const consumerSource = ${JSON.stringify(consumerSource)};
      const libraryArgs = ${JSON.stringify(libraryArgs)};
      const consumerArgs = ${JSON.stringify(consumerArgs)};
      let stage = "pinned-inputs";
      window.buildResult = { stage };
      // The pinned compiler aborts with a Wasm trap after it reports a compile error, so keep
      // its streamed output and attach that diagnostic to either failure form.
      const compile = async (label, options) => {
        const capture = { stdout: "", stderr: "" };
        // Keep at most the diagnostic budget per stream, so a runaway diagnostic cannot exhaust memory.
        const onOutput = ({ stream, text }) => {
          if (stream === "stdout" || stream === "stderr") capture[stream] += text.slice(0, Math.max(0, ${maxDiagnosticBytes} - capture[stream].length));
        };
        const diagnostic = () => (capture.stderr + capture.stdout).slice(0, ${maxDiagnosticBytes});
        let build;
        try {
          build = await runWasiTool({ ...options, onOutput });
        } catch (error) {
          throw new Error(label + " compiler failed: " + (error?.message || String(error)) + "\\n" + diagnostic());
        }
        if (build.exitCode !== 0) throw new Error(label + " compiler exit " + build.exitCode + ": " + diagnostic());
        return build;
      };
      try {
        if (PINNED_TOOLCHAIN.compilerVersion !== ${JSON.stringify(toolchainVersion)} || PINNED_TOOLCHAIN.target !== ${JSON.stringify(target)}) throw new Error("unexpected browser toolchain identity");
        const inputs = await loadPinnedInputs({ exampleInputs: bootstrapInputs });
        stage = "authoring-library"; window.buildResult = { stage };
        const sourceVfs = { ...inputs.sysrootFiles };
        for (const [name, encoded] of Object.entries(sourceFiles)) sourceVfs[name] = decode(encoded);
        const libraryBuild = await compile("rlib", {
          moduleBytes: inputs.rustcBytes, args: libraryArgs, files: sourceVfs,
          timeoutMs: 180000, memory: { initialPages: 399, maximumPages: 16384 },
        });
        const library = libraryBuild.files["/target/libblr.rlib"];
        if (!(library instanceof Uint8Array) || library.byteLength === 0 || library.byteLength > ${maxLibraryBytes}) throw new Error("rlib output missing or outside size limit");
        if (new TextDecoder().decode(library.subarray(0, 8)) !== "!<arch>\\n") throw new Error("rlib output is not an archive");
        const archiveStrings = new TextDecoder("latin1").decode(library).match(/[\\x20-\\x7e]{5,}/g) || [];
        const sourceAudit = {
          remappedPaths: [...new Set(archiveStrings.filter((value) => value.includes("blr-api/") && value.endsWith(".rs")))].sort(),
          unremappedRepoPaths: archiveStrings.filter((value) => (value.includes("/web/guest/") || value.includes("/crates/blr/")) && !value.includes("blr-api/")),
          containsDebugSectionName: archiveStrings.some((value) => /\\.debug_(?:info|line|abbrev|str)/.test(value)),
        };
        if (sourceAudit.remappedPaths.length === 0 || sourceAudit.unremappedRepoPaths.length > 0 || sourceAudit.containsDebugSectionName) throw new Error("rlib source-path/debug metadata audit failed: " + JSON.stringify(sourceAudit));
        stage = "consumer-build"; window.buildResult = { stage };
        const consumerFiles = { ...inputs.sysrootFiles, "src/main.rs": new TextEncoder().encode(consumerSource), "target/libblr.rlib": library };
        const consumerBuild = await compile("consumer", {
          moduleBytes: inputs.rustcBytes, args: consumerArgs, files: consumerFiles,
          timeoutMs: 180000, memory: { initialPages: 399, maximumPages: 16384 },
        });
        if (Object.keys(consumerFiles).includes("web/guest/adapter.rs") || Object.keys(consumerFiles).includes("crates/blr/src/domain/scene.rs")) throw new Error("private source leaked into consumer VFS");
        stage = "consumer-run"; window.buildResult = { stage };
        const guest = await runGuest(consumerBuild.files["/target/main.wasm"], { timeoutMs: 10000 });
        if (guest.exitCode !== 0) throw new Error("consumer guest exit " + guest.exitCode + ": " + guest.stderr);
        if (!guest.stdout.trim() || !guest.stdout.includes("BLR_SCENE_COMMANDS ") || !guest.stdout.includes("BLR_PRIVATE_API_RLIB_MARKER")) throw new Error("consumer guest output did not contain a serialized scene marker: " + guest.stdout);
        const sceneText = guest.stdout.slice(guest.stdout.indexOf("BLR_SCENE_COMMANDS ") + "BLR_SCENE_COMMANDS ".length).trim();
        const scene = JSON.parse(sceneText);
        if (scene.schema !== "blr-scene-commands-v1" || scene.objects?.length !== 1 || scene.objects[0].name !== "BLR_PRIVATE_API_RLIB_MARKER") throw new Error("consumer scene did not match expected marker document");
        window.buildResult = {
          stage: "complete", compilerVersion: PINNED_TOOLCHAIN.compilerVersion, target: PINNED_TOOLCHAIN.target,
          rustcAssetSha256: inputs.rustcAssetSha256, sysrootAssetSha256: inputs.sysrootAssetSha256,
          rawCompilerSha256: inputs.rustcSha256, apiArgs: libraryArgs, consumerArgs,
          apiExitCode: libraryBuild.exitCode, apiStdout: libraryBuild.stdout, apiStderr: libraryBuild.stderr,
          consumerExitCode: consumerBuild.exitCode, consumerStdout: consumerBuild.stdout, consumerStderr: consumerBuild.stderr,
          guest, library: Array.from(library), consumerVfs: Object.keys(consumerFiles).sort(),
          scene, sourceAudit,
        };
      } catch (error) { window.buildResult = { stage: "failed", failedAt: stage, error: error.stack || String(error) }; }
    </script>`;
    await page.goto(`${origin}/__blr_library_builder__`, { waitUntil: "load", timeout: 30_000 });
    await page.waitForFunction(() => window.buildResult?.stage === "complete" || window.buildResult?.stage === "failed", undefined, { timeout: 300_000, polling: 500 });
    const result = await page.evaluate(() => window.buildResult);
    if (result?.stage === "failed") fail(`pinned guest build failed at ${result.failedAt}:\n${result.error}`);
    assert.equal(result.stage, "complete", JSON.stringify(result));
    assert.equal(result.apiExitCode, 0);
    assert.equal(result.consumerExitCode, 0);
    assert.equal(result.guest.exitCode, 0);
    assert.ok(result.guest.stdout.trim().length > 0);
    assert.ok(result.guest.stdout.includes("BLR_PRIVATE_API_RLIB_MARKER"));
    assert.ok(result.guest.stdout.includes("BLR_SCENE_COMMANDS "));
    assert.deepEqual(browserErrors, [], browserErrors.join("\n"));
    return { result, browserErrors };
  } finally {
    await browser?.close();
    await new Promise((resolve, reject) => server.close((error) => error ? reject(error) : resolve()));
  }
}

async function main() {
  const options = parseArgs(process.argv.slice(2));
  if (options.help) return printHelp();
  if (options.check) {
    const { receipt, libraryPath } = await verifyReceipt(options.out, options.compiler_cache);
    process.stdout.write(`verified ${path.relative(repoRoot, libraryPath)} ${receipt.output.bytes} bytes sha256:${receipt.output.sha256}\n`);
    return;
  }
  const pinInfo = await compilerPins();
  const cacheAssets = await validateCompilerCache(options.compiler_cache, pinInfo.pins);
  const nodeModules = options.node_modules;
  if (!process.env.PLAYWRIGHT_MODULE && !nodeModules) fail("build requires --node-modules DIR or PLAYWRIGHT_MODULE");
  const capturedInputs = await currentInputs(pinInfo.pins);
  const harnessInputs = await currentHarnessInputs(options.compiler_cache);
  const inputs = capturedInputs.inputs;
  const { result, browserErrors } = await compileAndProbe(options, pinInfo, cacheAssets, capturedInputs.bytesByPath, harnessInputs);
  const library = Buffer.from(result.library);
  if (library.byteLength === 0 || library.byteLength > maxLibraryBytes) fail(`built rlib has invalid size; maximum is ${maxLibraryBytes} bytes`);
  const receipt = {
    schema: receiptSchema,
    compiler: {
      version: toolchainVersion,
      target,
      rustcAssetSha256: result.rustcAssetSha256,
      sysrootAssetSha256: result.sysrootAssetSha256,
    },
    output: { file: libraryName, bytes: library.byteLength, sha256: sha256(library) },
    inputs,
    sourceDigest: sourceDigest(inputs),
    harness: harnessInputs.receipt,
    compilerRawSha256: result.rawCompilerSha256,
    args: result.apiArgs,
  };
  if (receipt.compiler.rustcAssetSha256 !== pinInfo.pins.get("assets/rustc_opt.wasm.br").sha256
    || receipt.compiler.sysrootAssetSha256 !== pinInfo.pins.get("assets/wasm32-wasip1.tar.br").sha256) {
    fail("browser compiler used unexpected pinned assets");
  }
  await fs.mkdir(options.out, { recursive: true });
  await fs.writeFile(path.join(options.out, libraryName), library);
  await fs.writeFile(path.join(options.out, receiptName), `${JSON.stringify(receipt, null, 2)}\n`);
  await verifyReceipt(options.out, options.compiler_cache);
  const evidenceDir = process.env.BLR_AUTHORING_EVIDENCE_DIR;
  if (evidenceDir) {
    await fs.mkdir(evidenceDir, { recursive: true });
    const evidence = {
      compiler: receipt.compiler,
      compilerRawSha256: receipt.compilerRawSha256,
      args: receipt.args,
      consumerArgs: result.consumerArgs,
      output: receipt.output,
      inputs: receipt.inputs,
      sourceDigest: receipt.sourceDigest,
      apiExitCode: result.apiExitCode,
      apiStdout: result.apiStdout,
      apiStderr: result.apiStderr,
      consumerExitCode: result.consumerExitCode,
      consumerStdout: result.consumerStdout,
      consumerStderr: result.consumerStderr,
      guest: result.guest,
      scene: result.scene,
      sourceAudit: result.sourceAudit,
      consumerVfs: result.consumerVfs,
      browserErrors,
    };
    await fs.writeFile(path.join(evidenceDir, "build.json"), `${JSON.stringify(evidence, null, 2)}\n`);
  }
  process.stdout.write(`built ${libraryName}: ${library.byteLength} bytes sha256:${receipt.output.sha256}\n`);
  process.stdout.write(`consumer exit ${result.consumerExitCode}; guest exit ${result.guest.exitCode}; stdout ${JSON.stringify(result.guest.stdout.trim())}\n`);
}

main().catch((error) => {
  process.stderr.write(`${error?.stack || error}\n`);
  process.exitCode = 1;
});
