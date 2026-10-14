#!/usr/bin/env node
import path from 'node:path';
import { mkdir } from 'node:fs/promises';
import { assertRealDirectory, atomicDownload, ensureSafeDirectory, parseArgs, readJson, safeRelative, verifyFile } from './lib.mjs';

async function main() {
  const args = parseArgs(process.argv.slice(2), ['lock', 'cache-root']);
  const lock = await readJson(path.resolve(args.lock));
  if (lock.schema !== 'blr-web-assets-v1' || !Array.isArray(lock.downloads)) throw new Error('unsupported assets lock schema');
  const root = path.resolve(args['cache-root']);
  await mkdir(root, { recursive: true });
  await assertRealDirectory(root, 'cache root');
  const maxCacheBytes = lock.cache?.maxCompilerBytes;
  if (!Number.isSafeInteger(maxCacheBytes) || maxCacheBytes <= 0 || lock.downloads.length > 16) {
    throw new Error('compiler download inventory has invalid cache bounds');
  }
  let declaredTotal = 0;
  const paths = new Set();
  for (const item of lock.downloads) {
    const relative = safeRelative(item.path);
    if (paths.has(relative) || !Number.isSafeInteger(item.size) || item.size <= 0
      || !/^[a-f0-9]{64}$/.test(item.sha256) || typeof item.url !== 'string') {
      throw new Error(`invalid or repeated download pin: ${relative}`);
    }
    paths.add(relative);
    declaredTotal += item.size;
    if (!Number.isSafeInteger(declaredTotal) || declaredTotal > maxCacheBytes) throw new Error('compiler downloads exceed configured cache byte budget');
  }
  const results = [];
  for (const item of lock.downloads) {
    const relative = safeRelative(item.path);
    const target = path.join(root, ...relative.split('/'));
    await ensureSafeDirectory(root, path.posix.dirname(relative) === '.' ? '' : path.posix.dirname(relative));
    try {
      await verifyFile(target, { size: item.size, sha256: item.sha256 }, relative);
      results.push({ path: relative, status: 'cached', size: item.size, sha256: item.sha256 });
      continue;
    } catch (error) {
      if (error.code !== 'ENOENT') throw error;
    }
    const verified = await atomicDownload(item.url, target, { size: item.size, sha256: item.sha256 });
    results.push({ path: relative, status: 'downloaded', ...verified });
  }
  process.stdout.write(`${JSON.stringify({ schema: 'blr-web-acquisition-v1', files: results }, null, 2)}\n`);
}

main().catch((error) => { process.stderr.write(`${error.message}\n`); process.exitCode = 1; });
