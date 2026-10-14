import { spawn } from 'node:child_process';
import fs from 'node:fs/promises';
import path from 'node:path';
import { waitForChild, watchChild } from './child-deadline.mjs';

const root = '/harness';
const server = spawn(process.execPath, [path.join(root, 'server.mjs')], { stdio: 'inherit', detached: true });
const serverWatch = watchChild(server);
let result = 1;
try {
  const deadline = Date.now() + 15000;
  while (Date.now() < deadline) {
    if (serverWatch.completed) throw new Error('artifact server exited before becoming ready');
    try {
      const response = await fetch('http://127.0.0.1:4173/blr/');
      if (response.status === 200) break;
    } catch {}
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  const response = await fetch('http://127.0.0.1:4173/blr/');
  if (response.status !== 200) throw new Error(`artifact server failed: HTTP ${response.status}`);
  const test = spawn(process.execPath, [path.join(root, 'acceptance.mjs')], { stdio: 'inherit', detached: true });
  const testResult = await waitForChild(test, { timeoutMs: 18 * 60 * 1000 });
  if (testResult.error) throw testResult.error;
  if (testResult.timedOut) throw new Error(`browser acceptance exceeded 1080000 ms; process group exited=${testResult.exited}`);
  result = testResult.code ?? 1;
} catch (error) {
  process.stderr.write(`${error.stack || error}\n`);
} finally {
  const serverResult = await serverWatch.wait({ timeoutMs: 1000, terminationGraceMs: 2000, killGraceMs: 2000 });
  if (!serverResult.exited) {
    process.stderr.write('artifact server process group did not exit after bounded shutdown\n');
    result = 1;
  }
}
try {
  const output = process.env.EVIDENCE_DIR || '/evidence';
  const reportPath = path.join(output, 'acceptance-report.json');
  const report = JSON.parse(await fs.readFile(reportPath, 'utf8'));
  const lines = (await fs.readFile(path.join(output, 'server-requests.jsonl'), 'utf8')).trim().split('\n').filter(Boolean);
  report.serverRequests = lines.map((line) => JSON.parse(line));
  report.serverRequestCount = report.serverRequests.length;
  report.incompleteServerRequests = report.serverRequests.filter((item) => item.complete !== true);
  report.serverIntegrityFailures = report.serverRequests.filter((item) => item.inventoryMatch !== true || item.complete !== true);
  if (report.serverIntegrityFailures.length) {
    process.stderr.write(`artifact server byte-integrity failures: ${report.serverIntegrityFailures.length}\n`);
    result = 1;
  }
  await fs.writeFile(reportPath, `${JSON.stringify(report, null, 2)}\n`);
} catch (error) {
  process.stderr.write(`could not attach complete server request evidence: ${error.stack || error}\n`);
  result = 1;
}
process.exitCode = result;
