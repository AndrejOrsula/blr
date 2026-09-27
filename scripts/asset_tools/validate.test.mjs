import assert from "node:assert/strict";
import { mkdtemp, writeFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import test from "node:test";

const cli = fileURLToPath(new URL("validate.mjs", import.meta.url));

function glb(json) {
  const text = Buffer.from(JSON.stringify(json));
  const length = (text.length + 3) & ~3;
  const bytes = Buffer.alloc(20 + length, 0x20);
  bytes.writeUInt32LE(0x46546c67, 0);
  bytes.writeUInt32LE(2, 4);
  bytes.writeUInt32LE(bytes.length, 8);
  bytes.writeUInt32LE(length, 12);
  bytes.writeUInt32LE(0x4e4f534a, 16);
  text.copy(bytes, 20);
  return bytes;
}

async function validate(bytes) {
  const root = await mkdtemp(join(tmpdir(), "blr-validator-test-"));
  try {
    const path = join(root, "fixture.glb");
    await writeFile(path, bytes);
    return spawnSync(process.execPath, [cli, path], { encoding: "utf8" });
  } finally {
    await rm(root, { recursive: true });
  }
}

test("valid GLB emits a complete report with its input identity", async () => {
  const result = await validate(glb({ asset: { version: "2.0" } }));
  assert.equal(result.status, 0, result.stderr + result.stdout);
  const report = JSON.parse(result.stdout);
  assert.match(report.sha256, /^[0-9a-f]{64}$/);
  assert.equal(report.result.mimeType, "model/gltf-binary");
  assert.equal(report.result.issues.truncated, false);
  assert.equal(report.result.issues.numErrors, 0);
});

test("JSON glTF and malformed bytes cannot pass as GLB", async () => {
  for (const bytes of [Buffer.from('{"asset":{"version":"2.0"}}'), Buffer.from("broken")]) {
    const result = await validate(bytes);
    assert.equal(result.status, 1, result.stderr + result.stdout);
  }
});

test("unsupported extensions and external resources fail closed", async () => {
  for (const json of [
    { asset: { version: "2.0" }, extensionsUsed: ["BLR_unvalidated_test_extension"] },
    { asset: { version: "2.0" }, buffers: [{ uri: "https://example.invalid/not-fetched.bin", byteLength: 4 }] },
  ]) {
    const result = await validate(glb(json));
    assert.equal(result.status, 1, result.stderr + result.stdout);
    assert.ok(JSON.parse(result.stdout).result.issues.numErrors > 0);
  }
});

test("missing inputs have explicit usage and file errors", () => {
  const empty = spawnSync(process.execPath, [cli], { encoding: "utf8" });
  assert.equal(empty.status, 2);
  assert.match(empty.stderr, /Usage:/);
  const absent = spawnSync(process.execPath, [cli, join(tmpdir(), "blr-missing-parent", "asset.glb")], { encoding: "utf8" });
  assert.equal(absent.status, 1);
  assert.match(absent.stderr, /ENOENT/);
});
