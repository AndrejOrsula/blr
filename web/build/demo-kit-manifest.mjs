#!/usr/bin/env node
// Compares the demo-kit manifest recorded in the assets lock with a published copy. This is the
// report-only consumer check of the portfolio's contract; `web/check.mjs` stays offline and only
// proves the vendored files against the recorded manifest.
//   node web/build/demo-kit-manifest.mjs --lock web/assets.lock.json --fetch
//   node web/build/demo-kit-manifest.mjs --lock web/assets.lock.json --manifest FILE
import { createReadStream } from 'node:fs';
import { readFile } from 'node:fs/promises';
import path from 'node:path';
import { comparePublishedDemoKitManifest, validateDemoKitRecord } from './demo-kit.mjs';

const USAGE = 'usage: node web/build/demo-kit-manifest.mjs --lock FILE (--fetch | --manifest FILE)\n';
// The contract manifest is a few hundred bytes; a larger body is not that contract, so stop reading.
const MAX_MANIFEST_BYTES = 64 * 1024;

function parse(argv) {
  const options = {};
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === '--fetch' && !Object.hasOwn(options, 'fetch')) options.fetch = true;
    else if ((arg === '--lock' || arg === '--manifest') && argv[index + 1] && !Object.hasOwn(options, arg.slice(2))) {
      options[arg.slice(2)] = argv[index += 1];
    } else throw new Error(USAGE);
  }
  if (!options.lock || Boolean(options.fetch) === Boolean(options.manifest)) throw new Error(USAGE);
  return options;
}

async function readBounded(chunks) {
  const parts = [];
  let size = 0;
  for await (const chunk of chunks) {
    size += chunk.byteLength;
    if (size > MAX_MANIFEST_BYTES) throw new Error(`demo-kit manifest exceeds ${MAX_MANIFEST_BYTES} bytes`);
    parts.push(chunk);
  }
  return Buffer.concat(parts);
}

async function published(record, options) {
  if (options.manifest) return readBounded(createReadStream(path.resolve(options.manifest)));
  const response = await fetch(record.manifestUrl, { redirect: 'error', signal: AbortSignal.timeout(20_000) });
  if (!response.ok) throw new Error(`demo-kit manifest fetch failed: HTTP ${response.status}`);
  return readBounded(response.body ?? []);
}

async function main() {
  const options = parse(process.argv.slice(2));
  const lock = JSON.parse(await readFile(path.resolve(options.lock), 'utf8'));
  const record = lock.inputs?.demoKit;
  const local = validateDemoKitRecord(record, lock.files ?? []);
  const remote = comparePublishedDemoKitManifest(record, await published(record, options));
  process.stdout.write(`${JSON.stringify({
    schema: 'blr-demo-kit-manifest-check-v1', source: options.manifest ? 'file' : record.manifestUrl,
    contractVersion: local.contractVersion, ...remote, ok: true,
  }, null, 2)}\n`);
}

main().catch((error) => { process.stderr.write(`${error.message}\n`); process.exitCode = 1; });
