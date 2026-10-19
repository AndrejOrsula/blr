import { createHash } from 'node:crypto';

// The portfolio publishes the demo kit's contract from `static/demo-kit/v1/` in its repository.
// `web/assets.lock.json` records the manifest the vendored `web/site/demo-kit/` copy matches.
export const DEMO_KIT_MANIFEST_URL = 'https://andrejorsula.github.io/demo-kit/v1/MANIFEST.json';
export const DEMO_KIT_SOURCE_REPOSITORY = 'AndrejOrsula/AndrejOrsula.github.io';
export const DEMO_KIT_CONTRACT_VERSION = 1;
const MANIFEST_FILES = ['theme.js', 'tokens.css'];
const RECORD_FIELDS = ['manifest', 'manifestSha256', 'manifestUrl', 'sourceCommit', 'sourceRepository'];
const HASH = /^[a-f0-9]{64}$/;

function digest(bytes) { return createHash('sha256').update(bytes).digest('hex'); }
function sameKeys(value, expected) {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
    && JSON.stringify(Object.keys(value).sort()) === JSON.stringify([...expected].sort());
}

// The published manifest is its two-space JSON plus a newline, so the lock can hold the parsed
// manifest and still prove the exact bytes it was copied from; reordered keys change the bytes.
export function demoKitManifestBytes(manifest) {
  return Buffer.from(`${JSON.stringify(manifest, null, 2)}\n`, 'utf8');
}

export function validateDemoKitRecord(record, lockFiles) {
  if (!sameKeys(record, RECORD_FIELDS)) throw new Error('demo-kit record fields mismatch');
  if (record.manifestUrl !== DEMO_KIT_MANIFEST_URL) throw new Error('demo-kit manifest URL mismatch');
  if (record.sourceRepository !== DEMO_KIT_SOURCE_REPOSITORY) throw new Error('demo-kit source repository mismatch');
  if (!/^[a-f0-9]{40}$/.test(record.sourceCommit ?? '')) throw new Error('demo-kit source commit is not a full SHA-1');
  const { manifest } = record;
  if (!sameKeys(manifest, ['contract_version', 'files'])) throw new Error('demo-kit manifest fields mismatch');
  if (manifest.contract_version !== DEMO_KIT_CONTRACT_VERSION) {
    throw new Error(`unsupported demo-kit contract version: ${manifest.contract_version}`);
  }
  if (!sameKeys(manifest.files, MANIFEST_FILES)) throw new Error('demo-kit manifest file set mismatch');
  for (const name of MANIFEST_FILES) {
    const pin = manifest.files[name];
    if (!sameKeys(pin, ['bytes', 'sha256']) || !Number.isSafeInteger(pin.bytes) || pin.bytes <= 0 || !HASH.test(pin.sha256)) {
      throw new Error(`demo-kit manifest pin malformed: ${name}`);
    }
  }
  if (!HASH.test(record.manifestSha256 ?? '') || digest(demoKitManifestBytes(manifest)) !== record.manifestSha256) {
    throw new Error('demo-kit manifest does not reproduce its recorded SHA-256');
  }
  for (const name of MANIFEST_FILES) {
    const source = `site:demo-kit/${name}`;
    const entries = lockFiles.filter((entry) => entry.source === source);
    const pin = manifest.files[name];
    if (entries.length !== 1 || entries[0].target !== `demo-kit/${name}`
      || entries[0].size !== pin.bytes || entries[0].sha256 !== pin.sha256) {
      throw new Error(`vendored demo-kit file differs from the recorded manifest: ${name}`);
    }
  }
  return { contractVersion: manifest.contract_version, files: MANIFEST_FILES.length };
}

// A lock that vendors any demo-kit file, or records a manifest, must carry a valid record.
export function validateLockDemoKit(lock) {
  const vendored = lock.files.some((entry) => typeof entry.source === 'string' && entry.source.startsWith('site:demo-kit/'));
  const record = lock.inputs?.demoKit;
  if (!vendored && record === undefined) return null;
  if (record === undefined) throw new Error('vendored demo kit has no recorded manifest');
  return validateDemoKitRecord(record, lock.files);
}

// Report-only consumer check of the published manifest (the portfolio's contract): the bytes
// must equal the recorded ones exactly.
export function comparePublishedDemoKitManifest(record, bytes) {
  const published = digest(bytes);
  if (published !== record.manifestSha256) {
    throw new Error(`published demo-kit manifest changed: ${published} (recorded ${record.manifestSha256})`);
  }
  return { manifestSha256: published, bytes: bytes.length };
}
