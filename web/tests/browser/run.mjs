#!/usr/bin/env node
import { access, chmod, mkdir, mkdtemp, realpath, writeFile, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { assertArtifactEvidenceDisjoint, loadArtifactInventory } from './artifact-inventory.mjs';
import { CONTAINER_DEADLINE_MS, DOCKER_COMMAND_DEADLINE_MS, primaryExitCode, runOwnedContainer } from './docker-lifecycle.mjs';

const IMAGE = 'mcr.microsoft.com/playwright@sha256:1507cbfc550a63a6b7396791ca4f00df17beb56342d2447b3f106c306f525579';
const HARNESS = path.dirname(fileURLToPath(import.meta.url));
const args = {};
for (let index = 2; index < process.argv.length; index += 2) {
  const key = process.argv[index];
  if (!key?.startsWith('--') || !process.argv[index + 1] || Object.hasOwn(args, key.slice(2))) throw new Error(`invalid or duplicate argument: ${key}`);
  args[key.slice(2)] = process.argv[index + 1];
}
for (const name of ['artifact', 'source', 'node-modules', 'evidence']) if (!args[name]) throw new Error(`missing --${name}`);
const artifact = await realpath(args.artifact);
const evidenceRoot = await assertArtifactEvidenceDisjoint(artifact, args.evidence);
const source = await realpath(args.source);
const modules = await realpath(args['node-modules']);
await access(path.join(modules, 'playwright', 'index.mjs'));
const artifactInventory = await loadArtifactInventory(artifact);
await mkdir(evidenceRoot, { recursive: true });
const runId = `run-${new Date().toISOString().replace(/[^0-9]/g, '')}-${process.pid}`;
const output = path.join(evidenceRoot, runId);
await mkdir(output, { recursive: false });
// The container runs as the invoking user, so the evidence stays private to that user.
await chmod(output, 0o700);
const cidfileDir = await mkdtemp(path.join(tmpdir(), 'blr-browser-cid-'));
const cidfile = path.join(cidfileDir, 'container.cid');
const containerLog = path.join(output, 'container.log');
const dockerArgs = [
  'run', '--pull=never', '--cidfile', cidfile, '--label', `blr.browser-acceptance.run-id=${runId}`, '--network', 'none', '--read-only', '--cap-drop=ALL',
  '--security-opt=no-new-privileges', '--pids-limit=256', '--memory=8g', '--cpus=4',
  '--shm-size=1g', `--user=${process.getuid()}:${process.getgid()}`, '--tmpfs', '/tmp:rw,noexec,nosuid,size=1g',
  '-v', `${output}:/evidence:rw`, '-v', `${HARNESS}:/harness:ro`,
  '-v', `${modules}:/probe/node_modules:ro`, '-v', `${artifact}:/artifact:ro`,
  '-v', `${source}:/source:ro`, '-e', 'EVIDENCE_DIR=/evidence',
  '-e', `ARTIFACT_MANIFEST_SHA256=${artifactInventory.manifestSha256}`,
  IMAGE, 'node', '/harness/serve_and_test.mjs',
];
const { run, cleanup } = await runOwnedContainer({
  args: dockerArgs,
  cidfile,
  runId,
  readCid: () => readFile(cidfile, 'utf8'),
  containerTimeoutMs: CONTAINER_DEADLINE_MS,
  commandTimeoutMs: DOCKER_COMMAND_DEADLINE_MS,
});
await writeFile(containerLog, `${run.stdout || ''}${run.stderr || ''}${run.error ? `\n${run.error.stack || run.error}\n` : ''}`);
try {
  await rm(cidfileDir, { recursive: true, force: false });
  cleanup.cidfileDirectoryRemoved = true;
} catch (error) {
  cleanup.cidfileDirectoryRemoved = false;
  cleanup.cidfileDirectoryError = `${error.code || error.name}: ${error.message}`;
}
cleanup.runExitCode = run.status;
cleanup.runError = run.error ? `${run.error.code || run.error.name}: ${run.error.message}` : null;
cleanup.containerDeadlineMs = CONTAINER_DEADLINE_MS;
cleanup.dockerCommandDeadlineMs = DOCKER_COMMAND_DEADLINE_MS;
await writeFile(path.join(output, 'container-cleanup.json'), `${JSON.stringify(cleanup, null, 2)}\n`);

const runExitCode = primaryExitCode(run);
const cleanupSucceeded = cleanup.cleanupSucceeded && cleanup.cidfileDirectoryRemoved;
if (!cleanupSucceeded) process.stderr.write(`owned container cleanup failed: ${JSON.stringify(cleanup)}\n`);
if (run.error) process.stderr.write(`Docker run failed: ${run.error.stack || run.error}\n`);
if (runExitCode !== 0) process.exitCode = runExitCode;
else if (!cleanupSucceeded) process.exitCode = 1;
else process.stdout.write(`${output}\n`);
