function childOutcome(child) {
  if (child.exitCode !== null || child.signalCode !== null) {
    return Promise.resolve({ code: child.exitCode, signal: child.signalCode });
  }
  return new Promise((resolve) => {
    child.once('error', (error) => resolve({ error }));
    child.once('exit', (code, signal) => resolve({ code, signal }));
  });
}

function delay(milliseconds) {
  return new Promise((resolve) => {
    const timer = setTimeout(resolve, milliseconds);
    timer.unref?.();
  });
}

function signalGroup(child, signal) {
  if (Number.isInteger(child.pid)) {
    try { process.kill(-child.pid, signal); return true; }
    catch (error) { if (error.code !== 'ESRCH') return false; }
  }
  try { return child.kill(signal); }
  catch { return false; }
}

async function waitForOutcome(child, outcome, {
  timeoutMs,
  terminationGraceMs = 2000,
  killGraceMs = 2000,
  terminateSignal = 'SIGTERM',
} = {}) {
  for (const [name, value] of Object.entries({ timeoutMs, terminationGraceMs, killGraceMs })) {
    if (!Number.isSafeInteger(value) || value < 0 || (name === 'timeoutMs' && value === 0)) {
      throw new Error(`${name} must be a ${name === 'timeoutMs' ? 'positive' : 'non-negative'} safe integer`);
    }
  }
  const first = await Promise.race([
    outcome.then((value) => ({ kind: 'exit', value })),
    delay(timeoutMs).then(() => ({ kind: 'timeout' })),
  ]);
  if (first.kind === 'exit') return { timedOut: false, exited: true, ...first.value };

  signalGroup(child, terminateSignal);
  const graceful = await Promise.race([
    outcome.then((value) => ({ kind: 'exit', value })),
    delay(terminationGraceMs).then(() => ({ kind: 'grace-expired' })),
  ]);
  if (graceful.kind === 'exit') return { timedOut: true, exited: true, terminated: true, ...graceful.value };

  signalGroup(child, 'SIGKILL');
  const forced = await Promise.race([
    outcome.then((value) => ({ kind: 'exit', value })),
    delay(killGraceMs).then(() => ({ kind: 'kill-expired' })),
  ]);
  return forced.kind === 'exit'
    ? { timedOut: true, exited: true, terminated: true, killed: true, ...forced.value }
    : { timedOut: true, exited: false, terminated: true, killed: true };
}

export function watchChild(child) {
  let completed = false;
  const outcome = childOutcome(child).then((result) => {
    completed = true;
    return result;
  });
  return {
    get completed() { return completed; },
    wait: (options) => waitForOutcome(child, outcome, options),
  };
}

export function waitForChild(child, options) {
  return watchChild(child).wait(options);
}
