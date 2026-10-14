import { spawnSync } from 'node:child_process';

export const CONTAINER_DEADLINE_MS = 20 * 60 * 1000;
export const DOCKER_COMMAND_DEADLINE_MS = 30 * 1000;
export const CIDFILE_RESOLUTION_DEADLINE_MS = 10 * 1000;
export const CIDFILE_POLL_INTERVAL_MS = 100;

export function boundedSpawnSync(command, args, options = {}) {
  const timeout = options.timeout ?? DOCKER_COMMAND_DEADLINE_MS;
  if (!Number.isSafeInteger(timeout) || timeout <= 0) throw new Error('subprocess deadline must be a positive safe integer');
  return spawnSync(command, args, { ...options, timeout, killSignal: 'SIGTERM' });
}

function invoke(spawn, args, timeout, options = {}) {
  try {
    return spawn('docker', args, { encoding: 'utf8', timeout, ...options });
  } catch (error) {
    return { status: null, stdout: '', stderr: '', error };
  }
}

function errorText(result) { return result?.error ? `${result.error.code || result.error.name}: ${result.error.message}` : null; }

export async function runOwnedContainer({
  args, cidfile, runId, readCid,
  spawn = boundedSpawnSync,
  containerTimeoutMs = CONTAINER_DEADLINE_MS,
  commandTimeoutMs = DOCKER_COMMAND_DEADLINE_MS,
  cidfileResolutionTimeoutMs = CIDFILE_RESOLUTION_DEADLINE_MS,
  cidfilePollIntervalMs = CIDFILE_POLL_INTERVAL_MS,
  runMaxBuffer = 16 * 1024 * 1024,
}) {
  const run = invoke(spawn, args, containerTimeoutMs, { maxBuffer: runMaxBuffer });
  let id = '';
  let cidfileError = null;
  const validId = (value) => /^[0-9a-f]{64}$/i.test(value);
  const resolutionStarted = Date.now();
  while (Date.now() - resolutionStarted < cidfileResolutionTimeoutMs) {
    try {
      const candidate = (await readCid()).trim();
      if (validId(candidate)) {
        id = candidate;
        cidfileError = null;
        break;
      }
      if (candidate) cidfileError = 'cidfile does not contain a complete container ID';
    } catch (error) {
      cidfileError = errorText({ error });
    }
    const remainingMs = Math.max(0, cidfileResolutionTimeoutMs - (Date.now() - resolutionStarted));
    const waitMs = Math.min(cidfilePollIntervalMs, remainingMs);
    await new Promise((resolve) => setTimeout(resolve, waitMs));
  }

  const cleanup = {
    attempted: false,
    exitCode: null,
    absent: false,
    absenceStatus: 'unverified',
    creationState: id ? 'identified' : 'unknown',
    identityResolution: id ? 'resolved' : 'unresolved',
    identityResolutionDeadlineMs: cidfileResolutionTimeoutMs,
    cidfile,
    cidfileOutsideWritableBinds: true,
    cidfileIdValid: validId(id),
    id,
    cidfileError,
    inspectError: null,
    removeError: null,
    verifyError: null,
  };
  if (cleanup.cidfileIdValid) {
    const inspected = invoke(spawn, ['inspect', '--format', '{{.Id}} {{index .Config.Labels "blr.browser-acceptance.run-id"}}', id], commandTimeoutMs);
    cleanup.inspectError = errorText(inspected);
    const [inspectedId, label] = (inspected.stdout || '').trim().split(/\s+/);
    cleanup.inspectSucceeded = inspected.status === 0;
    cleanup.ownershipVerified = cleanup.inspectSucceeded
      ? inspectedId === id && label === runId
      : true;
    if (cleanup.ownershipVerified) {
      cleanup.attempted = true;
      const removed = invoke(spawn, ['rm', '-f', id], commandTimeoutMs);
      cleanup.exitCode = removed.status;
      cleanup.removeError = errorText(removed);
      const remains = invoke(spawn, ['ps', '-a', '--filter', `id=${id}`, '--format', '{{.ID}}'], commandTimeoutMs);
      cleanup.verifyError = errorText(remains);
      cleanup.absent = remains.status === 0 && (remains.stdout || '').trim() === '';
      cleanup.absenceStatus = remains.status !== 0 ? 'verification-failed' : cleanup.absent ? 'verified-absent' : 'present';
    }
  }
  if (!cleanup.cidfileIdValid || !cleanup.ownershipVerified) cleanup.ownershipVerified = false;
  cleanup.cleanupSucceeded = cleanup.attempted && cleanup.exitCode === 0 && cleanup.absent;
  return { run, cleanup };
}

export function primaryExitCode(run) {
  if (Number.isInteger(run.status)) return run.status;
  if (run.error?.code === 'ETIMEDOUT') return 124;
  return 1;
}
