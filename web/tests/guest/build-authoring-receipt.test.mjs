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

async function harnessModuleClosure() {
  const discovered = new Set();
  const pending = harnessPaths.filter((name) => name.endsWith(".js"));
  while (pending.length) {
    const relativePath = pending.pop();
    if (discovered.has(relativePath)) continue;
    const source = await readFile(path.join(repoRoot, relativePath), "utf8");
    discovered.add(relativePath);
    const references = [
      ...source.matchAll(/\b(?:import|export)\s+(?:[^'\";]*?\s+from\s*)?['\"]([^'\"]+)['\"]/g),
      ...source.matchAll(/\bimport\s*\(\s*['\"]([^'\"]+)['\"]\s*\)/g),
      ...source.matchAll(/\b(?:new\s+Worker|importScripts)\s*\(\s*(?:new\s+URL\s*\(\s*)?['\"]([^'\"]+\.js)['\"]/g),
    ];
    for (const [, specifier] of references) {
      assert.ok(specifier.startsWith("."), `${relativePath} -> ${specifier}`);
      const resolved = path.posix.normalize(path.posix.join(path.posix.dirname(relativePath.slice("web/site/".length)), specifier));
      assert.ok(!resolved.startsWith("../") && resolved.endsWith(".js"), `${relativePath} -> ${specifier}`);
      const target = `web/site/${resolved}`;
      await readFile(path.join(repoRoot, target));
      if (!discovered.has(target)) pending.push(target);
    }
  }
  return [...discovered].sort();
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

  const inputs = await Promise.all(sourcePaths.map((relativePath) => fileIdentity(root, relativePath)));
  const harnessFiles = await Promise.all(harnessFilesToCopy.map((relativePath) => fileIdentity(root, relativePath)));
  const playwrightLock = JSON.parse(await readFile(path.join(root, playwrightLockPath), "utf8"));
  const pins = new Map(manifest.assets.map((asset) => [asset.file, asset.sha256]));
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
