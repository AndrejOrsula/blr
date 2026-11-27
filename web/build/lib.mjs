import { createHash, randomBytes } from 'node:crypto';
import { createReadStream } from 'node:fs';
import { createGunzip } from 'node:zlib';
import { constants as fsConstants } from 'node:fs';
import {
  link, lstat, mkdir, open, readFile, readdir, readlink, realpath, rename, rm, rmdir, stat, unlink, writeFile,
} from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';

export const MAX_ARTIFACT_FILE = 100 * 1024 * 1024;
export const DOWNLOAD_TIMEOUT_MS = 5 * 60 * 1000;
export const MAX_AUTHORING_LIBRARY = 16 * 1024 * 1024;
export const DETERMINISTIC_GZIP_FIELDS = Object.freeze([
  'tool', 'node_version', 'zlib_version', 'level', 'mtime', 'command', 'raw_sha256', 'gzip_sha256',
]);

export function hasDeterministicGzipSettings(compression, rawSha256, gzipSha256) {
  return Boolean(compression && typeof compression === 'object'
    && compression.tool === 'node' && compression.level === 9 && compression.mtime === 0
    && compression.command === 'node zlib.gzipSync(level=9,mtime=0)'
    && compression.raw_sha256 === rawSha256 && compression.gzip_sha256 === gzipSha256);
}

export function sameKeys(value, expected) {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
    && JSON.stringify(Object.keys(value).sort()) === JSON.stringify([...expected].sort());
}

export function validateGuiCompressionPin(compression, rawSha256, gzipSha256) {
  if (!sameKeys(compression, DETERMINISTIC_GZIP_FIELDS)
    || typeof compression.node_version !== 'string' || !compression.node_version
    || typeof compression.zlib_version !== 'string' || !compression.zlib_version
    || !hasDeterministicGzipSettings(compression, rawSha256, gzipSha256)) {
    throw new Error('GUI deterministic gzip receipt pin is missing or malformed');
  }
}

export function compareText(left, right) { return left < right ? -1 : left > right ? 1 : 0; }

const PRIVATE_PATH_PARTS = new Set(['.git', 'buildscripts', 'build', 'target', 'node_modules', 'docs', 'maps', 'libsource', '__pycache__']);
const PRIVATE_PATH_SUFFIXES = new Set(['.map', '.pyc', '.rs', '.rlib', '.rmeta', '.crate', '.o', '.a']);
const PRIVATE_PATH_NAMES = new Set([
  'cargo.toml', 'cargo.lock', 'build.rs', 'build.sh', 'build.ps1', 'build.bat',
  'makefile', 'dockerfile', '.gitignore', '.gitmodules', '.gitattributes',
]);

function privatePath(relative) {
  const parts = relative.split('/').map((part) => part.toLowerCase());
  return parts.some((part) => PRIVATE_PATH_PARTS.has(part) || PRIVATE_PATH_NAMES.has(part))
    || PRIVATE_PATH_SUFFIXES.has(path.posix.extname(relative).toLowerCase());
}

export function validatePublicArtifactPath(target, entry = {}) {
  safeRelative(target);
  const publicHelper = entry.publicHelper === true && target === 'blr_demo.rs';
  const publicAuthoringLibrary = entry.publicAuthoringLibrary === true && target === 'libblr.rlib';
  if (privatePath(target) && !publicHelper && !publicAuthoringLibrary) {
    throw new Error(`private artifact path rejected: ${target}`);
  }
}

export function validatePublicSourcePath(relative, entry = {}) {
  safeRelative(relative);
  const publicHelper = entry.publicHelper === true && relative === 'blr_demo.rs';
  const publicAuthoringLibrary = entry.publicAuthoringLibrary === true && relative === 'libblr.rlib';
  if (privatePath(relative) && !publicHelper && !publicAuthoringLibrary) {
    throw new Error(`private source path rejected: ${relative}`);
  }
}

export function validateAuthoringLibraryEntry(entry) {
  if (entry.publicAuthoringLibrary !== true) {
    if (entry.target === 'libblr.rlib' || entry.source === 'guest:libblr.rlib') {
      throw new Error('authoring library entry requires publicAuthoringLibrary: true');
    }
    return false;
  }
  if (entry.source !== 'guest:libblr.rlib' || entry.target !== 'libblr.rlib' || entry.publicHelper === true) {
    throw new Error('public authoring library must use guest:libblr.rlib as source and target');
  }
  return true;
}

export function validateAuthoringLibraryPin(pin, label = 'libblr.rlib') {
  if (!pin || !Number.isSafeInteger(pin.size) || pin.size <= 0 || pin.size > MAX_AUTHORING_LIBRARY
    || !/^[a-f0-9]{64}$/.test(pin.sha256 ?? '')) {
    throw new Error(`invalid authoring library pin: ${label}`);
  }
}

export async function readPinnedAuthoringLibrary(file, pin, label = file) {
  validateAuthoringLibraryPin(pin, label);
  let handle;
  try {
    // O_NONBLOCK keeps a substituted FIFO from blocking open(); the descriptor check below rejects it.
    handle = await open(file, fsConstants.O_RDONLY | (fsConstants.O_NOFOLLOW ?? 0) | (fsConstants.O_NONBLOCK ?? 0));
  } catch (error) {
    if (error.code === 'ELOOP') throw new Error(`not a regular file: ${label}`);
    throw error;
  }
  try {
    const before = await handle.stat();
    if (!before.isFile()) throw new Error(`not a regular file: ${label}`);
    if (before.size > MAX_AUTHORING_LIBRARY) {
      throw new Error(`authoring library exceeds ${MAX_AUTHORING_LIBRARY}-byte limit: ${label}`);
    }
    if (before.size !== pin.size) throw new Error(`pin mismatch: ${label}; expected ${pin.size} bytes, got ${before.size}`);
    const hash = createHash('sha256');
    const chunks = [];
    const chunk = Buffer.alloc(64 * 1024);
    let size = 0;
    while (true) {
      const { bytesRead } = await handle.read(chunk, 0, chunk.length, null);
      if (bytesRead === 0) break;
      size += bytesRead;
      if (size > MAX_AUTHORING_LIBRARY || size > pin.size) {
        throw new Error(`authoring library exceeds pinned size: ${label}`);
      }
      const bytes = Buffer.from(chunk.subarray(0, bytesRead));
      chunks.push(bytes);
      hash.update(bytes);
    }
    const sha256 = hash.digest('hex');
    const after = await handle.stat();
    if (size !== pin.size || after.size !== size || sha256 !== pin.sha256) {
      throw new Error(`pin mismatch: ${label}; expected ${pin.size}/${pin.sha256}, got ${size}/${sha256}`);
    }
    return { bytes: Buffer.concat(chunks, size), size, sha256 };
  } finally {
    await handle.close();
  }
}

function readWasmU32(bytes, cursor, end, label) {
  let value = 0;
  let shift = 0;
  for (let count = 0; count < 5; count += 1) {
    if (cursor >= end) throw new Error(`truncated WebAssembly section length: ${label}`);
    const byte = bytes[cursor++];
    if (count === 4 && byte > 0x0f) throw new Error(`invalid WebAssembly section length: ${label}`);
    value += (byte & 0x7f) * (2 ** shift);
    if ((byte & 0x80) === 0) return { value, cursor };
    shift += 7;
  }
  throw new Error(`invalid WebAssembly section length: ${label}`);
}

function verifyWasmRelocatable(bytes, label, { metadata = false } = {}) {
  const wasmMagic = Buffer.from([0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00]);
  if (bytes.length < wasmMagic.length || !bytes.subarray(0, wasmMagic.length).equals(wasmMagic)) {
    throw new Error(`authoring library member has invalid WebAssembly header: ${label}`);
  }
  let cursor = wasmMagic.length;
  let linkingSections = 0;
  let metadataSections = 0;
  let relocationSections = 0;
  while (cursor < bytes.length) {
    const sectionId = bytes[cursor++];
    if (sectionId > 13) throw new Error(`invalid WebAssembly section id: ${label}`);
    const sectionLength = readWasmU32(bytes, cursor, bytes.length, label);
    cursor = sectionLength.cursor;
    const sectionEnd = cursor + sectionLength.value;
    if (!Number.isSafeInteger(sectionEnd) || sectionEnd > bytes.length) {
      throw new Error(`WebAssembly section exceeds authoring library member: ${label}`);
    }
    if (sectionId === 0) {
      const nameLength = readWasmU32(bytes, cursor, sectionEnd, label);
      const nameStart = nameLength.cursor;
      const nameEnd = nameStart + nameLength.value;
      if (!Number.isSafeInteger(nameEnd) || nameEnd > sectionEnd) {
        throw new Error(`WebAssembly custom section name exceeds authoring library member: ${label}`);
      }
      let name;
      try { name = new TextDecoder('utf-8', { fatal: true }).decode(bytes.subarray(nameStart, nameEnd)); }
      catch { throw new Error(`invalid UTF-8 WebAssembly custom section name: ${label}`); }
      if (name === 'linking') {
        const version = readWasmU32(bytes, nameEnd, sectionEnd, label);
        if (version.value !== 2) {
          throw new Error(`unsupported WebAssembly linking section: ${label}`);
        }
        linkingSections += 1;
      } else if (name === '.rmeta') metadataSections += 1;
      else if (name.startsWith('reloc.')) relocationSections += 1;
    }
    cursor = sectionEnd;
  }
  if (cursor !== bytes.length || linkingSections !== 1
    || (metadata ? metadataSections !== 1 || relocationSections !== 0 : metadataSections !== 0 || relocationSections === 0)) {
    throw new Error(`authoring library member has invalid relocatable WebAssembly sections: ${label}`);
  }
  if (!WebAssembly.validate(bytes)) throw new Error(`invalid WebAssembly module structure: ${label}`);
}

function parseArchiveSymbolTable(bytes, start, end, label, width) {
  if (end - start < width) throw new Error(`truncated authoring library symbol table: ${label}`);
  const countBig = width === 4 ? BigInt(bytes.readUInt32BE(start)) : bytes.readBigUInt64BE(start);
  if (countBig > BigInt(Number.MAX_SAFE_INTEGER)) throw new Error(`oversized authoring library symbol table: ${label}`);
  const count = Number(countBig);
  const namesStart = start + width + count * width;
  if (!Number.isSafeInteger(namesStart) || namesStart >= end) throw new Error(`truncated authoring library symbol table: ${label}`);
  const offsets = [];
  for (let index = 0; index < count; index += 1) {
    const position = start + width + index * width;
    const value = width === 4 ? BigInt(bytes.readUInt32BE(position)) : bytes.readBigUInt64BE(position);
    if (value > BigInt(Number.MAX_SAFE_INTEGER)) throw new Error(`invalid authoring library symbol offset: ${label}`);
    offsets.push(Number(value));
  }
  let cursor = namesStart;
  for (let index = 0; index < count; index += 1) {
    const endName = bytes.indexOf(0, cursor);
    if (endName < cursor || endName >= end) throw new Error(`truncated authoring library symbol name: ${label}`);
    const name = bytes.toString('ascii', cursor, endName);
    if (!name || !/^[\x20-\x7e]+$/.test(name)) throw new Error(`invalid authoring library symbol name: ${label}`);
    cursor = endName + 1;
  }
  if (cursor + 1 !== end || bytes[cursor] !== 0) throw new Error(`invalid authoring library symbol table terminator: ${label}`);
  return offsets;
}

function parseArchiveLongNames(bytes, start, end, label) {
  const names = new Map();
  let cursor = start;
  while (cursor < end) {
    const terminator = bytes.indexOf(Buffer.from('/\n'), cursor);
    if (terminator < cursor || terminator + 2 > end) throw new Error(`malformed authoring library long-name table: ${label}`);
    const name = bytes.toString('ascii', cursor, terminator);
    if (!/^libblr\.blr\.[a-f0-9]{16}-cgu\.\d+\.rcgu\.o$/.test(name)) {
      throw new Error(`unexpected authoring library long member name: ${label}`);
    }
    names.set(cursor - start, name);
    cursor = terminator + 2;
  }
  if (cursor !== end || names.size === 0) throw new Error(`empty authoring library long-name table: ${label}`);
  return names;
}

export function verifyWasmRlib(bytes, label = 'libblr.rlib') {
  const archiveMagic = Buffer.from('!<arch>\n');
  if (Buffer.isBuffer(bytes) && bytes.length > MAX_AUTHORING_LIBRARY) {
    throw new Error(`authoring library exceeds ${MAX_AUTHORING_LIBRARY}-byte limit: ${label}`);
  }
  if (!Buffer.isBuffer(bytes) || bytes.length < archiveMagic.length || !bytes.subarray(0, archiveMagic.length).equals(archiveMagic)) {
    throw new Error(`authoring library is not an ar archive: ${label}`);
  }
  let offset = archiveMagic.length;
  const members = [];
  let longNames;
  let symbolOffsets;
  while (offset < bytes.length) {
    if (offset + 60 > bytes.length || bytes.toString('ascii', offset + 58, offset + 60) !== '`\n') {
      throw new Error(`malformed authoring library archive member: ${label}`);
    }
    const memberOffset = offset;
    const rawName = bytes.toString('ascii', offset, offset + 16).trimEnd();
    const sizeText = bytes.toString('ascii', offset + 48, offset + 58).trim();
    if (!/^\d+$/.test(sizeText)) throw new Error(`malformed authoring library member size: ${label}`);
    const memberSize = Number(sizeText);
    const bodyStart = offset + 60;
    const bodyEnd = bodyStart + memberSize;
    if (!Number.isSafeInteger(memberSize) || bodyEnd > bytes.length) throw new Error(`truncated authoring library archive: ${label}`);
    let name;
    if (rawName === '/' || rawName === '/SYM64/') {
      if (symbolOffsets) throw new Error(`duplicate authoring library symbol table: ${label}`);
      symbolOffsets = parseArchiveSymbolTable(bytes, bodyStart, bodyEnd, label, rawName === '/' ? 4 : 8);
      name = rawName;
    } else if (rawName === '//') {
      if (longNames) throw new Error(`duplicate authoring library long-name table: ${label}`);
      longNames = parseArchiveLongNames(bytes, bodyStart, bodyEnd, label);
      name = rawName;
    } else if (/^\/\d+$/.test(rawName)) {
      const longNameOffset = Number(rawName.slice(1));
      name = longNames?.get(longNameOffset);
      if (!name) throw new Error(`unresolved authoring library long member name: ${label}`);
    } else if (rawName.endsWith('/')) name = rawName.slice(0, -1);
    else throw new Error(`unknown authoring library archive member name: ${label}`);
    members.push({ name, offset: memberOffset, start: bodyStart, end: bodyEnd });
    offset = bodyEnd + (memberSize % 2);
    if (memberSize % 2 && bytes[bodyEnd] !== 0x0a) throw new Error(`invalid authoring library archive padding: ${label}`);
  }
  const objectPattern = /^libblr\.blr\.[a-f0-9]{16}-cgu\.\d+\.rcgu\.o$/;
  const objects = members.filter((member) => objectPattern.test(member.name));
  const metadata = members.filter((member) => member.name === 'lib.rmeta');
  if (offset !== bytes.length || !symbolOffsets || !longNames || metadata.length !== 1 || objects.length === 0
    || members.length !== objects.length + 3 || members[0].name !== '/' && members[0].name !== '/SYM64/'
    || members[1].name !== '//' || members[2].name !== 'lib.rmeta') {
    throw new Error(`authoring library archive has an unexpected Rust rlib inventory: ${label}`);
  }
  const objectOffsets = new Set(objects.map((member) => member.offset));
  if (symbolOffsets.length === 0 || symbolOffsets.some((symbolOffset) => !objectOffsets.has(symbolOffset))) {
    throw new Error(`authoring library symbol table does not reference its object members: ${label}`);
  }
  for (const member of metadata) verifyWasmRelocatable(bytes.subarray(member.start, member.end), label, { metadata: true });
  for (const member of objects) verifyWasmRelocatable(bytes.subarray(member.start, member.end), label);
  return { members: members.length, wasmObjects: objects.length, metadata: metadata.length };
}

function requireArgs(args, names) {
  for (const name of names) if (!args[name]) throw new Error(`missing --${name}`);
}

export function parseArgs(argv, required = []) {
  const result = {};
  for (let i = 0; i < argv.length; i += 1) {
    const key = argv[i];
    if (!key.startsWith('--') || i + 1 >= argv.length || argv[i + 1].startsWith('--')) {
      throw new Error(`invalid argument: ${key}`);
    }
    const name = key.slice(2);
    if (Object.hasOwn(result, name)) throw new Error(`duplicate argument: ${key}`);
    result[name] = argv[++i];
  }
  requireArgs(result, required);
  return result;
}

// With --web-root, the lock must resolve inside that directory.
export async function parseWebLayoutArgs(argv, required = []) {
  const args = parseArgs(argv);
  const individual = ['lock', ...SOURCE_KINDS.map((kind) => `${kind}-root`)];
  if (!Object.hasOwn(args, 'web-root')) {
    requireArgs(args, [...individual, ...required]);
    args.lock = path.resolve(args.lock);
    return args;
  }

  if (!args['web-root']) throw new Error('empty --web-root');
  const mixed = individual.find((name) => Object.hasOwn(args, name));
  if (mixed) throw new Error(`--web-root cannot be combined with --${mixed}`);
  requireArgs(args, required);
  const root = await assertRealDirectory(args['web-root'], 'web root');
  args.lock = await assertNoSymlinkPath(root, 'assets.lock.json');
  for (const kind of SOURCE_KINDS) args[`${kind}-root`] = path.join(root, kind);
  return args;
}

export function safeRelative(value) {
  if (typeof value !== 'string' || value.length === 0 || value.includes('\\') || value.includes('\0')) {
    throw new Error(`invalid relative path: ${String(value)}`);
  }
  const parts = value.split('/');
  if (parts.some((part) => part === '' || part === '.' || part === '..') || path.posix.isAbsolute(value)) {
    throw new Error(`unsafe relative path: ${value}`);
  }
  return value;
}

/** Source roots a lock entry may name as `<kind>:<relative path>`. */
export const SOURCE_KINDS = Object.freeze(['site', 'guest', 'protocol', 'notices']);

/**
 * Parses a lock entry's maintained-source selector. Exactly one colon separates a known kind
 * from a safe relative path; assembly and lock verification share this grammar.
 */
export function parseSourceSelector(value) {
  const parts = typeof value === 'string' ? value.split(':') : [];
  if (parts.length !== 2 || !SOURCE_KINDS.includes(parts[0])) throw new Error(`unknown source selector: ${String(value)}`);
  return { kind: parts[0], relative: safeRelative(parts[1]) };
}

export async function digestFile(file) {
  const hash = createHash('sha256');
  let size = 0;
  for await (const chunk of createReadStream(file)) {
    size += chunk.length;
    hash.update(chunk);
  }
  return { size, sha256: hash.digest('hex') };
}

// Read and hash through one descriptor so callers write the exact bytes that passed verification.
export async function readPinnedFile(file, pin, label = file) {
  if (!pin || !Number.isSafeInteger(pin.size) || pin.size < 0 || !/^[a-f0-9]{64}$/.test(pin.sha256 ?? '')) {
    throw new Error(`invalid pin: ${label}`);
  }
  let handle;
  try {
    // O_NONBLOCK keeps a substituted FIFO from blocking open(); it does not affect regular files.
    handle = await open(file, fsConstants.O_RDONLY | (fsConstants.O_NOFOLLOW ?? 0) | (fsConstants.O_NONBLOCK ?? 0));
  } catch (error) {
    if (error.code === 'ELOOP') throw new Error(`not a regular file: ${label}`);
    throw error;
  }
  try {
    const info = await handle.stat();
    if (!info.isFile()) throw new Error(`not a regular file: ${label}`);
    if (info.size !== pin.size) throw new Error(`pin mismatch: ${label}; expected ${pin.size}/${pin.sha256}, got ${info.size} bytes`);
    const bytes = Buffer.alloc(pin.size);
    let size = 0;
    while (size < pin.size) {
      const { bytesRead } = await handle.read(bytes, size, pin.size - size, null);
      if (bytesRead === 0) break;
      size += bytesRead;
    }
    const longer = size === pin.size && (await handle.read(Buffer.alloc(1), 0, 1, null)).bytesRead !== 0;
    const sha256 = createHash('sha256').update(bytes.subarray(0, size)).digest('hex');
    if (longer || size !== pin.size || sha256 !== pin.sha256) {
      const actual = longer ? `more than ${pin.size} bytes` : `${size}/${sha256}`;
      throw new Error(`pin mismatch: ${label}; expected ${pin.size}/${pin.sha256}, got ${actual}`);
    }
    return { bytes, size, sha256 };
  } finally {
    await handle.close();
  }
}

export async function verifyFile(file, pin, label = file) {
  const info = await lstat(file);
  if (!info.isFile() || info.isSymbolicLink()) throw new Error(`not a regular file: ${label}`);
  const actual = await digestFile(file);
  if (actual.size !== pin.size || actual.sha256 !== pin.sha256) {
    throw new Error(`pin mismatch: ${label}; expected ${pin.size}/${pin.sha256}, got ${actual.size}/${actual.sha256}`);
  }
  return actual;
}

export async function verifyGzipExpansion(gzipFile, rawPin, label = gzipFile) {
  const hash = createHash('sha256');
  let size = 0;
  const compressed = createReadStream(gzipFile);
  const decoded = compressed.pipe(createGunzip());
  for await (const chunk of decoded) {
    size += chunk.length;
    if (size > rawPin.size || size > 200 * 1024 * 1024) {
      compressed.destroy();
      decoded.destroy();
      throw new Error(`gzip expansion exceeds pinned size: ${label}`);
    }
    hash.update(chunk);
  }
  const sha256 = hash.digest('hex');
  if (size !== rawPin.size || sha256 !== rawPin.sha256) {
    throw new Error(`gzip expansion pin mismatch: ${label}; expected ${rawPin.size}/${rawPin.sha256}, got ${size}/${sha256}`);
  }
  return { size, sha256 };
}

export async function assertNoSymlinkPath(root, relative) {
  safeRelative(relative);
  const absoluteRoot = await realpath(root);
  let current = absoluteRoot;
  for (const part of relative.split('/')) {
    current = path.join(current, part);
    const entry = await lstat(current);
    if (entry.isSymbolicLink()) throw new Error(`symlink path rejected: ${relative}`);
  }
  const resolved = await realpath(current);
  if (resolved !== current) throw new Error(`path alias rejected: ${relative}`);
  return current;
}

export async function assertRealDirectory(root, label = root) {
  const absolute = path.resolve(root);
  const info = await lstat(absolute);
  if (!info.isDirectory() || info.isSymbolicLink() || await realpath(absolute) !== absolute) {
    throw new Error(`input root must be a real directory: ${label}`);
  }
  return absolute;
}

export async function ensureSafeDirectory(root, relative) {
  const absoluteRoot = await assertRealDirectory(root);
  if (!relative) return absoluteRoot;
  safeRelative(relative);
  let current = absoluteRoot;
  for (const part of relative.split('/')) {
    current = path.join(current, part);
    try {
      const info = await lstat(current);
      if (!info.isDirectory() || info.isSymbolicLink()) throw new Error(`cache path is not a real directory: ${relative}`);
    } catch (error) {
      if (error.code !== 'ENOENT') throw error;
      await mkdir(current);
    }
  }
  return current;
}

export async function readJson(file) {
  return JSON.parse(await readFile(file, 'utf8'));
}

export async function listRegularFiles(root, { ignorePythonCaches = false } = {}) {
  const result = [];
  async function visit(directory, prefix = '', insidePythonCache = false) {
    const entries = await readdir(directory, { withFileTypes: true });
    entries.sort((a, b) => compareText(a.name, b.name));
    for (const entry of entries) {
      const relative = prefix ? `${prefix}/${entry.name}` : entry.name;
      const absolute = path.join(directory, entry.name);
      if (entry.isSymbolicLink()) throw new Error(`symlink rejected: ${relative}`);
      const cacheDirectory = insidePythonCache || entry.isDirectory() && entry.name === '__pycache__';
      if (entry.isDirectory()) await visit(absolute, relative, cacheDirectory);
      else if (entry.isFile()) {
        // Match the repository's ignored Python bytecode without weakening artifact audits.
        if (!(ignorePythonCaches && (cacheDirectory || path.posix.extname(entry.name).toLowerCase() === '.pyc'))) result.push(relative);
      }
      else throw new Error(`non-regular input rejected: ${relative}`);
    }
  }
  await visit(root);
  return result;
}

export async function copyPinned(sourceRoot, relative, destinationRoot, pin, label = relative) {
  const source = await assertNoSymlinkPath(sourceRoot, relative);
  const { bytes } = await readPinnedFile(source, pin, label);
  const target = path.join(destinationRoot, ...safeRelative(relative).split('/'));
  await mkdir(path.dirname(target), { recursive: true });
  const handle = await open(target, 'wx', 0o644);
  try { await handle.writeFile(bytes); } finally { await handle.close(); }
}

export async function atomicDownload(url, destination, pin, fetchImpl = fetch, timeoutMs = DOWNLOAD_TIMEOUT_MS) {
  const parsed = new URL(url);
  if (parsed.protocol !== 'https:') throw new Error(`download URL must use HTTPS: ${url}`);
  const response = await fetchImpl(parsed, { redirect: 'follow', signal: AbortSignal.timeout(timeoutMs) });
  if (!response.ok) throw new Error(`download failed: HTTP ${response.status} for ${url}`);
  if (new URL(response.url || parsed.href).protocol !== 'https:') throw new Error(`download redirect left HTTPS: ${url}`);
  const declared = response.headers.get('content-length');
  if (declared !== null && Number.isSafeInteger(Number(declared)) && Number(declared) > pin.size) {
    throw new Error(`download size header exceeds pin: ${url}`);
  }
  if (pin.size > MAX_ARTIFACT_FILE) throw new Error(`pinned file exceeds maximum size: ${url}`);
  const parent = path.dirname(destination);
  await mkdir(parent, { recursive: true });
  const temp = `${destination}.partial-${process.pid}-${Math.random().toString(16).slice(2)}`;
  const hash = createHash('sha256');
  let size = 0;
  try {
    const handle = await open(temp, 'wx', 0o600);
    try {
      for await (const chunk of response.body) {
        size += chunk.length;
        if (size > pin.size || size > MAX_ARTIFACT_FILE) throw new Error(`download exceeds pinned size: ${url}`);
        hash.update(chunk);
        await handle.writeFile(chunk);
      }
    } finally { await handle.close(); }
    const sha256 = hash.digest('hex');
    if (size !== pin.size || sha256 !== pin.sha256) throw new Error(`download pin mismatch: ${url}`);
    try {
      await lstat(destination);
      throw new Error(`refusing to overwrite existing cache file: ${destination}`);
    } catch (error) {
      if (error.code !== 'ENOENT') throw error;
    }
    // link() publishes atomically and fails with EEXIST; rename() would replace
    // a destination created by another process after an earlier lstat.
    await link(temp, destination);
    await unlink(temp);
    return { size, sha256 };
  } catch (error) {
    await rm(temp, { force: true });
    throw error;
  }
}

// Builder outputs are published from an owned staging directory beside the output:
//
//   .<output>.assemble-<pid>-<random>/owner.json  owner record (schema, output, pid, liveness scope)
//   .<output>.assemble-<pid>-<random>/artifact/   the complete staged tree
//   .<output>.assemble-<pid>-<random>/claim       created empty just before the output claim, then
//                                                 filled with the claim directory's identity
//
// Publication claims the output with mkdir(2), which fails with EEXIST for any existing entry,
// records the new directory's identity in the claim file, then renames the staged tree over that
// empty claim. The identity record is one JSON line {"schema":"blr-web-claim-v1","dev":D,"ino":I,
// "birthtimeNs":B} whose D, I and B are the bigint lstat() fields as decimal strings. rename(2) of
// a directory replaces only an empty directory, so the only state other than "absent" or
// "complete" an interruption can leave at the output path is the empty claim. recoverStaleStages()
// removes staging directories whose owner process is provably gone and releases an empty output
// directory only when its current identity equals the one such a stage recorded. A claim file
// that is empty (interrupted between mkdir(2) and the identity write, or made by an older builder)
// or unparsable proves nothing, as does a recorded identity that differs: the empty output and
// every stale stage that may have claimed it are retained and reported until the output is
// removed by hand.
// A PID is only meaningful within one host, boot, user and PID namespace, so a stage is stale only
// when its record matches the current process in all four and kill(pid, 0) reports ESRCH; any
// unreadable or differing scope field retains the stage.
//
// Residual race: Node has no renameat2(RENAME_NOREPLACE) and no handle-relative mkdir, rename or
// rmdir, so the identity is read by path just after mkdir(2), and a process that swaps the claim
// for its own empty directory between an identity check and the following rename(2) (or the
// recovery rmdir(2)) loses that empty directory. Device, inode and birth time also cannot tell
// apart a replacement that reuses the inode number within the same timestamp tick.
const STAGE_SCHEMA = 'blr-web-stage-v1';
const STAGE_OWNER = 'owner.json';
const STAGE_ARTIFACT = 'artifact';
const STAGE_CLAIM = 'claim';
const CLAIM_SCHEMA = 'blr-web-claim-v1';
const CLAIM_FIELDS = ['dev', 'ino', 'birthtimeNs'];

function claimIdentity(info) {
  return { dev: info.dev, ino: info.ino, birthtimeNs: info.birthtimeNs };
}

function claimRecord(identity) {
  return `${JSON.stringify({ schema: CLAIM_SCHEMA, ...Object.fromEntries(CLAIM_FIELDS.map((field) => [field, String(identity[field])])) })}\n`;
}

// Returns { identity } from a claim file, or { problem } when the file proves nothing.
function parseClaimRecord(text) {
  if (text.length === 0) return { problem: 'its output claim identity is not recorded' };
  let record;
  try { record = JSON.parse(text); } catch { record = undefined; }
  if (!record || record.schema !== CLAIM_SCHEMA
    || !CLAIM_FIELDS.every((field) => typeof record[field] === 'string' && /^(?:0|[1-9][0-9]*)$/.test(record[field]))) {
    return { problem: 'its output claim record is unreadable' };
  }
  return { identity: Object.fromEntries(CLAIM_FIELDS.map((field) => [field, BigInt(record[field])])) };
}

// dev+ino name a directory only while it exists: ext4 commonly reuses a freed inode number at once,
// so the birth time tells a replacement apart. Where Node cannot read a birth time it reports 0n,
// and only dev+ino are compared; where it substitutes the change time, any later change to the
// directory makes the identities differ, which fails closed.
function sameClaim(recorded, current) {
  return recorded.dev === current.dev && recorded.ino === current.ino
    && (recorded.birthtimeNs === 0n || recorded.birthtimeNs === current.birthtimeNs);
}

function stageNamePattern(output) {
  const base = path.basename(output).replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  // Older builders used a shorter random suffix; those stages have no owner record and are retained.
  return new RegExp(`^\\.${base}\\.assemble-([1-9][0-9]*)-[0-9a-f]+$`);
}

const LIVENESS_SCOPE = ['hostname', 'bootId', 'uid', 'pidNamespace'];

async function livenessScope() {
  let bootId = null;
  let pidNamespace = null;
  try { bootId = (await readFile('/proc/sys/kernel/random/boot_id', 'utf8')).trim() || null; } catch { /* unknown */ }
  try { pidNamespace = await readlink('/proc/self/ns/pid'); } catch { /* unknown */ }
  return {
    hostname: os.hostname() || null, bootId, uid: typeof process.getuid === 'function' ? process.getuid() : null, pidNamespace,
  };
}

// Returns 'gone', 'running' or 'unknown'; EPERM means the process exists under another user.
function ownerProcessState(pid) {
  try {
    process.kill(pid, 0);
    return 'running';
  } catch (error) {
    if (error.code === 'ESRCH') return 'gone';
    return error.code === 'EPERM' ? 'running' : 'unknown';
  }
}

async function assertStagedTree(stage) {
  async function visit(directory) {
    for (const entry of await readdir(directory, { withFileTypes: true })) {
      const absolute = path.join(directory, entry.name);
      if (entry.isDirectory()) await visit(absolute);
      else if (!entry.isFile()) throw new Error(`staged output contains non-regular entry: ${path.relative(stage, absolute)}`);
    }
  }
  await visit(stage);
}

// Publishes a complete staged directory at a new output path without replacing any existing
// entry. The stage must be a real directory on the output's filesystem. onClaim, when given,
// receives the bigint { dev, ino, birthtimeNs } of the empty claim directory before the stage is
// renamed onto it; if it rejects, the claim is released and publication fails with its error.
export async function publishDirectoryNoReplace(stage, output, { onClaim } = {}) {
  const [stageInfo, parentInfo] = await Promise.all([lstat(stage), stat(path.dirname(output))]);
  if (!stageInfo.isDirectory() || stageInfo.isSymbolicLink()) throw new Error(`staged output is not a real directory: ${stage}`);
  if (stageInfo.dev !== parentInfo.dev) throw new Error(`staged output is not on the output filesystem: ${stage}`);
  await assertStagedTree(stage);
  await mkdir(output);
  let claim;
  try {
    claim = await lstat(output, { bigint: true });
    if (onClaim) await onClaim(claimIdentity(claim));
    await rename(stage, output);
  } catch (error) {
    // Release only the still-empty claim made above; rmdir(2) cannot remove content.
    try {
      const current = await lstat(output, { bigint: true });
      if (claim && sameClaim(claimIdentity(claim), claimIdentity(current))) await rmdir(output);
    } catch (cleanupError) {
      if (!['ENOENT', 'ENOTEMPTY', 'EEXIST'].includes(cleanupError.code)) error.cleanupError = cleanupError;
    }
    throw error;
  }
}

export async function createOwnedStage(output) {
  const root = path.join(path.dirname(output), `.${path.basename(output)}.assemble-${process.pid}-${randomBytes(8).toString('hex')}`);
  await mkdir(root);
  try {
    const owner = { schema: STAGE_SCHEMA, output: path.basename(output), pid: process.pid, ...await livenessScope() };
    await writeFile(path.join(root, STAGE_OWNER), `${JSON.stringify(owner)}\n`, { flag: 'wx', mode: 0o644 });
    const artifact = path.join(root, STAGE_ARTIFACT);
    await mkdir(artifact);
    return { root, artifact };
  } catch (error) {
    await rm(root, { recursive: true, force: true });
    throw error;
  }
}

export async function publishOwnedStage(stage, output) {
  const claim = path.join(stage.root, STAGE_CLAIM);
  await writeFile(claim, '', { flag: 'wx', mode: 0o644 });
  // r+ fills the empty marker created above and never creates a replacement file.
  const recordClaim = (identity) => writeFile(claim, claimRecord(identity), { flag: 'r+' });
  try {
    await publishDirectoryNoReplace(stage.artifact, output, { onClaim: recordClaim });
  } catch (error) {
    // Without a claim of ours at the output, the record must not attribute that path to us.
    try { await unlink(claim); } catch (cleanupError) { error.cleanupError ??= cleanupError; }
    throw error;
  }
  try {
    await rm(stage.root, { recursive: true });
  } catch (error) {
    throw Object.assign(new Error(`published ${output}, but could not remove staging directory ${stage.root}: ${error.message}`, { cause: error }), { published: true });
  }
}

async function classifyStage(root, pid, output, identity) {
  const info = await lstat(root);
  if (!info.isDirectory() || info.isSymbolicLink()) return { stale: false, reason: 'not a real directory' };
  if (identity.uid !== null && info.uid !== identity.uid) return { stale: false, reason: 'owned by another user' };
  const entries = await readdir(root);
  const claim = entries.includes(STAGE_CLAIM);
  let owner;
  try { owner = JSON.parse(await readFile(path.join(root, STAGE_OWNER), 'utf8')); } catch { owner = undefined; }
  if (!owner || owner.schema !== STAGE_SCHEMA || owner.output !== path.basename(output) || owner.pid !== pid) {
    return { stale: false, claim, reason: 'missing or mismatched owner record' };
  }
  for (const field of LIVENESS_SCOPE) {
    const recorded = owner[field];
    if (recorded === undefined || recorded === null || identity[field] === null) {
      return { stale: false, claim, reason: `owner liveness unknown: ${field} unavailable` };
    }
    if (recorded !== identity[field]) return { stale: false, claim, reason: `owner ${field} ${JSON.stringify(recorded)} differs` };
  }
  if (pid === process.pid) return { stale: false, claim, reason: `owner process ${pid} is running` };
  const state = ownerProcessState(pid);
  if (state !== 'gone') return { stale: false, claim, reason: `owner process ${pid} is ${state}` };
  if (!claim) return { stale: true, claim };
  let record;
  try { record = parseClaimRecord(await readFile(path.join(root, STAGE_CLAIM), 'utf8')); } catch (error) {
    if (error.code === 'ENOENT') throw error;
    record = { problem: 'its output claim record is unreadable' };
  }
  return { stale: true, claim, ...record };
}

// Read-only scan of the output parent for staging directories of this output.
async function inspectStages(output) {
  const pattern = stageNamePattern(output);
  const identity = await livenessScope();
  const stale = [];
  const retained = [];
  for (const name of (await readdir(path.dirname(output))).sort()) {
    const match = pattern.exec(name);
    if (!match) continue;
    const root = path.join(path.dirname(output), name);
    let verdict;
    try { verdict = await classifyStage(root, Number(match[1]), output, identity); } catch (error) {
      if (error.code === 'ENOENT') continue; // removed concurrently, for example by another recovery
      throw error;
    }
    (verdict.stale ? stale : retained).push({ root, pid: Number(match[1]), ...verdict });
  }
  return { stale, retained };
}

async function isEmptyRealDirectory(file) {
  return (await emptyDirectoryIdentity(file)) !== null;
}

// Returns the bigint identity of an empty real directory at file, or null for anything else.
async function emptyDirectoryIdentity(file) {
  let info;
  try { info = await lstat(file, { bigint: true }); } catch (error) { if (error.code === 'ENOENT') return null; throw error; }
  if (!info.isDirectory() || info.isSymbolicLink() || (await readdir(file)).length !== 0) return null;
  return claimIdentity(info);
}

// Read-only decision on whether the output is an empty directory that a stale stage provably
// claimed. Without that proof, every stale stage holding a claim is kept with its reason, since it
// may have made the empty output; once the output is gone or holds content, such stages are removable.
async function inspectOutputClaim(output) {
  const { stale, retained } = await inspectStages(output);
  // Read after the scan, so the identity is as fresh as possible for the release that follows.
  const current = await emptyDirectoryIdentity(output);
  if (current === null) return { proven: false, removable: stale, retained, unproven: [] };
  const claimants = stale.filter((stage) => stage.claim);
  // A running, foreign or unverifiable owner holding a claim may be publishing over this directory.
  const blocked = retained.some((stage) => stage.claim);
  if (!blocked && claimants.some((stage) => stage.identity && sameClaim(stage.identity, current))) {
    return { proven: true, removable: stale, retained, unproven: [] };
  }
  const unproven = claimants.map(({ root, pid, identity, problem }) => {
    let detail = problem;
    if (identity) detail = sameClaim(identity, current) ? 'another staging directory holds an output claim' : 'its recorded output claim differs from the empty output';
    return { root, reason: `owner process ${pid} is gone, but ${detail}` };
  });
  return {
    proven: false,
    removable: stale.filter((stage) => !stage.claim),
    retained: [...retained, ...unproven].sort((left, right) => (left.root < right.root ? -1 : left.root > right.root ? 1 : 0)),
    unproven,
  };
}

// Removes staging directories of this output whose owner process is gone and releases an empty
// output directory whose identity one of them recorded. Stages of running, foreign or unverifiable
// owners, and stale stages that may have made an unproven empty output, are retained and returned
// for reporting.
export async function recoverStaleStages(output) {
  const { proven, removable, retained } = await inspectOutputClaim(output);
  let releasedClaim = false;
  if (proven) {
    try {
      await rmdir(output);
      releasedClaim = true;
    } catch (error) {
      if (error.code !== 'ENOTEMPTY' && error.code !== 'EEXIST') throw error;
    }
  }
  for (const stage of removable) await rm(stage.root, { recursive: true, force: true });
  return { removed: removable.map((stage) => stage.root), releasedClaim, retained: retained.map(({ root, reason }) => ({ root, reason })) };
}

// Refuses any existing output. With allowInterruptedClaim, an empty directory is accepted only when
// its identity equals the claim a stale staging directory of this output recorded;
// recoverStaleStages() releases it. A refused empty directory names each unproven stale claimant.
export async function requireNewOutput(output, { allowInterruptedClaim = false } = {}) {
  try {
    await lstat(output);
  } catch (error) {
    if (error.code === 'ENOENT') return;
    throw error;
  }
  let detail = '';
  if (allowInterruptedClaim && await isEmptyRealDirectory(output)) {
    const { proven, unproven } = await inspectOutputClaim(output);
    if (proven) return;
    detail = unproven.map(({ root, reason }) => `; empty directory not proven to be the claim of ${root}: ${reason}`).join('');
  }
  throw new Error(`refusing to overwrite existing output: ${output}${detail}`);
}
