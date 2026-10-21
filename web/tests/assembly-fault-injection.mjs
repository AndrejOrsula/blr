// Deterministic filesystem fault injection for assembly tests, loaded with `node --import`.
// It patches the `node:fs/promises` bindings the builder imports, so tests can replace a pinned
// source after the builder has hashed it, or SIGKILL the builder before a chosen filesystem
// mutation: the BLR_FAULT_KILL_AT-th one, or the first named BLR_FAULT_KILL_BEFORE (for example
// `rename`), counted once BLR_FAULT_ARM_SUFFIX is written. Every injected event is appended to
// BLR_FAULT_LOG for the test to assert on.
import fs from 'node:fs';
import { syncBuiltinESMExports } from 'node:module';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const promises = fs.promises;
const log = process.env.BLR_FAULT_LOG;
const replacePath = process.env.BLR_FAULT_REPLACE_PATH && path.resolve(process.env.BLR_FAULT_REPLACE_PATH);
const replacementPath = process.env.BLR_FAULT_REPLACEMENT_PATH && path.resolve(process.env.BLR_FAULT_REPLACEMENT_PATH);
const armSuffix = process.env.BLR_FAULT_ARM_SUFFIX;
const killAt = process.env.BLR_FAULT_KILL_AT === undefined ? undefined : Number(process.env.BLR_FAULT_KILL_AT);
const killBefore = process.env.BLR_FAULT_KILL_BEFORE;
if (!log) throw new Error('BLR_FAULT_LOG is required');
if (Boolean(replacePath) !== Boolean(replacementPath)) throw new Error('replacement needs both paths');
if (killAt !== undefined && killBefore !== undefined) throw new Error('choose one of BLR_FAULT_KILL_AT and BLR_FAULT_KILL_BEFORE');
if (killAt !== undefined && (!Number.isSafeInteger(killAt) || killAt < 1 || !armSuffix)) throw new Error('kill needs a positive BLR_FAULT_KILL_AT and BLR_FAULT_ARM_SUFFIX');
if (killBefore !== undefined && (!killBefore || !armSuffix)) throw new Error('kill needs a mutation name in BLR_FAULT_KILL_BEFORE and BLR_FAULT_ARM_SUFFIX');

function record(line) {
  fs.appendFileSync(log, `${line}\n`);
}

let replaced = false;
function replaceSource(trigger) {
  if (replaced) return;
  replaced = true;
  // rename() swaps the directory entry, like an editor or checkout replacing the file.
  fs.renameSync(replacementPath, replacePath);
  record(`replaced ${replacePath} after ${trigger}`);
}

function samePath(value, expected) {
  return expected && (typeof value === 'string' || value instanceof URL) && path.resolve(value instanceof URL ? fileURLToPath(value) : value) === expected;
}

let armed = false;
let mutations = 0;
function beforeMutation(name, target) {
  if (!armed || (killAt === undefined && killBefore === undefined)) return;
  mutations += 1;
  record(`mutation ${mutations} ${name} ${String(target)}`);
  if (mutations === killAt || name === killBefore) {
    record(`killed before mutation ${mutations}`);
    process.kill(process.pid, 'SIGKILL');
  }
}

function writesFile(flags) {
  if (typeof flags === 'number') return (flags & (fs.constants.O_WRONLY | fs.constants.O_RDWR | fs.constants.O_CREAT)) !== 0;
  return typeof flags === 'string' && /[wa+]/.test(flags);
}

const original = {};
for (const name of ['appendFile', 'copyFile', 'cp', 'link', 'mkdir', 'open', 'readFile', 'rename', 'rm', 'rmdir', 'symlink', 'truncate', 'unlink', 'writeFile']) {
  original[name] = promises[name];
}

for (const name of ['appendFile', 'copyFile', 'cp', 'link', 'mkdir', 'rename', 'rm', 'rmdir', 'symlink', 'truncate', 'unlink']) {
  promises[name] = async function patched(target, ...rest) {
    beforeMutation(name, target);
    return original[name].call(this, target, ...rest);
  };
}

promises.writeFile = async function writeFile(target, data, options) {
  beforeMutation('writeFile', target);
  const result = await original.writeFile.call(this, target, data, options);
  if (!armed && armSuffix && typeof target === 'string' && target.endsWith(armSuffix)) {
    armed = true;
    record(`armed after writeFile ${target}`);
  }
  return result;
};

promises.readFile = async function readFile(target, ...rest) {
  if (replacePath && samePath(target, replacePath)) replaceSource('readFile');
  return original.readFile.call(this, target, ...rest);
};

promises.open = async function open(target, flags, ...rest) {
  if (writesFile(flags)) beforeMutation('open', target);
  const handle = await original.open.call(this, target, flags, ...rest);
  if (replacePath && samePath(target, replacePath)) {
    const close = handle.close.bind(handle);
    handle.close = async () => {
      await close();
      replaceSource('FileHandle.close');
    };
  }
  return handle;
};

syncBuiltinESMExports();
record('fault injection loaded');
