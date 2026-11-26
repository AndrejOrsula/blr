#!/usr/bin/env node
import { readdir } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';

const webRoot = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(webRoot, '..');
const bridgeManifest = path.join(webRoot, 'bridge', 'Cargo.toml');
const expectedNode = '26.13.1';
const expectedRust = '1.92.0';
const selectedPython = process.env.PYO3_PYTHON || 'python3';
const childEnv = { ...process.env };
delete childEnv.BASH_ENV;
delete childEnv.ENV;
delete childEnv.CDPATH;

function run(command, args, cwd = repoRoot) {
  process.stdout.write(`\n+ ${command} ${args.join(' ')}\n`);
  const result = spawnSync(command, args, { cwd, stdio: 'inherit', env: childEnv });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`${command} exited ${result.status ?? 'without a status'}`);
}

async function filesUnder(root, suffixes) {
  const result = [];
  async function visit(directory) {
    for (const entry of await readdir(directory, { withFileTypes: true })) {
      if (entry.name === 'browser-wasi-shim' || entry.name === 'node_modules' || entry.name === 'target') continue;
      const filename = path.join(directory, entry.name);
      if (entry.isDirectory()) await visit(filename);
      else if (entry.isFile() && suffixes.some((suffix) => entry.name.endsWith(suffix))) result.push(filename);
    }
  }
  await visit(root);
  return result.sort();
}

async function main() {
  if (process.versions.node !== expectedNode) {
    throw new Error(`requires Node ${expectedNode}; found ${process.versions.node}`);
  }
  process.stdout.write(`Node ${process.versions.node}\n`);

  const rustc = spawnSync('rustc', ['--version'], { encoding: 'utf8' });
  if (rustc.error) throw rustc.error;
  if (rustc.status !== 0 || !rustc.stdout.startsWith(`rustc ${expectedRust} `)) {
    throw new Error(`requires rustc ${expectedRust}; found ${(rustc.stdout || rustc.stderr).trim()}`);
  }
  process.stdout.write(`${rustc.stdout.trim()}\n`);

  const syntaxRoots = ['build', 'guest/tools', 'protocol', 'site', 'tests'].map((name) => path.join(webRoot, name));
  const syntaxFiles = (await Promise.all(syntaxRoots.map((root) => filesUnder(root, ['.js', '.mjs'])))).flat();
  for (const filename of syntaxFiles) run(process.execPath, ['--check', filename]);

  run(process.execPath, ['web/build/protocol-limits.mjs', '--check']);
  run(process.execPath, ['web/guest/tools/build_authoring_library.mjs', '--check']);
  run(process.execPath, ['web/build/verify-lock.mjs', '--lock', 'web/assets.lock.json',
    '--site-root', 'web/site', '--guest-root', 'web/guest',
    '--protocol-root', 'web/protocol', '--notices-root', 'web/notices']);
  run('bash', ['web/runtime/activate-emsdk-fixture-test.sh']);
  run('bash', ['web/runtime/headless-recipe-guards-fixture-test.sh']);
  run('bash', ['web/runtime/python/normalize-sysconfig-fixture-test.sh']);
  run('bash', ['web/runtime/python/path-remap-flags-fixture-test.sh']);
  run('bash', ['web/runtime/python/build-cpython-paths-fixture-test.sh']);
  run('bash', ['web/runtime/build-bridge-staticlib-path-remap-fixture-test.sh']);
  run('bash', ['web/runtime/acquire-blender-source-receipt-fixture-test.sh']);
  run('bash', ['web/runtime/tracked-diff-hash-fixture-test.sh']);
  run(selectedPython, ['web/runtime/verify-blender-preset-cache-fixture-test.py']);
  run(selectedPython, ['web/runtime/reconfigure-sysroot-cache-fixture-test.py']);
  run(selectedPython, ['web/runtime/verify-dependencies-fixture-test.py']);
  run(selectedPython, ['web/runtime/host-shader-tool-receipt-fixture-test.py']);
  run(selectedPython, ['web/runtime/stage-runtime-assets-fixture-test.py']);
  run(selectedPython, ['web/runtime/gui/source-content-inventory-fixture-test.py']);
  run(selectedPython, ['web/runtime/gui/source-freeze-fixture-test.py']);
  run(selectedPython, ['web/runtime/gui/verify-gui-assets-fixture-test.py']);
  run(selectedPython, ['web/runtime/gui/verify-toolchain-cache-fixture-test.py']);
  run(selectedPython, ['web/runtime/gui/verify-toolchain-profile-fixture-test.py']);
  run(selectedPython, ['web/runtime/gui/write-bridge-attestation-fixture-test.py']);
  run(selectedPython, ['web/runtime/gui/dependencies/archive-export-fixture-test.py']);
  run(selectedPython, ['web/runtime/gui/dependencies/patch-fixture-test.py', '--self-test']);
  run(selectedPython, ['web/runtime/gui/dependencies/path-remap-fixture-test.py', '--guard-only']);
  run('bash', ['web/runtime/check-path-guards.sh']);
  run(selectedPython, ['web/tests/guest_validators_test.py']);
  run(selectedPython, ['web/guest/tests/check_examples.py']);
  run(selectedPython, ['web/tests/gui_driver_test.py']);

  const testFiles = (await filesUnder(path.join(webRoot, 'tests'), ['.test.mjs']));
  if (testFiles.length === 0) throw new Error('no maintained web unit tests were discovered');
  run(process.execPath, ['--test', ...testFiles]);

  run('cargo', ['fmt', '--manifest-path', bridgeManifest, '--', '--check']);
  run('cargo', ['check', '--locked', '--manifest-path', bridgeManifest, '--all-targets']);
  run('cargo', ['test', '--locked', '--manifest-path', bridgeManifest, '--lib']);
  run('cargo', ['clippy', '--locked', '--manifest-path', bridgeManifest, '--lib', '--example', 'native', '--example', 'recipe_parity', '--', '-D', 'warnings']);
  run('bash', ['scripts/check_deny_fixture_test.sh']);
  // CI isolates Cargo below the runner's temporary directory; the advisory gate accepts
  // that home only through its explicit --cargo-home option.
  const denyArgs = ['scripts/check_deny.sh', '--manifest-path', 'web/bridge/Cargo.toml'];
  if (process.env.CARGO_HOME) denyArgs.push('--cargo-home', process.env.CARGO_HOME);
  run('bash', denyArgs);
  process.stdout.write('\nweb source checks: PASS\n');
}

main().catch((error) => {
  process.stderr.write(`web source checks: FAIL: ${error.message}\n`);
  process.exitCode = 1;
});
