import { createHash } from 'node:crypto';
import { createReadStream } from 'node:fs';
import { lstat, readFile, readdir, realpath, stat } from 'node:fs/promises';
import path from 'node:path';

const MAX_MANIFEST_BYTES = 16 * 1024 * 1024;
const SHA256 = /^[a-f0-9]{64}$/;

export async function canonicalFuturePath(value) {
  let current = path.resolve(value);
  const missingParts = [];
  while (true) {
    let info;
    try { info = await lstat(current); }
    catch (error) {
      if (error.code !== 'ENOENT') throw error;
      const parent = path.dirname(current);
      if (parent === current) throw error;
      missingParts.push(path.basename(current));
      current = parent;
      continue;
    }
    const canonical = await realpath(current);
    if (missingParts.length && !(await stat(canonical)).isDirectory()) {
      throw new Error(`output path has a non-directory ancestor: ${current}`);
    }
    return path.resolve(canonical, ...missingParts.reverse());
  }
}

function pathsOverlap(first, second) {
  return first === second || first.startsWith(`${second}${path.sep}`) || second.startsWith(`${first}${path.sep}`);
}

export async function assertArtifactEvidenceDisjoint(artifactRoot, evidencePath) {
  const artifact = await realpath(artifactRoot);
  const evidence = await canonicalFuturePath(evidencePath);
  if (pathsOverlap(artifact, evidence)) {
    throw new Error('browser evidence path overlaps the artifact tree');
  }
  return evidence;
}

function safeRelative(value) {
  if (typeof value !== 'string' || value.length === 0 || value.includes('\\') || value.includes('\0')
    || value.includes('%') || value.includes('?') || value.includes('#')) {
    throw new Error(`invalid artifact path: ${String(value)}`);
  }
  const parts = value.split('/');
  if (parts.some((part) => part === '' || part === '.' || part === '..') || path.posix.isAbsolute(value)) {
    throw new Error(`unsafe artifact path: ${value}`);
  }
  return value;
}

async function digestFile(filename) {
  const hash = createHash('sha256');
  let size = 0;
  for await (const chunk of createReadStream(filename)) {
    size += chunk.length;
    hash.update(chunk);
  }
  return { size, sha256: hash.digest('hex') };
}

async function listFiles(root) {
  const files = [];
  async function visit(directory, prefix = '') {
    for (const entry of await readdir(directory, { withFileTypes: true })) {
      const relative = prefix ? `${prefix}/${entry.name}` : entry.name;
      const filename = path.join(directory, entry.name);
      if (entry.isSymbolicLink()) throw new Error(`artifact symlink rejected: ${relative}`);
      if (entry.isDirectory()) await visit(filename, relative);
      else if (entry.isFile()) files.push(relative);
      else throw new Error(`artifact non-regular entry rejected: ${relative}`);
    }
  }
  await visit(root);
  return files;
}

export async function loadArtifactInventory(root, { verifyFiles = true, expectedManifestSha256 } = {}) {
  const artifactRoot = await realpath(root);
  const manifestPath = path.join(artifactRoot, 'artifact-manifest.json');
  const manifestInfo = await lstat(manifestPath);
  if (!manifestInfo.isFile() || manifestInfo.isSymbolicLink()) throw new Error('artifact manifest must be a regular file');
  if (manifestInfo.size > MAX_MANIFEST_BYTES) throw new Error(`artifact manifest exceeds ${MAX_MANIFEST_BYTES}-byte limit`);
  const manifestBytes = await readFile(manifestPath);
  if (manifestBytes.length > MAX_MANIFEST_BYTES) throw new Error(`artifact manifest exceeds ${MAX_MANIFEST_BYTES}-byte limit`);
  const manifestSha256 = createHash('sha256').update(manifestBytes).digest('hex');
  if (expectedManifestSha256 !== undefined && manifestSha256 !== expectedManifestSha256) {
    throw new Error('artifact manifest changed after runner preflight');
  }

  let manifest;
  try { manifest = JSON.parse(manifestBytes.toString('utf8')); }
  catch (error) { throw new Error(`invalid artifact manifest JSON: ${error.message}`); }
  if (!manifest || manifest.schema !== 'blr-web-artifact-v1'
    || JSON.stringify(Object.keys(manifest).sort()) !== JSON.stringify(['files', 'schema'])
    || !Array.isArray(manifest.files)) throw new Error('artifact manifest is missing or unsupported');

  const entries = [];
  const byPath = Object.create(null);
  for (const entry of manifest.files) {
    if (!entry || JSON.stringify(Object.keys(entry).sort()) !== JSON.stringify(['path', 'sha256', 'size'])
      || !Number.isSafeInteger(entry.size) || entry.size < 0 || !SHA256.test(entry.sha256 ?? '')) {
      throw new Error('artifact manifest contains an invalid file pin');
    }
    const relative = safeRelative(entry.path);
    if (relative === 'artifact-manifest.json') throw new Error('artifact manifest must not list itself');
    if (Object.hasOwn(byPath, relative)) throw new Error(`artifact manifest contains duplicate path: ${relative}`);
    const pin = Object.freeze({ path: relative, size: entry.size, sha256: entry.sha256 });
    byPath[relative] = pin;
    entries.push(pin);
  }
  entries.sort((left, right) => left.path.localeCompare(right.path, 'en'));

  if (verifyFiles) {
    const actual = await listFiles(artifactRoot);
    const actualFiles = actual.filter((relative) => relative !== 'artifact-manifest.json');
    const expected = new Set(entries.map((entry) => entry.path));
    const extras = actualFiles.filter((relative) => !expected.has(relative));
    const missing = entries.filter((entry) => !actualFiles.includes(entry.path)).map((entry) => entry.path);
    if (extras.length || missing.length) {
      throw new Error(`artifact inventory mismatch; extra=${extras.join(',') || '-'} missing=${missing.join(',') || '-'}`);
    }
    for (const entry of entries) {
      const filename = path.join(artifactRoot, ...entry.path.split('/'));
      const info = await lstat(filename);
      if (!info.isFile() || info.isSymbolicLink()) throw new Error(`artifact file is not regular: ${entry.path}`);
      const actualPin = await digestFile(filename);
      if (actualPin.size !== entry.size || actualPin.sha256 !== entry.sha256) {
        throw new Error(`artifact file pin mismatch: ${entry.path}; expected ${entry.size}/${entry.sha256}, got ${actualPin.size}/${actualPin.sha256}`);
      }
    }
  }

  return Object.freeze({
    schema: manifest.schema,
    root: artifactRoot,
    manifestSha256,
    files: Object.freeze(entries),
    byPath: Object.freeze(byPath),
  });
}

export function assertServedArtifactBytes(inventory, relative, body) {
  const entry = inventory.byPath[relative];
  if (!entry) throw new Error(`served path is absent from artifact inventory: ${relative}`);
  const sha256 = createHash('sha256').update(body).digest('hex');
  if (body.byteLength !== entry.size || sha256 !== entry.sha256) {
    throw new Error(`served artifact bytes do not match inventory: ${relative}; expected ${entry.size}/${entry.sha256}, got ${body.byteLength}/${sha256}`);
  }
  return Object.freeze({ size: body.byteLength, sha256 });
}
