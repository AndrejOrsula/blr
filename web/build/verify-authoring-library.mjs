#!/usr/bin/env node
// Guest-compiler gate for the private browser authoring library.
//
// `build_authoring_library.mjs --check` verifies the committed receipt, source hashes and compiler
// pins without compiling. This gate also runs the builder's real build, which compiles the shared
// `domain` sources with the exact pinned in-browser rustc 1.83.0-dev for wasm32-wasip1 (edition
// 2021) and links and runs a separate consumer probe, into a fresh scratch directory. The committed
// library and receipt must then be byte-identical to the rebuilt outputs. The gate never writes the
// committed outputs and fails if the builder changes them.
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { lstat, mkdtemp, readFile, realpath, rm } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from './lib.mjs';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const builder = path.join(repoRoot, 'web/guest/tools/build_authoring_library.mjs');
const committedRoot = path.join(repoRoot, 'web/guest');
const libraryName = 'libblr.rlib';
const receiptName = 'libblr.build.json';
const outputs = [libraryName, receiptName];
const toolchainVersion = 'rustc 1.83.0-dev';
const target = 'wasm32-wasip1';
const edition = '--edition=2021';
const allowedOptions = new Set(['compiler-cache', 'node-modules', 'chrome-executable']);
const builderTimeoutMs = 20 * 60 * 1000;
const builderMaxBuffer = 16 * 1024 * 1024;

function sha256(bytes) {
  return createHash('sha256').update(bytes).digest('hex');
}

function options(argv) {
  const parsed = parseArgs(argv, ['compiler-cache', 'node-modules']);
  for (const name of Object.keys(parsed)) {
    if (!allowedOptions.has(name)) throw new Error(`unknown argument: --${name}`);
  }
  const builderArgs = ['--compiler-cache', path.resolve(parsed['compiler-cache']),
    '--node-modules', path.resolve(parsed['node-modules'])];
  if (parsed['chrome-executable']) builderArgs.push('--chrome-executable', path.resolve(parsed['chrome-executable']));
  return builderArgs;
}

function runBuilder(args) {
  process.stdout.write(`\n+ node ${path.relative(repoRoot, builder)} ${args.join(' ')}\n`);
  // The builder lets PLAYWRIGHT_MODULE override --node-modules; keep the explicit option authoritative.
  const env = { ...process.env };
  delete env.PLAYWRIGHT_MODULE;
  const result = spawnSync(process.execPath, [builder, ...args], {
    cwd: repoRoot,
    env,
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'inherit'],
    // SIGTERM lets Playwright close the browser it launched before the builder exits.
    timeout: builderTimeoutMs,
    killSignal: 'SIGTERM',
    maxBuffer: builderMaxBuffer,
  });
  if (result.stdout) process.stdout.write(result.stdout);
  if (result.error) return { ok: false, stdout: result.stdout ?? '', reason: result.error.message };
  if (result.status !== 0) {
    return { ok: false, stdout: result.stdout ?? '', reason: `exit ${result.status ?? `signal ${result.signal}`}` };
  }
  return { ok: true, stdout: result.stdout ?? '' };
}

async function fingerprint(directory, label) {
  const result = new Map();
  for (const name of outputs) {
    const filename = path.join(directory, name);
    let stat;
    try {
      stat = await lstat(filename);
    } catch (error) {
      if (error.code === 'ENOENT') throw new Error(`${label}${name} is missing`);
      throw error;
    }
    if (!stat.isFile()) throw new Error(`${label}${name} is not a regular file`);
    const bytes = await readFile(filename);
    result.set(name, { bytes, sha256: sha256(bytes) });
  }
  return result;
}

function describe({ bytes, sha256: digest }) {
  return `${bytes.byteLength} bytes sha256:${digest}`;
}

function verifyBuilderReport(stdout, rebuilt) {
  const library = rebuilt.get(libraryName);
  const built = [...stdout.matchAll(/^built libblr\.rlib: ([0-9]+) bytes sha256:([a-f0-9]{64})$/gm)];
  if (built.length !== 1 || Number(built[0][1]) !== library.bytes.byteLength || built[0][2] !== library.sha256) {
    return 'builder did not report exactly the rebuilt library it wrote';
  }
  const probe = /^consumer exit 0; guest exit 0; stdout ".*BLR_SCENE_COMMANDS .*BLR_PRIVATE_API_RLIB_MARKER.*"$/m;
  if (!probe.test(stdout)) return 'builder did not report a successful consumer probe';
  return undefined;
}

function verifyRebuiltReceipt(rebuilt) {
  let receipt;
  try {
    receipt = JSON.parse(rebuilt.get(receiptName).bytes.toString('utf8'));
  } catch (error) {
    return `rebuilt receipt is not JSON: ${error.message}`;
  }
  const args = Array.isArray(receipt.args) ? receipt.args : [];
  const targetIndex = args.indexOf('--target');
  if (receipt.compiler?.version !== toolchainVersion || receipt.compiler?.target !== target
    || targetIndex < 0 || args[targetIndex + 1] !== target || !args.includes(edition)) {
    return `rebuilt receipt does not record ${toolchainVersion}, --target ${target} and ${edition}`;
  }
  return undefined;
}

// The rebuild must land in the scratch directory itself: a symlinked `out` could write through
// to the committed outputs and compare them with themselves. A missing `out` is left to the
// output fingerprint, which reports the absent files.
async function redirectedOutput(directory, expected) {
  let info;
  try {
    info = await lstat(directory);
  } catch (error) {
    if (error.code === 'ENOENT') return false;
    throw error;
  }
  return !info.isDirectory() || info.isSymbolicLink() || await realpath(directory) !== expected;
}

async function assertAbsent(directory) {
  try {
    await lstat(directory);
  } catch (error) {
    if (error.code === 'ENOENT') return;
    throw error;
  }
  throw new Error(`scratch directory still exists after removal: ${directory}`);
}

async function main() {
  const builderArgs = options(process.argv.slice(2));
  const failures = [];
  const before = await fingerprint(committedRoot, 'committed web/guest/');
  const scratch = await mkdtemp(path.join(os.tmpdir(), 'blr-authoring-verify-'));
  let rebuilt;
  try {
    const out = path.join(scratch, 'out');
    const build = runBuilder([...builderArgs, '--out', out]);
    if (!build.ok) {
      failures.push(`pinned guest compiler build or consumer probe failed (${build.reason})`);
    } else if (await redirectedOutput(out, path.join(await realpath(scratch), 'out'))) {
      failures.push(`rebuild output ${out} is not a real directory inside the scratch root`);
    } else {
      rebuilt = await fingerprint(out, 'rebuilt ');
      const reportFailure = verifyBuilderReport(build.stdout, rebuilt);
      if (reportFailure) failures.push(reportFailure);
      const receiptFailure = verifyRebuiltReceipt(rebuilt);
      if (receiptFailure) failures.push(receiptFailure);
    }
  } finally {
    await rm(scratch, { recursive: true, force: true });
    await assertAbsent(scratch);
  }

  const after = await fingerprint(committedRoot, 'committed web/guest/');
  for (const name of outputs) {
    if (!after.get(name).bytes.equals(before.get(name).bytes)) failures.push(`builder modified committed web/guest/${name}`);
  }
  const check = runBuilder(['--check']);
  if (!check.ok) failures.push(`committed receipt, source or compiler pin check failed (${check.reason})`);
  if (rebuilt) {
    for (const name of outputs) {
      const committed = before.get(name);
      const fresh = rebuilt.get(name);
      if (!fresh.bytes.equals(committed.bytes)) {
        failures.push(`web/guest/${name} differs from the pinned guest compiler rebuild: committed ${describe(committed)}, rebuilt ${describe(fresh)}`);
      }
    }
  }
  if (failures.length > 0) throw new Error(failures.join('\n'));
  process.stdout.write(`\nguest compiler gate: PASS (${toolchainVersion}, ${target}, ${edition}; `
    + `web/guest/${libraryName} ${describe(before.get(libraryName))}; `
    + `web/guest/${receiptName} ${describe(before.get(receiptName))})\n`);
}

main().catch((error) => {
  process.stderr.write(`guest compiler gate: FAIL\n${error.message}\n`);
  process.exitCode = 1;
});
