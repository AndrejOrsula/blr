import assert from 'node:assert/strict';
import { readdir, readFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../..');
const workflowPath = path.join(repoRoot, '.github/workflows/web.yml');
test('web CI runs public checks with read-only permissions and no publishing credentials', async () => {
  const workflow = await readFile(workflowPath, 'utf8');
  assert.match(workflow, /^  pull_request:\s*$/m);
  assert.match(workflow, /^  push:\s*\n    branches: \[main, dev\]\s*$/m);
  assert.match(workflow, /^  workflow_dispatch:\s*$/m);
  assert.match(workflow, /^permissions:\n  contents: read\s*$/m);
  const selectors = [...workflow.matchAll(/^    runs-on: \$\{\{ fromJSON\((.+)\) \}\}$/gm)].map((match) => match[1]);
  assert.equal(selectors.length, 2, 'source and guest compiler jobs guard their runner choice');
  for (const selector of selectors) {
    assert.match(selector, /github\.event_name != 'pull_request'/);
    assert.match(selector, /github\.ref == 'refs\/heads\/main'/);
    assert.match(selector, /github\.ref == 'refs\/heads\/dev'/);
    assert.match(selector, /vars\.BLR_CI_RUNNER/);
    assert.match(selector, /ubuntu-24\.04/);
  }
  assert.match(workflow, /^  guest-compiler:\s*$/m);
  assert.match(workflow, /^      - name: Acquire pinned guest compiler inputs$/m);
  assert.match(workflow, /^      - name: Rebuild WASI authoring library with the pinned guest compiler$/m);
  assert.match(workflow, /node web\/build\/verify-authoring-library\.mjs/);
  assert.match(workflow, /git status --porcelain --untracked-files=all/);
  assert.match(workflow, /^          persist-credentials: false\s*$/m);
  assert.doesNotMatch(workflow, /\bsecrets\s*\./i);
  assert.doesNotMatch(workflow, /(?:upload-artifact|upload-pages-artifact|deploy-pages|publish-crates|gh-pages)/i);
});

test('scripts the web source checks run do not depend on ripgrep', async () => {
  const check = await readFile(path.join(repoRoot, 'web/check.mjs'), 'utf8');
  const scripts = [...check.matchAll(/'((?:scripts|web)\/[^']+\.sh)'/g)].map(match => match[1]);
  assert.ok(scripts.length >= 10, `${scripts.length} scripts`);
  for (const script of new Set(scripts)) {
    const text = await readFile(path.join(repoRoot, script), 'utf8');
    assert.doesNotMatch(text, /(?:^|[\s;&|(!])rg\s/m, `${script} calls rg`);
  }
});

// The production runtime recipes also need to reject unsafe bundled dependencies when `rg` is absent.
// `if rg -q …; then fail` guard such as the bundled-Expat check would pass silently.
test('runtime build recipes do not depend on ripgrep', async () => {
  const pending = [path.join(repoRoot, 'web/runtime')];
  const scripts = [];
  while (pending.length > 0) {
    const dir = pending.pop();
    for (const entry of await readdir(dir, { withFileTypes: true })) {
      const full = path.join(dir, entry.name);
      if (entry.isDirectory()) pending.push(full);
      else if (entry.isFile() && entry.name.endsWith('.sh')) scripts.push(full);
    }
  }
  assert.ok(scripts.length >= 10, `${scripts.length} runtime scripts`);
  for (const script of scripts) {
    const text = await readFile(script, 'utf8');
    assert.doesNotMatch(text, /(?:^|[\s;&|(!])rg\s/m, `${path.relative(repoRoot, script)} calls rg`);
  }
});
