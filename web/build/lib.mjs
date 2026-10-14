import { createHash } from 'node:crypto';
import { createReadStream } from 'node:fs';
import { createGunzip } from 'node:zlib';
import { link, lstat, mkdir, open, readFile, readdir, realpath, rename, rm, rmdir, unlink } from 'node:fs/promises';
import path from 'node:path';

export const MAX_ARTIFACT_FILE = 100 * 1024 * 1024;
export const DOWNLOAD_TIMEOUT_MS = 5 * 60 * 1000;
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
  if (privatePath(target) && !(entry.publicHelper === true && target === 'blr_demo.rs')) {
    throw new Error(`private artifact path rejected: ${target}`);
  }
}

export function validatePublicSourcePath(relative, entry = {}) {
  safeRelative(relative);
  if (privatePath(relative) && !(entry.publicHelper === true && relative === 'blr_demo.rs')) {
    throw new Error(`private source path rejected: ${relative}`);
  }
}

export function parseArgs(argv, required) {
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
  for (const name of required) if (!result[name]) throw new Error(`missing --${name}`);
  return result;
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

export async function digestFile(file) {
  const hash = createHash('sha256');
  let size = 0;
  for await (const chunk of createReadStream(file)) {
    size += chunk.length;
    hash.update(chunk);
  }
  return { size, sha256: hash.digest('hex') };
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
    entries.sort((a, b) => a.name.localeCompare(b.name, 'en'));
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
  await verifyFile(source, pin, label);
  const target = path.join(destinationRoot, ...safeRelative(relative).split('/'));
  await mkdir(path.dirname(target), { recursive: true });
  const bytes = await readFile(source);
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

export async function publishDirectoryNoReplace(stage, output) {
  const createdDirectories = [];
  const createdFiles = [];
  await mkdir(output);
  createdDirectories.push(output);
  async function transfer(from, to) {
    const entries = await readdir(from, { withFileTypes: true });
    entries.sort((a, b) => {
      if (a.name === 'artifact-manifest.json') return 1;
      if (b.name === 'artifact-manifest.json') return -1;
      return a.name.localeCompare(b.name, 'en');
    });
    for (const entry of entries) {
      const source = path.join(from, entry.name);
      const target = path.join(to, entry.name);
      if (entry.isDirectory()) {
        await mkdir(target);
        createdDirectories.push(target);
        await transfer(source, target);
      } else if (entry.isFile()) {
        await link(source, target);
        createdFiles.push(target);
      } else {
        throw new Error(`staged output contains non-regular entry: ${path.relative(stage, source)}`);
      }
    }
  }
  try {
    await transfer(stage, output);
    await rm(stage, { recursive: true });
  } catch (error) {
    for (const file of createdFiles.reverse()) {
      try { await unlink(file); } catch (cleanupError) { if (cleanupError.code !== 'ENOENT') error.cleanupError = cleanupError; }
    }
    for (const directory of createdDirectories.reverse()) {
      try { await rmdir(directory); } catch (cleanupError) { if (cleanupError.code !== 'ENOENT' && cleanupError.code !== 'ENOTEMPTY') error.cleanupError = cleanupError; }
    }
    throw error;
  }
}

export async function requireNewOutput(output) {
  try {
    await lstat(output);
    throw new Error(`refusing to overwrite existing output: ${output}`);
  } catch (error) {
    if (error.code !== 'ENOENT') throw error;
  }
}
