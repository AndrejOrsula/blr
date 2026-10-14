import assert from "node:assert/strict";
import test from "node:test";
import { inspectWasm, MAX_MEMORY_PAGES, MAX_MODULE_BYTES } from "../../site/compiler/guest/wasm-policy.js";

function uleb(value) {
  const bytes = [];
  do {
    let byte = value & 0x7f;
    value >>>= 7;
    if (value !== 0) byte |= 0x80;
    bytes.push(byte);
  } while (value !== 0);
  return bytes;
}

function section(id, body) {
  return [id, ...uleb(body.length), ...body];
}

function moduleWith({ imports = [], memoryFlags = 1, initial = 1, maximum = MAX_MEMORY_PAGES } = {}) {
  const importBody = [imports.length];
  for (const [module, name] of imports) {
    const moduleBytes = [...new TextEncoder().encode(module)];
    const nameBytes = [...new TextEncoder().encode(name)];
    importBody.push(...uleb(moduleBytes.length), ...moduleBytes, ...uleb(nameBytes.length), ...nameBytes, 0, 0);
  }
  const sections = [];
  if (imports.length) sections.push(...section(2, importBody));
  sections.push(...section(5, [1, ...uleb(memoryFlags), ...uleb(initial), ...(memoryFlags & 1 ? uleb(maximum) : [])]));
  return new Uint8Array([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0, ...sections]);
}

test("accepts a bounded wasm32 memory and explicit preview1 functions", () => {
  const inspected = inspectWasm(moduleWith({ imports: [["wasi_snapshot_preview1", "fd_write"]] }));
  assert.deepEqual(inspected.imports, ["wasi_snapshot_preview1.fd_write"]);
  assert.equal(inspected.memory.maximumPages, MAX_MEMORY_PAGES);
});

test("rejects filesystem and non-WASI imports before instantiate", () => {
  assert.throws(() => inspectWasm(moduleWith({ imports: [["wasi_snapshot_preview1", "path_open"]] })), /unsupported import/);
  assert.throws(() => inspectWasm(moduleWith({ imports: [["wasi_snapshot_preview1", "fd_renumber"]] })), /unsupported import/);
  assert.throws(() => inspectWasm(moduleWith({ imports: [["wasi_snapshot_preview1", "fd_pwrite"]] })), /unsupported import/);
  assert.throws(() => inspectWasm(moduleWith({ imports: [["wasi_snapshot_preview1", "fd_allocate"]] })), /unsupported import/);
  assert.throws(() => inspectWasm(moduleWith({ imports: [["wasi_snapshot_preview1", "fd_filestat_set_size"]] })), /unsupported import/);
  assert.throws(() => inspectWasm(moduleWith({ imports: [["host", "fetch"]] })), /unsupported import/);
});

test("rejects unbounded and over-cap memory", () => {
  assert.throws(() => inspectWasm(moduleWith({ memoryFlags: 0 })), /declared maximum/);
  assert.throws(() => inspectWasm(moduleWith({ maximum: MAX_MEMORY_PAGES + 1 })), /exceeds/);
});

test("rejects shared memory and imported memory descriptors", () => {
  assert.throws(() => inspectWasm(moduleWith({ memoryFlags: 3 })), /unshared wasm32/);
  const importedMemory = new Uint8Array([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0, ...section(2, [1, 1, 104, 0, 2, 1, 1, 2])]);
  assert.throws(() => inspectWasm(importedMemory), /unsupported import/);
});

test("rejects unbounded and oversized tables", () => {
  const boundedMemory = section(5, [1, 1, 1, ...uleb(MAX_MEMORY_PAGES)]);
  const tableModule = (flags, initial, maximum) => new Uint8Array([
    0, 0x61, 0x73, 0x6d, 1, 0, 0, 0,
    ...section(4, [1, 0x70, ...uleb(flags), ...uleb(initial), ...(flags & 1 ? uleb(maximum) : [])]),
    ...boundedMemory,
  ]);
  assert.throws(() => inspectWasm(tableModule(0, 1, 0)), /unbounded table/);
  assert.throws(() => inspectWasm(tableModule(1, 1, 262_145)), /table limit exceeds/);
});

test("bounds metadata parser work for small custom sections", () => {
  const customSections = Array.from({ length: 256 }, () => [0, 0]).flat();
  const bytes = new Uint8Array([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0, ...customSections, ...section(5, [1, 1, 1, ...uleb(MAX_MEMORY_PAGES)])]);
  assert.throws(() => inspectWasm(bytes), /too many wasm sections/);
});

test("rejects modules larger than 16 MiB before parsing", () => {
  assert.throws(() => inspectWasm(new Uint8Array(MAX_MODULE_BYTES + 1)), /module size/);
});
