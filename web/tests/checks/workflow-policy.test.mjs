import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../..');
const workflowPath = path.join(repoRoot, '.github/workflows/web.yml');

test('web CI stays secretless, hosted, read-only, and non-publishing', async () => {
  const workflow = await readFile(workflowPath, 'utf8');
  assert.match(workflow, /^  pull_request:\s*$/m);
  assert.match(workflow, /^  push:\n    branches:\n      - main\n      - dev\s*$/m);
  assert.doesNotMatch(workflow, /^  workflow_dispatch:/m);
  assert.match(workflow, /^permissions:\n  contents: read\s*$/m);
  assert.match(workflow, /^  CARGO_DENY_VERSION: "0\.20\.2"\s*$/m);
  assert.match(workflow, /^    runs-on: ubuntu-24\.04\s*$/m);
  assert.match(workflow, /^          persist-credentials: false\s*$/m);
  assert.match(workflow, /^          tool: cargo-deny@\$\{\{ env\.CARGO_DENY_VERSION \}\}\s*$/m);
  assert.match(workflow, /^          checksum: true\s*$/m);
  assert.match(workflow, /^          fallback: none\s*$/m);
  assert.doesNotMatch(workflow, /\bsecrets\s*\./i);
  assert.doesNotMatch(workflow, /(?:upload-artifact|upload-pages-artifact|deploy-pages|publish-crates|gh-pages)/i);
});
