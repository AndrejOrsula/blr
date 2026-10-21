import assert from "node:assert/strict";
import test from "node:test";
import { runWasiTool } from "../../site/compiler/direct-host/index.js";
import { wasi as wasiDefs } from "../../site/compiler/browser-wasi-shim/dist/index.js";

const MIB = 1024 * 1024;
const MODULE_LIMIT = 16 * MIB;
const DATA = 1024;
const TABLE = 64;
const SCRATCH = 512;
const OUT = 32;

// Stands in for the compiler worker: it reports a ready tool, then issues the scripted WASI calls
// through the host's real RPC handler, exactly as the worker's synchronous imports would.
function installFakeWorker(t, script) {
  const previous = { Worker: globalThis.Worker, crossOriginIsolated: globalThis.crossOriginIsolated, log: console.log };
  const workers = [];
  globalThis.crossOriginIsolated = true;
  // The host constructs the shim without options, which enables its "wasi:" path logging.
  console.log = (...items) => { if (items[2] !== "wasi:") previous.log(...items); };
  globalThis.Worker = class FakeWorker {
    listeners = new Map();
    terminated = false;
    constructor() { workers.push(this); }
    addEventListener(type, listener) { this.listeners.set(type, listener); }
    removeEventListener(type) { this.listeners.delete(type); }
    terminate() { this.terminated = true; }
    emit(data) { this.listeners.get("message")?.({ data }); }
    postMessage(message) {
      if (message.type === "compile") {
        this.memory = new WebAssembly.Memory({ initial: 32, maximum: 32, shared: true });
        setTimeout(() => this.emit({ type: "ready", module: {}, memory: this.memory, imports: [] }), 0);
      } else if (message.type === "start") {
        const state = new Int32Array(message.rpc);
        const call = (name, args) => {
          Atomics.store(state, 0, 0);
          this.emit({ type: "rpc", module: "wasi_snapshot_preview1", name, args });
          return Atomics.load(state, 1);
        };
        setTimeout(() => script(guestApi(this.memory, call)), 0);
      }
    }
  };
  t.after(() => {
    console.log = previous.log;
    globalThis.Worker = previous.Worker;
    if (previous.crossOriginIsolated === undefined) delete globalThis.crossOriginIsolated;
    else globalThis.crossOriginIsolated = previous.crossOriginIsolated;
  });
  return workers;
}

function guestApi(memory, call) {
  const view = () => new DataView(memory.buffer);
  const paths = (...texts) => texts.map((text, index) => {
    const bytes = new TextEncoder().encode(text);
    new Uint8Array(memory.buffer).set(bytes, SCRATCH + index * 256);
    return [SCRATCH + index * 256, bytes.byteLength];
  });
  // Lays out `mebibytes` iovecs of 1 MiB that all point at one guest buffer, plus `extra` bytes.
  const iovecs = (mebibytes, extra) => {
    const lengths = [...Array(mebibytes).fill(MIB), ...(extra ? [extra] : [])];
    lengths.forEach((length, index) => {
      view().setUint32(TABLE + index * 8, DATA, true);
      view().setUint32(TABLE + index * 8 + 4, length, true);
    });
    return lengths.length;
  };
  return {
    open(name, { dir = 3, directory = false } = {}) {
      const [[pointer, length]] = paths(name);
      const oflags = directory ? wasiDefs.OFLAGS_DIRECTORY : wasiDefs.OFLAGS_CREAT;
      const errno = call("path_open", [dir, 0, pointer, length, oflags, BigInt(wasiDefs.RIGHTS_FD_WRITE), 0n, 0, OUT]);
      assert.equal(errno, wasiDefs.ERRNO_SUCCESS, `open ${name}`);
      return view().getUint32(OUT, true);
    },
    mkdir(name, dir = 3) {
      const [[pointer, length]] = paths(name);
      return call("path_create_directory", [dir, pointer, length]);
    },
    unlink(name, dir = 3) {
      const [[pointer, length]] = paths(name);
      return call("path_unlink_file", [dir, pointer, length]);
    },
    setSize(fd, size) { return call("fd_filestat_set_size", [fd, BigInt(size)]); },
    allocate(fd, offset, length) { return call("fd_allocate", [fd, BigInt(offset), BigInt(length)]); },
    write(fd, mebibytes, extra = 0) { return call("fd_write", [fd, TABLE, iovecs(mebibytes, extra), OUT]); },
    pwrite(fd, offset, mebibytes, extra = 0) { return call("fd_pwrite", [fd, TABLE, iovecs(mebibytes, extra), BigInt(offset), OUT]); },
    rename(from, to, { fromDir = 3, toDir = 3 } = {}) {
      const [[fromPointer, fromLength], [toPointer, toLength]] = paths(from, to);
      return call("path_rename", [fromDir, fromPointer, fromLength, toDir, toPointer, toLength]);
    },
    link(from, to, { fromDir = 3, toDir = 3 } = {}) {
      const [[fromPointer, fromLength], [toPointer, toLength]] = paths(from, to);
      return call("path_link", [fromDir, 0, fromPointer, fromLength, toDir, toPointer, toLength]);
    },
    exit(code) { call("proc_exit", [code]); },
  };
}

function run(fileLimits, files = { "target/.keep": new Uint8Array() }) {
  return runWasiTool({ moduleBytes: new Uint8Array([0]), args: ["tool"], files, fileLimits, timeoutMs: 10_000 });
}

test("a per-path file limit bounds writes, resizes, renames and links while the tool runs", async (t) => {
  const errors = [];
  installFakeWorker(t, (guest) => {
    const record = (label, actual, expected) => { if (actual !== expected) errors.push(`${label}: errno ${actual}, expected ${expected}`); };
    const output = guest.open("target/main.wasm");
    record("resize past the limit", guest.setSize(output, MODULE_LIMIT + 1), wasiDefs.ERRNO_FBIG);
    record("resize to the limit", guest.setSize(output, MODULE_LIMIT), wasiDefs.ERRNO_SUCCESS);
    record("shrink", guest.setSize(output, 0), wasiDefs.ERRNO_SUCCESS);
    record("write up to the limit", guest.write(output, 16), wasiDefs.ERRNO_SUCCESS);
    record("write one byte past the limit", guest.write(output, 0, 1), wasiDefs.ERRNO_FBIG);
    // Other files keep the host's general per-file limit.
    const other = guest.open("target/other.bin");
    record("unlimited sibling grows past the module limit", guest.write(other, 17), wasiDefs.ERRNO_SUCCESS);
    record("rename an oversized file onto the output", guest.rename("target/other.bin", "target/main.wasm"), wasiDefs.ERRNO_FBIG);
    record("link an oversized file onto the output", guest.link("target/other.bin", "target/main.wasm"), wasiDefs.ERRNO_FBIG);
    // The limit follows the file currently at the path, also through a descriptor opened elsewhere.
    const staged = guest.open("target/staged.tmp");
    record("write a small staged file", guest.write(staged, 1), wasiDefs.ERRNO_SUCCESS);
    record("rename the staged file onto the output", guest.rename("target/staged.tmp", "target/main.wasm"), wasiDefs.ERRNO_SUCCESS);
    record("grow the renamed output past the limit", guest.write(staged, 16), wasiDefs.ERRNO_FBIG);
    record("grow the renamed output to the limit", guest.write(staged, 15), wasiDefs.ERRNO_SUCCESS);
    guest.exit(0);
  });
  const result = await run({ "/target/main.wasm": MODULE_LIMIT });
  assert.deepEqual(errors, []);
  assert.equal(result.exitCode, 0);
  assert.equal(result.files["/target/main.wasm"].byteLength, MODULE_LIMIT);
  assert.equal(result.files["/target/other.bin"].byteLength, 17 * MIB);
  assert.equal("/target/staged.tmp" in result.files, false);
  assert.equal(result.stderr, `[host] /target/main.wasm exceeds its ${MODULE_LIMIT}-byte limit\n`, "one bounded host note");
});

test("a per-path file limit covers positional writes, preallocation and unnormalised paths", async (t) => {
  const errors = [];
  installFakeWorker(t, (guest) => {
    const record = (label, actual, expected) => { if (actual !== expected) errors.push(`${label}: errno ${actual}, expected ${expected}`); };
    const output = guest.open("target/main.wasm");
    record("positional write past the limit", guest.pwrite(output, MODULE_LIMIT, 0, 1), wasiDefs.ERRNO_FBIG);
    record("positional write ending at the limit", guest.pwrite(output, MODULE_LIMIT - MIB, 1), wasiDefs.ERRNO_SUCCESS);
    record("preallocation past the limit", guest.allocate(output, MODULE_LIMIT, 1), wasiDefs.ERRNO_FBIG);
    record("preallocation to the limit", guest.allocate(output, 0, MODULE_LIMIT), wasiDefs.ERRNO_SUCCESS);
    record("shrink", guest.setSize(output, 0), wasiDefs.ERRNO_SUCCESS);
    // Descriptors opened through a directory descriptor or an unnormalised path reach the same file.
    const target = guest.open("target", { directory: true });
    const dotted = guest.open("./main.wasm", { dir: target });
    const climbed = guest.open("target/x/../main.wasm");
    const doubled = guest.open("target//main.wasm");
    record("write through ./main.wasm past the limit", guest.write(dotted, 16, 1), wasiDefs.ERRNO_FBIG);
    record("write through x/../main.wasm past the limit", guest.write(climbed, 16, 1), wasiDefs.ERRNO_FBIG);
    record("resize through target//main.wasm past the limit", guest.setSize(doubled, MODULE_LIMIT + 1), wasiDefs.ERRNO_FBIG);
    const big = guest.open("big.bin");
    record("unlimited file grows past the module limit", guest.write(big, 17), wasiDefs.ERRNO_SUCCESS);
    record("rename onto ./main.wasm", guest.rename("big.bin", "./main.wasm", { toDir: target }), wasiDefs.ERRNO_FBIG);
    record("rename onto x/../main.wasm", guest.rename("big.bin", "target/x/../main.wasm"), wasiDefs.ERRNO_FBIG);
    record("rename onto target//main.wasm", guest.rename("./big.bin", "target//main.wasm"), wasiDefs.ERRNO_FBIG);
    record("link onto ./main.wasm", guest.link("big.bin", "./main.wasm", { toDir: target }), wasiDefs.ERRNO_FBIG);
    record("link onto x/../main.wasm", guest.link("big.bin", "target/x/../main.wasm"), wasiDefs.ERRNO_FBIG);
    // A directory moved over the output's parent must not carry an oversized output with it.
    record("create a staging directory", guest.mkdir("stage"), wasiDefs.ERRNO_SUCCESS);
    record("stage an oversized output", guest.rename("big.bin", "stage/main.wasm"), wasiDefs.ERRNO_SUCCESS);
    record("move the output directory away", guest.rename("target", "old"), wasiDefs.ERRNO_SUCCESS);
    record("move the staging directory over the output's parent", guest.rename("stage", "target"), wasiDefs.ERRNO_FBIG);
    // A descriptor for a directory that was later moved into place resolves where the shim puts files.
    record("create a build directory", guest.mkdir("build"), wasiDefs.ERRNO_SUCCESS);
    const build = guest.open("build", { directory: true });
    record("move the empty build directory into place", guest.rename("build", "target"), wasiDefs.ERRNO_SUCCESS);
    record("rename through the moved directory descriptor", guest.rename("stage/main.wasm", "main.wasm", { toDir: build }), wasiDefs.ERRNO_FBIG);
    guest.exit(0);
  });
  const result = await run({ "/target/main.wasm": MODULE_LIMIT });
  assert.deepEqual(errors, []);
  assert.equal(result.exitCode, 0);
  assert.equal("/target/main.wasm" in result.files, false, "no oversized file reached the output path");
  assert.equal(result.files["/old/main.wasm"].byteLength, 0);
  assert.equal(result.files["/stage/main.wasm"].byteLength, 17 * MIB);
  assert.equal(result.stderr, `[host] /target/main.wasm exceeds its ${MODULE_LIMIT}-byte limit\n`, "one bounded host note");
});

test("a linker-style staged output renames onto the limited path only when it fits", async (t) => {
  const errors = [];
  installFakeWorker(t, (guest) => {
    const record = (label, actual, expected) => { if (actual !== expected) errors.push(`${label}: errno ${actual}, expected ${expected}`); };
    // LLVM's FileOutputBuffer sizes a "<output>.tmp%%%%%%%" sibling, fills it and renames it into place.
    const oversized = guest.open("target/main.wasm.tmp0000001");
    record("size an oversized staged output", guest.setSize(oversized, MODULE_LIMIT + 1), wasiDefs.ERRNO_SUCCESS);
    record("rename the oversized staged output", guest.rename("target/main.wasm.tmp0000001", "target/main.wasm"), wasiDefs.ERRNO_FBIG);
    record("discard the oversized staged output", guest.unlink("target/main.wasm.tmp0000001"), wasiDefs.ERRNO_SUCCESS);
    const fitting = guest.open("target/main.wasm.tmp0000002");
    record("size a fitting staged output", guest.setSize(fitting, MODULE_LIMIT), wasiDefs.ERRNO_SUCCESS);
    record("fill the fitting staged output", guest.pwrite(fitting, 0, 1), wasiDefs.ERRNO_SUCCESS);
    record("rename the fitting staged output", guest.rename("target/main.wasm.tmp0000002", "target/main.wasm"), wasiDefs.ERRNO_SUCCESS);
    record("grow the renamed output past the limit", guest.allocate(fitting, MODULE_LIMIT, 1), wasiDefs.ERRNO_FBIG);
    guest.exit(0);
  });
  const result = await run({ "/target/main.wasm": MODULE_LIMIT });
  assert.deepEqual(errors, []);
  assert.deepEqual(Object.keys(result.files).sort(), ["/target/.keep", "/target/main.wasm"]);
  assert.equal(result.files["/target/main.wasm"].byteLength, MODULE_LIMIT);
  assert.equal(result.stderr, `[host] /target/main.wasm exceeds its ${MODULE_LIMIT}-byte limit\n`, "one bounded host note");
});

test("without file limits the general per-file bound still applies", async (t) => {
  let errno;
  installFakeWorker(t, (guest) => {
    const output = guest.open("target/main.wasm");
    errno = [guest.write(output, 17), guest.setSize(output, 256 * MIB + 1)];
    guest.exit(0);
  });
  const result = await run(undefined);
  assert.deepEqual(errno, [wasiDefs.ERRNO_SUCCESS, wasiDefs.ERRNO_FBIG]);
  assert.equal(result.files["/target/main.wasm"].byteLength, 17 * MIB);
  assert.equal(result.stderr, "");
});

test("malformed file limits and oversized limited inputs are rejected before a worker starts", async (t) => {
  const workers = installFakeWorker(t, (guest) => guest.exit(0));
  for (const [limits, pattern] of [
    [[["/target/main.wasm", 1]], /fileLimits must map virtual file paths to byte limits/],
    [null, /fileLimits must map virtual file paths to byte limits/],
    [{ "/target/main.wasm": -1 }, /file limit for \/target\/main\.wasm must be an integer from 0 to 268435456/],
    [{ "/target/main.wasm": 1.5 }, /must be an integer/],
    [{ "/target/main.wasm": 256 * MIB + 1 }, /must be an integer/],
    [{ "/target/../main.wasm": 1 }, /unsafe virtual file path/],
    [new Map([["target/main.wasm", 1], ["/target/main.wasm", 2]]), /duplicate file limit/],
  ]) {
    await assert.rejects(run(limits), pattern, JSON.stringify(limits instanceof Map ? [...limits] : limits));
  }
  await assert.rejects(run({ "/target/main.wasm": 3 }, { "target/main.wasm": new Uint8Array(4) }), /file target\/main\.wasm exceeds its 3-byte limit/);
  assert.equal(workers.length, 0);
});
