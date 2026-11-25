import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { copyFile, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import test from "node:test";
import { fileURLToPath } from "node:url";

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");
const builderPath = "web/guest/tools/build_authoring_library.mjs";
const sourcePaths = [
  "web/guest/adapter.rs",
  "crates/blr/src/domain/primitives.rs",
  "crates/blr/src/domain/scene.rs",
  "web/guest/blr_demo.rs",
  builderPath,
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
const playwrightLockPath = "scripts/asset_tools/package-lock.json";

function sha256(bytes) {
  return createHash("sha256").update(bytes).digest("hex");
}

async function fileIdentity(root, relativePath) {
  const bytes = await readFile(path.join(root, relativePath));
  return { path: relativePath, size: bytes.byteLength, sha256: sha256(bytes) };
}

async function copyInto(root, relativePath) {
  const destination = path.join(root, relativePath);
  await mkdir(path.dirname(destination), { recursive: true });
  await copyFile(path.join(repoRoot, relativePath), destination);
}

// The committed receipt lists the builder's own closure; a second copy of the builder's import
// scanner here drifted from it once. Completeness is checked separately in
// web/tests/checks/authoring-harness-closure.test.mjs.
async function harnessModuleClosure() {
  const receipt = JSON.parse(await readFile(path.join(repoRoot, "web/guest/libblr.build.json"), "utf8"));
  return receipt.harness.files.map((file) => file.path).filter((name) => name.endsWith(".js")).sort();
}

async function fixture(t) {
  const root = await mkdtemp(path.join(os.tmpdir(), "blr-authoring-receipt-test-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const harnessFilesToCopy = [...new Set([
    ...harnessPaths.filter((name) => !name.endsWith(".js")),
    ...await harnessModuleClosure(),
  ])].sort();
  for (const required of [
    "web/site/compiler/asset-loading.js",
    "web/site/compiler/direct-host/worker.js",
    "web/site/compiler/guest/worker.js",
  ]) assert.ok(harnessFilesToCopy.includes(required), `missing receipt module ${required}`);
  for (const relativePath of [...sourcePaths, ...harnessFilesToCopy, playwrightLockPath]) await copyInto(root, relativePath);

  const decoderBytes = Buffer.from("fixture decoder asset");
  const decoderRelativePath = "brotli-dec-wasm/pkg/brotli_dec_wasm_bg.wasm";
  const cacheDir = path.join(root, "compiler-cache");
  const cachePath = path.join(cacheDir, decoderRelativePath);
  await mkdir(path.dirname(cachePath), { recursive: true });
  await writeFile(cachePath, decoderBytes);
  const manifestPath = path.join(root, "web/site/compiler/cache-manifest.json");
  const manifest = JSON.parse(await readFile(manifestPath, "utf8"));
  const decoder = manifest.assets.find((asset) => asset.file === "compiler/brotli-dec-wasm/pkg/brotli_dec_wasm_bg.wasm");
  Object.assign(decoder, { bytes: decoderBytes.byteLength, sha256: sha256(decoderBytes) });
  await writeFile(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`);
  const assetLockPath = path.join(root, "web/assets.lock.json");
  const assetLock = JSON.parse(await readFile(assetLockPath, "utf8"));
  const lockedDecoder = assetLock.cache.compilerAssets.find((asset) => asset.path === decoder.file);
  Object.assign(lockedDecoder, { size: decoderBytes.byteLength, sha256: sha256(decoderBytes) });
  await writeFile(assetLockPath, `${JSON.stringify(assetLock, null, 2)}\n`);

  const sourceInputs = await Promise.all(sourcePaths.map((relativePath) => fileIdentity(root, relativePath)));
  const harnessFiles = await Promise.all(harnessFilesToCopy.map((relativePath) => fileIdentity(root, relativePath)));
  const playwrightLock = JSON.parse(await readFile(path.join(root, playwrightLockPath), "utf8"));
  const compilerAssets = manifest.assets;
  const pins = new Map(compilerAssets.map((asset) => [asset.file, asset.sha256]));
  const cachePaths = [
    ["assets/rustc_opt.wasm.br", "compiler/assets/rustc_opt.wasm.br"],
    ["assets/wasm32-wasip1.tar.br", "compiler/assets/wasm32-wasip1.tar.br"],
    ["brotli-dec-wasm/pkg/brotli_dec_wasm_bg.wasm", "compiler/brotli-dec-wasm/pkg/brotli_dec_wasm_bg.wasm"],
  ];
  const cacheInputs = cachePaths.map(([cachePath, manifestPath]) => {
    const asset = compilerAssets.find((entry) => entry.file === manifestPath);
    assert.ok(asset, `missing pinned compiler asset ${manifestPath}`);
    return { path: `compiler-cache/${cachePath}`, size: asset.bytes, sha256: asset.sha256 };
  });
  const inputs = [...sourceInputs, ...cacheInputs];
  const canonical = inputs.map(({ path: name, size, sha256: digest }) => `${name}\0${size}\0${digest}\n`).join("");
  const library = Buffer.from("!<arch>\nreceipt fixture\n");
  const guest = path.join(root, "web/guest");
  await writeFile(path.join(guest, "libblr.rlib"), library);
  await writeFile(path.join(guest, "libblr.build.json"), `${JSON.stringify({
    schema: "blr-browser-authoring-library-v1",
    compiler: {
      version: manifest.compilerVersion,
      target: manifest.target,
      rustcAssetSha256: pins.get("compiler/assets/rustc_opt.wasm.br"),
      sysrootAssetSha256: pins.get("compiler/assets/wasm32-wasip1.tar.br"),
    },
    output: { file: "libblr.rlib", bytes: library.byteLength, sha256: sha256(library) },
    inputs,
    sourceDigest: sha256(Buffer.from(canonical, "utf8")),
    harness: {
      files: harnessFiles,
      decoderAsset: { path: decoder.file, size: decoder.bytes, sha256: decoder.sha256 },
      nodeVersion: process.versions.node,
      playwrightVersion: playwrightLock.packages["node_modules/playwright"].version,
    },
    compilerRawSha256: "a".repeat(64),
    args: ["rustc"],
  }, null, 2)}\n`);
  return { root, cachePath, cacheDir };
}

function check(root, cacheDir) {
  return spawnSync(process.execPath, [path.join(root, builderPath), "--check", "--compiler-cache", cacheDir], { encoding: "utf8" });
}

test("receipt check rejects drift in served compiler harness modules", async (t) => {
  const { root, cachePath, cacheDir } = await fixture(t);
  const valid = check(root, cacheDir);
  assert.equal(valid.status, 0, valid.stdout + valid.stderr);
  assert.match(valid.stdout, /verified web\/guest\/libblr\.rlib/);

  const harnessPath = path.join(root, "web/site/compiler/guest/worker.js");
  assert.ok((await readFile(path.join(root, builderPath), "utf8")).includes("harnessModuleClosure"));
  await writeFile(harnessPath, `${await readFile(harnessPath, "utf8")}\n// drift\n`);
  const drift = check(root, cacheDir);
  assert.equal(drift.status, 1, drift.stdout + drift.stderr);
  assert.match(drift.stderr, /receipt does not match current inputs and pinned compiler identity/);

  await writeFile(harnessPath, (await readFile(harnessPath, "utf8")).replace(/\n\/\/ drift\n$/, "\n"));
  await writeFile(cachePath, "changed decoder bytes");
  const decoderDrift = check(root, cacheDir);
  assert.equal(decoderDrift.status, 1, decoderDrift.stdout + decoderDrift.stderr);
  assert.match(decoderDrift.stderr, /cached compiler input does not match its pinned digest/);
});

test("receipt check rejects a receipt without the harness identity", async (t) => {
  const { root, cacheDir } = await fixture(t);
  const receiptPath = path.join(root, "web/guest/libblr.build.json");
  const receipt = JSON.parse(await readFile(receiptPath, "utf8"));
  delete receipt.harness;
  await writeFile(receiptPath, `${JSON.stringify(receipt, null, 2)}\n`);
  const unbound = check(root, cacheDir);
  assert.equal(unbound.status, 1, unbound.stdout + unbound.stderr);
  assert.match(unbound.stderr, /receipt does not match current inputs and pinned compiler identity/);
});

test("committed receipt covers its source and compiler inputs without self inputs", async () => {
  const receipt = JSON.parse(await readFile(path.join(repoRoot, "web/guest/libblr.build.json"), "utf8"));
  const assetLock = JSON.parse(await readFile(path.join(repoRoot, "web/assets.lock.json"), "utf8"));
  const compilerManifest = JSON.parse(await readFile(path.join(repoRoot, "web/site/compiler/cache-manifest.json"), "utf8"));
  const cachePaths = [
    "assets/rustc_opt.wasm.br",
    "assets/wasm32-wasip1.tar.br",
    "brotli-dec-wasm/pkg/brotli_dec_wasm_bg.wasm",
  ];
  const expectedInputs = [];
  for (const relativePath of sourcePaths) expectedInputs.push(await fileIdentity(repoRoot, relativePath));
  for (const relativePath of cachePaths) {
    const manifestPath = `compiler/${relativePath}`;
    const manifestPin = compilerManifest.assets.find((asset) => asset.file === manifestPath);
    const lockPin = assetLock.cache.compilerAssets.find((asset) => asset.path === manifestPath);
    assert.ok(manifestPin, `missing compiler manifest pin ${manifestPath}`);
    assert.ok(lockPin, `missing asset-lock compiler pin ${manifestPath}`);
    assert.deepEqual({ size: manifestPin.bytes, sha256: manifestPin.sha256 }, { size: lockPin.size, sha256: lockPin.sha256 });
    expectedInputs.push({ path: `compiler-cache/${relativePath}`, size: lockPin.size, sha256: lockPin.sha256 });
  }
  assert.deepEqual(receipt.inputs, expectedInputs);
  assert.deepEqual(receipt.inputs.map((input) => input.path), [...sourcePaths, ...cachePaths.map((name) => `compiler-cache/${name}`)]);
  assert.ok(receipt.inputs.every((input) => !["web/guest/libblr.rlib", "web/guest/libblr.build.json"].includes(input.path)));

  const expectedHarnessPaths = [...new Set([
    ...harnessPaths.filter((name) => !name.endsWith(".js")),
    ...sourcePaths.filter((name) => name.startsWith("web/site/") && name.endsWith(".js")),
  ])].sort();
  assert.deepEqual(receipt.harness.files.map((file) => file.path), expectedHarnessPaths);
  for (const file of receipt.harness.files) assert.deepEqual(file, await fileIdentity(repoRoot, file.path));
  assert.ok(receipt.harness.files.every((file) => !["web/guest/libblr.rlib", "web/guest/libblr.build.json"].includes(file.path)));

  for (const relativePath of cachePaths) {
    const manifestPath = `compiler/${relativePath}`;
    const pin = compilerManifest.assets.find((asset) => asset.file === manifestPath);
    if (relativePath === "assets/rustc_opt.wasm.br") assert.equal(receipt.compiler.rustcAssetSha256, pin.sha256);
    if (relativePath === "assets/wasm32-wasip1.tar.br") assert.equal(receipt.compiler.sysrootAssetSha256, pin.sha256);
  }
  const decoder = compilerManifest.assets.find((asset) => asset.file === "compiler/brotli-dec-wasm/pkg/brotli_dec_wasm_bg.wasm");
  assert.deepEqual(receipt.harness.decoderAsset, { path: decoder.file, size: decoder.bytes, sha256: decoder.sha256 });
  const playwrightLock = JSON.parse(await readFile(path.join(repoRoot, playwrightLockPath), "utf8"));
  assert.equal(receipt.harness.nodeVersion, playwrightLock.packages[""].engines.node);
  assert.equal(receipt.harness.playwrightVersion, playwrightLock.packages["node_modules/playwright"].version);
  const canonical = receipt.inputs.map(({ path: name, size, sha256: digest }) => `${name}\0${size}\0${digest}\n`).join("");
  assert.equal(receipt.sourceDigest, sha256(Buffer.from(canonical, "utf8")));
});

test("receipt check rejects a changed effective compiler asset pin", async (t) => {
  const { root, cacheDir } = await fixture(t);
  const lockPath = path.join(root, "web/assets.lock.json");
  const lock = JSON.parse(await readFile(lockPath, "utf8"));
  const asset = lock.cache.compilerAssets.find((entry) => entry.path === "compiler/brotli-dec-wasm/pkg/brotli_dec_wasm_bg.wasm");
  assert.ok(asset);
  asset.sha256 = "0".repeat(64);
  await writeFile(lockPath, `${JSON.stringify(lock, null, 2)}\n`);
  const result = check(root, cacheDir);
  assert.equal(result.error, undefined, result.error?.message);
  assert.equal(result.status, 1, result.stdout + result.stderr);
  assert.match(result.stderr, /compiler pin disagrees between cache manifest and asset lock: compiler\/brotli-dec-wasm\/pkg\/brotli_dec_wasm_bg\.wasm/);
});
