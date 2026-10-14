import { realpath, stat } from 'node:fs/promises';
import path from 'node:path';

export async function resolveArtifactFile(root, relative) {
  const realRoot = await realpath(root);
  const candidate = path.resolve(realRoot, relative || 'index.html');
  if (candidate !== realRoot && !candidate.startsWith(`${realRoot}${path.sep}`)) return null;
  try {
    const resolved = await realpath(candidate);
    if (resolved !== realRoot && !resolved.startsWith(`${realRoot}${path.sep}`)) return null;
    if ((await stat(resolved)).isDirectory()) return null;
    return resolved;
  } catch {
    return null;
  }
}
