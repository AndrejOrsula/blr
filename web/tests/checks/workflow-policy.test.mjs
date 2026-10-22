import assert from 'node:assert/strict';
import { readdir, readFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../..');
const workflowPath = path.join(repoRoot, '.github/workflows/web.yml');
// The supply-chain checker pins the same expression.
const GUARDED_RUNS_ON = "    runs-on: ${{ github.repository == 'AndrejOrsula/blr' && github.event.repository.private == true && (github.event_name == 'push' || github.event_name == 'workflow_dispatch') && (github.ref == 'refs/heads/main' || github.ref == 'refs/heads/dev') && fromJSON('[\"self-hosted\",\"Linux\",\"X64\",\"ubuntu-latest\"]') || fromJSON('[\"ubuntu-24.04\"]') }}";

test('web CI stays secretless, guarded, read-only, and non-publishing', async () => {
  const workflow = await readFile(workflowPath, 'utf8');
  assert.match(workflow, /^  pull_request:\s*$/m);
  assert.match(workflow, /^  push:\n    branches:\n      - main\n      - dev\s*$/m);
  assert.doesNotMatch(workflow, /^  workflow_dispatch:/m);
  assert.match(workflow, /^permissions:\n  contents: read\s*$/m);
  assert.match(workflow, /^  CARGO_DENY_VERSION: "0\.20\.2"\s*$/m);
  const runsOn = workflow.split('\n').filter(line => /^\s*runs-on:/.test(line));
  assert.deepEqual(runsOn, [GUARDED_RUNS_ON, GUARDED_RUNS_ON], 'both jobs use the guarded runner selector');
  assert.match(workflow, /^          persist-credentials: false\s*$/m);
  assert.match(workflow, /^          tool: cargo-deny@\$\{\{ env\.CARGO_DENY_VERSION \}\}\s*$/m);
  assert.match(workflow, /^          checksum: true\s*$/m);
  assert.match(workflow, /^          fallback: none\s*$/m);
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

// The production runtime recipes guard their outputs the same way: with no `rg`, an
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

// The source-checks job isolates CARGO_HOME below the runner's temporary directory, and
// scripts/check_deny.sh rejects an ambient override unless --cargo-home names the same home.
test('web source checks forward the isolated Cargo home to the advisory gate', async () => {
  const workflow = await readFile(workflowPath, 'utf8');
  assert.match(workflow, /^          printf 'CARGO_HOME=%s\\nRUSTUP_HOME=%s\\n' "\$\{CARGO_HOME\}" "\$\{RUSTUP_HOME\}" >> "\$GITHUB_ENV"$/m);
  const check = await readFile(path.join(repoRoot, 'web/check.mjs'), 'utf8');
  assert.match(check, /^  if \(process\.env\.CARGO_HOME\) denyArgs\.push\('--cargo-home', process\.env\.CARGO_HOME\);$/m);
  assert.match(check, /^  run\('bash', denyArgs\);$/m);
});
