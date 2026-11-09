// Physical-GPU Blender GUI acceptance for an assembled blr artifact. Drives host Chrome on a
// private Xvfb display (owned by `run.sh`) through the editor lifecycle and records phase
// evidence. It installs nothing and modifies no artifact byte. The cone phase alone writes and
// reads a MEMFS probe through the main page and invokes the native bridge from Blender's console.
// No Blender-frame evaluation. Named phases route network requests.
import { writeFile, readFile } from 'node:fs/promises';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { acceptanceExitCode, auditEvidence, coneRejectionOracle, deferredPreviewOracle, documentResetOracle,
  assertFreshRun, deviceLossOracle, phaseVerdict, startupFailureOracle, parseArgs, parseGlb, pngStats } from './oracles.mjs';

const args = parseArgs(process.argv.slice(2));
for (const name of ['base', 'evidence', 'profile', 'node-modules']) if (!args[name]) throw new Error(`missing --${name}`);
const { chromium } = await import(pathToFileURL(path.join(args['node-modules'], 'playwright', 'index.mjs')).href);
const gpuPattern = new RegExp(args.gpu ?? 'RTX 4090');
const base = args.base;
const evidence = args.evidence;
const only = args.phases ? new Set(args.phases.split(',')) : null;
const report = { schema: 'blr-gui-hardware-acceptance-v1', gpu: gpuPattern.source, started: new Date().toISOString(), base, phases: [], console: [], pageErrors: [], requestFailures: [], badResponses: [], dialogs: [], downloads: [] };
const sha256 = buf => createHash('sha256').update(buf).digest('hex');
const sleep = ms => new Promise(r => setTimeout(r, ms));
const withTimeout = (ms, promise) => Promise.race([promise, new Promise((_, reject) => setTimeout(() => reject(new Error(`timed out after ${ms} ms`)), ms))]);
let shot = 0;
let activePhase = null;

const context = await chromium.launchPersistentContext(args.profile, {
  executablePath: args.chrome ?? '/usr/bin/google-chrome',
  headless: false,
  args: ['--enable-unsafe-webgpu', '--enable-features=Vulkan', '--use-angle=vulkan', '--ignore-gpu-blocklist',
    '--no-first-run', '--no-default-browser-check', '--disable-sync', '--ozone-platform=x11',
    '--window-size=1720,1080', '--window-position=0,0'],
  viewport: { width: 1600, height: 960 },
  acceptDownloads: true,
});
const page = context.pages()[0] ?? await context.newPage();
const workers = [];
const watch = p => {
  p.on('console', m => report.console.push({ type: m.type(), text: m.text().slice(0, 2000), url: m.location()?.url ?? null, phase: activePhase, t: Date.now() }));
  p.on('pageerror', e => report.pageErrors.push({ message: String(e?.message ?? e).slice(0, 2000), phase: activePhase, t: Date.now() }));
  p.on('requestfailed', r => report.requestFailures.push({ url: r.url(), failure: r.failure()?.errorText ?? null, phase: activePhase, t: Date.now() }));
  p.on('response', r => { if (r.status() >= 400) report.badResponses.push({ url: r.url(), status: r.status(), phase: activePhase, t: Date.now() }); });
  p.on('worker', w => { workers.push({ url: w.url(), worker: w, phase: activePhase, t: Date.now() }); w.on('console', m => report.console.push({ type: m.type(), text: m.text().slice(0, 2000), url: w.url(), worker: true, phase: activePhase, t: Date.now() })); });
  p.on('dialog', d => report.dialogs.push({ type: d.type(), message: d.message(), phase: activePhase, t: Date.now() }));
};
watch(page);

let pageCdp = null;
// Raw CDP capture: Playwright's screenshot helpers evaluate inside every frame, which never
// returns while the Blender frame is live, so captures go straight to the compositor.
async function cdpShot(clip) {
  pageCdp ??= await context.newCDPSession(page);
  const params = { format: 'png', captureBeyondViewport: false, fromSurface: true };
  if (clip) params.clip = { ...clip, scale: 1 };
  const { data } = await withTimeout(30_000, pageCdp.send('Page.captureScreenshot', params));
  return Buffer.from(data, 'base64');
}
async function capture(name) {
  shot += 1;
  const file = `${String(shot).padStart(2, '0')}-${name}.png`;
  const buf = await cdpShot(null);
  await writeFile(path.join(evidence, file), buf);
  return { file, sha256: sha256(buf) };
}
async function canvasCapture(name) {
  shot += 1;
  const file = `${String(shot).padStart(2, '0')}-${name}-canvas.png`;
  const box = await page.locator('#blender-gui-host iframe').boundingBox({ timeout: 20_000 });
  if (!box) throw new Error('Blender iframe has no box');
  const buf = await cdpShot({ x: Math.round(box.x), y: Math.round(box.y), width: Math.round(box.width), height: Math.round(box.height) });
  await writeFile(path.join(evidence, file), buf);
  return { file, sha256: sha256(buf), stats: pngStats(buf) };
}
const text = sel => page.locator(sel).textContent({ timeout: 20_000 });
const step = message => console.log(`[step] ${new Date().toISOString()} ${message}`);
const activeRunId = () => page.evaluate(() => window.__blrPlayground?.activeRun ?? null);
async function waitPhase(re, { timeout = 600_000, failOnError = true, settled = false } = {}) {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    const label = (await text('#phase'))?.trim() ?? ''; const state = await page.locator('#phase').getAttribute('data-state');
    if (label !== waitPhase.last) { console.log(`[label] ${new Date().toISOString()} ${state} ${label}`); waitPhase.last = label; }
    const verdict = phaseVerdict({ label, state, activeRun: await activeRunId() }, re, { failOnError, settled });
    if (verdict === 'matched') return { label, state };
    if (verdict === 'error') throw new Error(`phase error: ${label}; note: ${(await text('#runtime-note'))?.trim()}`);
    await sleep(250);
  }
  throw new Error(`timed out waiting for phase ${re}; last ${(await text('#phase'))?.trim()}`);
}
async function phase(name, fn) {
  if (only && !only.has(name)) return;
  activePhase = name;
  const t0 = Date.now(); const record = { name, ok: false };
  report.phases.push(record);
  console.log(`[phase] ${name} start`);
  try { record.details = await fn(record); record.ok = true; }
  catch (error) { record.error = String(error?.stack ?? error).slice(0, 4000); try { record.failureCapture = await capture(`fail-${name}`); } catch {} }
  record.ms = Date.now() - t0;
  console.log(`[phase] ${name} ${record.ok ? 'ok' : 'FAILED'} ${record.ms}ms${record.ok ? '' : ` ${record.error.split('\n')[0]}`}`);
  await writeFile(path.join(evidence, 'acceptance-report.json'), `${JSON.stringify(report, null, 1)}\n`);
  if (!record.ok) throw new Error(`phase ${name} failed`);
}


// Wait for a presented (non-uniform) editor frame, then dismiss Blender's startup splash with a
// real click and Escape, and require the presented frame to change.
async function waitPresented(name, timeout = 60_000) {
  const deadline = Date.now() + timeout;
  let last;
  while (Date.now() < deadline) {
    last = await canvasCapture(name);
    if (last.stats.sampledColors >= 50) return last;
    await sleep(1000);
  }
  throw new Error(`editor canvas stayed uniform: ${JSON.stringify(last?.stats)}`);
}
async function dismissSplash(label) {
  const splash = await waitPresented(`${label}-splash`);
  const box = await page.locator('#blender-gui-host iframe').boundingBox({ timeout: 20_000 });
  await page.mouse.move(box.x + box.width * 0.5, box.y + box.height * 0.25, { steps: 4 });
  await page.mouse.click(box.x + box.width * 0.5, box.y + box.height * 0.25);
  await sleep(300);
  await page.keyboard.press('Escape');
  const deadline = Date.now() + 15_000;
  let after;
  while (Date.now() < deadline) {
    await sleep(800);
    after = await canvasCapture(`${label}-workspace`);
    if (after.sha256 !== splash.sha256 && after.stats.sampledColors >= 50) return { splash, workspace: after };
  }
  throw new Error('splash dismissal did not change the presented editor frame');
}
let exitCode = 1;
try {
  await phase('identity', async () => {
    const cdp = await context.browser()?.newBrowserCDPSession?.() ?? await context.newCDPSession(page);
    const info = await cdp.send('SystemInfo.getInfo');
    const version = await cdp.send('Browser.getVersion');
    const devices = info.gpu.devices.map(d => ({ vendor: d.vendorString, device: d.deviceString, vendorId: d.vendorId, deviceId: d.deviceId, driver: d.driverVersion }));
    if (!devices.some(d => gpuPattern.test(d.device) && d.vendorId === 0x10de)) throw new Error(`no NVIDIA ${gpuPattern.source} device: ${JSON.stringify(devices)}`);
    if (!devices.some(d => /Vulkan/.test(d.device))) throw new Error('renderer is not ANGLE/Vulkan');
    if (devices.length !== 1) throw new Error(`expected the ${gpuPattern.source} as the sole GPU device: ${JSON.stringify(devices)}`);
    return { product: version.product, devices, featureStatus: { webgpu: info.gpu.featureStatus?.webgpu, vulkan: info.gpu.featureStatus?.vulkan } };
  });

  await phase('startup', async () => {
    await page.goto(base, { waitUntil: 'load' });
    const ready = await waitPhase(/^Ready$/, { timeout: 180_000 });
    const isolation = await page.evaluate(() => ({ coi: crossOriginIsolated, sab: typeof SharedArrayBuffer, sw: navigator.serviceWorker?.controller?.scriptURL ?? null, secure: isSecureContext }));
    if (!isolation.coi || !isolation.sw?.endsWith('/blr/coi-serviceworker.js')) throw new Error(`isolation: ${JSON.stringify(isolation)}`);
    const pressed = await page.locator('#mode-blender').getAttribute('aria-pressed');
    const adapter = await page.evaluate(async () => { const a = await navigator.gpu.requestAdapter(); return a ? { vendor: a.info.vendor, architecture: a.info.architecture, device: a.info.device, description: a.info.description, isFallbackAdapter: a.info.isFallbackAdapter } : null; });
    if (!adapter || adapter.vendor !== 'nvidia' || adapter.isFallbackAdapter) throw new Error(`main-frame adapter: ${JSON.stringify(adapter)}`);
    return { ready, isolation, modeBlenderPressed: pressed, mainFrameAdapter: adapter, modeHelp: (await text('#mode-help'))?.trim(), capture: await capture('ready') };
  });

  // ---- shared helpers for the lifecycle phases ----
  async function viewportPoint(fx = 0.38, fy = 0.42) {
    const box = await page.locator('#blender-gui-host iframe').boundingBox();
    if (!box) throw new Error('Blender iframe is not visible');
    return { x: box.x + box.width * fx, y: box.y + box.height * fy, box };
  }
  // Focus reaches the Blender canvas only through real input; a click on empty 3D-viewport space
  // (lower left of the default layout) focuses it and deselects, leaving the active object.
  async function hoverViewport(fx = 0.2, fy = 0.74) {
    const p = await viewportPoint(fx, fy);
    await page.mouse.move(p.x, p.y, { steps: 4 });
    await page.mouse.click(p.x, p.y);
    await sleep(400);
    return p;
  }
  async function keys(sequence, gap = 180) {
    for (const key of sequence) { await page.keyboard.press(key); await sleep(gap); }
  }
  const note = async () => (await text('#runtime-note'))?.trim() ?? '';
  async function waitNote(re, timeout = 120_000) {
    const deadline = Date.now() + timeout;
    while (Date.now() < deadline) { const n = await note(); if (re.test(n)) return n; await sleep(250); }
    throw new Error(`timed out waiting for note ${re}; last: ${await note()}`);
  }
  async function enabled(sel, timeout = 60_000) {
    await page.locator(sel).waitFor({ state: 'visible', timeout });
    const deadline = Date.now() + timeout;
    while (Date.now() < deadline) { if (await page.locator(sel).isEnabled()) return; await sleep(200); }
    throw new Error(`${sel} stayed disabled`);
  }
  async function snapshotAndDownload(label) {
    await toBlenderMode();
    await enabled('#snapshot-glb');
    await page.click('#snapshot-glb');
    const n = await waitNote(/^GLB snapshot updated from the generated scene objects/);
    const [download] = await Promise.all([page.waitForEvent('download', { timeout: 30_000 }), page.click('#download-scene')]);
    const file = path.join(evidence, `${label}.glb`);
    await download.saveAs(file);
    const bytes = await readFile(file);
    const glb = parseGlb(bytes);
    report.downloads.push({ label, file: path.basename(file), bytes: bytes.byteLength, sha256: sha256(bytes) });
    return { note: n, file: path.basename(file), sha256: sha256(bytes), ...glb, previewCapture: await capture(`${label}-glb-preview`) };
  }
  async function toBlenderMode() {
    if ((await page.locator('#mode-blender').getAttribute('aria-pressed')) !== 'true') await page.click('#mode-blender');
    await page.locator('#blender-gui-host').waitFor({ state: 'visible' });
    for (const id of ['orbit-left', 'orbit-right', 'zoom-in', 'zoom-out', 'pan-left', 'pan-right', 'preview-reset']) {
      if (await page.locator(`#${id}`).isVisible()) throw new Error(`inactive GLB control is visible: ${id}`);
    }
    await sleep(1500);
  }
  async function runCurrent(re = /^Complete · editable Blender scene$/, timeout = 600_000) {
    await enabled('#run-button', 120_000);
    const runBeforeClick = await activeRunId();
    await page.click('#run-button');
    assertFreshRun(runBeforeClick, await activeRunId());
    return waitPhase(re, { timeout, settled: true });
  }
  async function setSource(source) {
    await page.locator('#source-editor').fill(source);
    await sleep(300);
  }

  async function downloadScene(label) {
    await enabled('#download-scene');
    const [download] = await Promise.all([page.waitForEvent('download'), page.click('#download-scene')]);
    const file = path.join(evidence, `${label}.glb`);
    await download.saveAs(file);
    const bytes = await readFile(file);
    const result = { file: path.basename(file), sha256: sha256(bytes), ...parseGlb(bytes) };
    report.downloads.push({ label, file: result.file, bytes: bytes.length, sha256: result.sha256 });
    return result;
  }

  await phase('deferred-preview-race', async record => {
    await page.click('#mode-glb');
    await page.selectOption('#language-select', 'rust');
    await page.selectOption('#example-select', 'tower');
    const appUrl = new URL(await page.locator('script[src*="app.js"]').getAttribute('src'), base);
    const graph = appUrl.searchParams.get('blr_app');
    if (!/^[a-f0-9]{64}$/.test(graph ?? '')) throw new Error('missing app graph revision');
    const viewerUrl = new URL(`vendor/model-viewer.min.js?blr_app=${graph}`, base).href;
    const cdp = await context.newCDPSession(page);
    await cdp.send('Network.setBypassServiceWorker', { bypass: true });
    await cdp.send('Network.setCacheDisabled', { cacheDisabled: true });
    let release; let heldRequests = 0; let released = false;
    const gate = new Promise(resolve => { release = resolve; });
    const route = async r => { heldRequests++; await gate; await r.continue(); };
    await context.route(viewerUrl, route);
    try {
      await page.click('#run-button');
      const firstPending = (await waitPhase(/^Preparing mesh preview$/)).label;
      const deadline = Date.now() + 10_000;
      while (!heldRequests && Date.now() < deadline) await sleep(50);
      if (heldRequests !== 1) throw new Error(`expected one held viewer request, got ${heldRequests}`);
      await page.click('#cancel-button');
      const canceled = (await waitPhase(/^Canceled$/)).label;
      await page.selectOption('#example-select', 'orbiting_ring');
      await page.click('#run-button');
      const secondPending = (await waitPhase(/^Preparing mesh preview$/)).label;
      const heldBeforeRelease = !released && heldRequests === 1;
      released = true; release();
      const done = await waitPhase(/^Complete$/);
      const observe = async () => ({
        stats: { objects: await text('#stat-objects'), vertices: await text('#stat-vertices'), triangles: await text('#stat-triangles') },
        viewerAlt: await page.locator('#preview-host model-viewer').getAttribute('alt'),
        status: await page.locator('#preview-host .blr-scene-preview-status').textContent(),
        badge: (await text('#preview-badge'))?.trim(), diagnostics: await text('#diagnostics'),
      });
      const before = await observe();
      const download = await downloadScene('race-second-scene');
      // Beyond the abandoned preview's 15-second deadline, no late state may replace scene two.
      await sleep(16_000);
      const after = await observe();
      const again = await downloadScene('race-second-scene-stable');
      const o = { viewerUrl, heldRequests, firstPending, canceled, secondPending, heldBeforeRelease, done,
        ...after, meshes: download.meshes, download, stable: JSON.stringify(before) === JSON.stringify(after)
          && download.sha256 === again.sha256 && (await text('#phase'))?.trim() === done.label };
      record.details = o;
      deferredPreviewOracle(o);
      return { ...o, capture: await capture('deferred-preview-second-scene') };
    } finally {
      release();
      await context.unroute(viewerUrl, route);
      await cdp.send('Network.setBypassServiceWorker', { bypass: false });
      await cdp.send('Network.setCacheDisabled', { cacheDisabled: false });
      await cdp.detach();
    }
  });

  await phase('gui-startup-503', async record => {
    await page.click('#mode-blender');
    await page.selectOption('#example-select', 'tower');
    await page.selectOption('#language-select', 'rust');
    const url = new URL('runtime/gui/manifest.json', base).href;
    let attempts = 0;
    const route = async r => {
      attempts++;
      if (attempts !== 1) return r.continue();
      await r.fulfill({ status: 503, contentType: 'text/plain', body: 'GPU acceptance: transient GUI manifest failure' });
    };
    await context.route(url, route);
    try {
      await page.click('#run-button');
      const done = await waitPhase(/^Complete · GLB fallback$/, { failOnError: false });
      const download = await downloadScene('startup-503-fallback');
      const o = { attempts, url, done, note: await note(), diagnostics: await text('#diagnostics'),
        stats: { objects: await text('#stat-objects') }, meshes: download.meshes, download,
        frames: await page.locator('#blender-gui-host iframe').count() };
      record.details = o;
      startupFailureOracle(o);
      return { ...o, capture: await capture('gui-startup-503-fallback') };
    } finally { await context.unroute(url, route); }
  });

  await phase('editor-start', async () => {
    await page.click('#mode-blender');
    await page.click('#start-blender');
    const ready = await waitPhase(/^Blender editor ready$/, { timeout: 600_000 });
    step('editor ready; probing workers');
    const startup = await dismissSplash('editor');
    // Emscripten pthreads appear as many blob workers whose loops may never yield; probe all in
    // parallel with a bound and keep only the adapters that answered.
    const probes = await Promise.allSettled(workers.map(w => withTimeout(8_000, w.worker.evaluate(async () => {
      if (!self.navigator?.gpu) return null;
      const a = await navigator.gpu.requestAdapter();
      return a ? { vendor: a.info.vendor, architecture: a.info.architecture, device: a.info.device, description: a.info.description, isFallbackAdapter: a.info.isFallbackAdapter } : null;
    })).then(adapter => ({ url: w.url.replace(/[?].*$/, ''), adapter }))));
    const answered = probes.filter(r => r.status === 'fulfilled' && r.value.adapter).map(r => r.value);
    const owner = { workers: workers.length, answered: answered.length, unanswered: probes.filter(r => r.status === 'rejected').length,
      adapters: [...new Map(answered.map(a => [JSON.stringify(a.adapter), a.adapter])).values()],
      urls: [...new Set(answered.map(a => a.url))] };
    step(`worker probe ${JSON.stringify(owner)}`);
    if (!owner.adapters.length || owner.adapters.some(a => a.vendor !== 'nvidia' || a.isFallbackAdapter)) throw new Error(`Blender worker adapters: ${JSON.stringify(owner)}`);
    step('canvas capture');
    const canvas = await canvasCapture('editor-ready');
    step('canvas captured');
    if (canvas.stats.sampledColors < 50) throw new Error(`editor canvas looks blank: ${JSON.stringify(canvas.stats)}`);
    return { ready, note: (await text('#runtime-note'))?.trim(), workerAdapters: owner, startup, canvas, capture: await capture('editor-ready') };
  });

  await phase('rust-tower', async () => {
    await page.selectOption('#example-select', 'tower');
    await page.selectOption('#language-select', 'rust');
    await page.click('#run-button');
    const done = await waitPhase(/^Complete · editable Blender scene$/, { timeout: 600_000 });
    const stats = { objects: await text('#stat-objects'), vertices: await text('#stat-vertices'), triangles: await text('#stat-triangles'), version: await text('#stat-version') };
    if (stats.objects !== '9' || stats.vertices !== '73' || stats.triangles !== '110' || stats.version !== '5.2.2') throw new Error(`tower summary: ${JSON.stringify(stats)}`);
    await sleep(2000);
    const canvas = await canvasCapture('tower');
    return { done, stats, note: (await text('#runtime-note'))?.trim(), canvas };
  });
  const statsNow = async () => ({ objects: await text('#stat-objects'), vertices: await text('#stat-vertices'), triangles: await text('#stat-triangles') });
  const diagnosticsText = async () => (await page.locator('#diagnostics').textContent()) ?? '';
  const close = (a, b, eps = 1e-4) => Math.abs(a - b) <= eps;
  let baseline = null;
  let edited = null;
  let userDuplicates = new Set();

  await phase('snapshot-baseline', async () => {
    baseline = await snapshotAndDownload('rust-tower-baseline');
    if (baseline.meshes.length !== 9 || new Set(baseline.meshes.map(m => m.name)).size !== 9) throw new Error(`baseline GLB meshes: ${baseline.meshes.map(m => m.name)}`);
    const totals = baseline.meshes.reduce((t, m) => [t[0] + m.vertices, t[1] + m.triangles], [0, 0]);
    if (totals[0] !== 73 || totals[1] !== 110) throw new Error(`baseline GLB totals ${totals}`);
    return baseline;
  });

  await phase('rust-cone-rejection', async record => {
    await toBlenderMode();
    const before = await snapshotAndDownload('before-cone-rejection');
    await toBlenderMode();
    const commands = { schema: 'blr-scene-commands-v1', objects: [{
      kind: 'cone', name: 'rejected cone', radius1: 1.0, radius2: 0.00001, depth: 2.0,
    }] };
    // This phase deliberately bypasses frontend validation. The Python console runs on Blender's
    // owner thread and calls the exact built-in used by session_driver._execute for create.
    // Publishing a second transport request would desynchronize the app's request sequence.
    const probePath = '/blr_gui/cone-probe.py';
    const resultPath = '/blr_gui/cone-observation.json';
    const temporaryPath = `${resultPath}.tmp`;
    const source = [
      'import json, os, bpy, _blr_browser_probe',
      'def inventory():',
      '    return {"objects": [{"name": o.name, "identity": o.as_pointer(), "uid": o.session_uid,',
      '        "type": o.type, "data": o.data.as_pointer() if o.data else None,',
      '        "matrix": [list(row) for row in o.matrix_world]}',
      '        for o in sorted(bpy.data.objects, key=lambda o: o.name)],',
      '        "meshes": [{"name": m.name, "identity": m.as_pointer(), "uid": m.session_uid,',
      '        "users": m.users, "vertices": [list(v.co) for v in m.vertices],',
      '        "edges": [list(e.vertices) for e in m.edges],',
      '        "polygons": [list(p.vertices) for p in m.polygons]}',
      '        for m in sorted(bpy.data.meshes, key=lambda m: m.name)]}',
      `commands = json.loads(${JSON.stringify(JSON.stringify(commands))})`,
      'observation = {"entry": "_blr_browser_probe.create_gui_scene", "commands": commands, "before": inventory(), "returned": False, "error": None}',
      'try:',
      '    _blr_browser_probe.create_gui_scene(json.dumps(commands))',
      '    observation["returned"] = True',
      'except Exception as error:',
      '    observation["error"] = str(error)',
      '    observation["errorType"] = type(error).__name__',
      'observation["after"] = inventory()',
      `with open(${JSON.stringify(temporaryPath)}, "w") as output:`,
      '    json.dump(observation, output, sort_keys=True)',
      `os.replace(${JSON.stringify(temporaryPath)}, ${JSON.stringify(resultPath)})`,
      '',
    ].join('\n');
    await page.evaluate(({ probePath, resultPath, temporaryPath, source }) => {
      const fs = document.querySelector('#blender-gui-host iframe').contentWindow.Module.FS;
      if ([probePath, resultPath, temporaryPath].some(p => fs.analyzePath(p).exists)) throw new Error('cone probe paths already exist');
      fs.writeFile(probePath, new TextEncoder().encode(source));
    }, { probePath, resultPath, temporaryPath, source });
    let native;
    try {
      await hoverViewport();
      await keys(['Shift+F4'], 1000);
      await page.keyboard.type(`exec(compile(open('${probePath}').read(), '${probePath}', 'exec'), {})`, { delay: 30 });
      await page.keyboard.press('Enter');
      const deadline = Date.now() + 30_000;
      while (!native && Date.now() < deadline) {
        native = await page.evaluate(resultPath => {
          const fs = document.querySelector('#blender-gui-host iframe').contentWindow.Module.FS;
          return fs.analyzePath(resultPath).exists ? JSON.parse(fs.readFile(resultPath, { encoding: 'utf8' })) : null;
        }, resultPath);
        if (!native) await sleep(250);
      }
      if (!native) throw new Error('native cone probe produced no observation');
      await writeFile(path.join(evidence, 'cone-native-observation.json'), `${JSON.stringify(native, null, 1)}\n`);
    } finally {
      await keys(['Shift+F5'], 1000);
      await page.evaluate(paths => {
        const fs = document.querySelector('#blender-gui-host iframe').contentWindow.Module.FS;
        for (const p of paths) if (fs.analyzePath(p).exists) fs.unlink(p);
        if (paths.some(p => fs.analyzePath(p).exists)) throw new Error('cone probe cleanup left files');
      }, [probePath, resultPath, temporaryPath]);
    }
    const o = { native, baselineSha256: baseline.sha256, before,
      stats: await statsNow(), frames: await page.locator('#blender-gui-host iframe').count(),
      badge: (await text('#preview-badge'))?.trim(), pageErrors: report.pageErrors };
    o.after = await snapshotAndDownload('after-cone-rejection');
    record.details = o;
    coneRejectionOracle(o);
    await toBlenderMode();
    return o;
  });

  await phase('viewport-orbit', async () => {
    await toBlenderMode();
    const before = await canvasCapture('before-orbit');
    const p = await hoverViewport();
    await page.mouse.down({ button: 'middle' });
    await page.mouse.move(p.x + 160, p.y + 60, { steps: 12 });
    await page.mouse.up({ button: 'middle' });
    await sleep(1500);
    const after = await canvasCapture('after-orbit');
    if (before.sha256 === after.sha256) throw new Error('middle-drag orbit did not change the presented viewport');
    return { before, after };
  });

  await phase('edit-translate', async () => {
    await hoverViewport();
    await keys(['a']);
    await keys(['g', 'x', '1', 'Enter'], 250);
    await sleep(1500);
    const canvas = await canvasCapture('after-translate');
    edited = await snapshotAndDownload('rust-tower-edited');
    const byName = new Map(baseline.meshes.map(m => [m.name, m]));
    const problems = [];
    for (const m of edited.meshes) {
      const b = byName.get(m.name);
      if (!b) { problems.push(`unexpected mesh ${m.name}`); continue; }
      if (!close(m.min[0], b.min[0] + 1) || !close(m.max[0], b.max[0] + 1)) problems.push(`${m.name} X not +1`);
      for (const axis of [1, 2]) if (!close(m.min[axis], b.min[axis]) || !close(m.max[axis], b.max[axis])) problems.push(`${m.name} axis ${axis} changed`);
      if (m.vertices !== b.vertices || m.triangles !== b.triangles) problems.push(`${m.name} topology changed`);
    }
    if (new Set(edited.meshes.map(m => m.name)).size !== 9) problems.push('edited GLB mesh names are not 9 distinct generated meshes');
    if (edited.meshes.length !== 9 || problems.length) throw new Error(`edit oracle: ${edited.meshes.length} meshes; ${problems.join('; ')}`);
    return { canvas, edited: { sha256: edited.sha256, meshes: edited.meshes.length } };
  });

  await phase('edit-mode-reset-guard', async () => {
    await toBlenderMode();
    // Click a tower floor so a generated mesh is the active object, then enter Edit Mode.
    await hoverViewport(0.42, 0.38);
    await keys(['Tab']);
    await sleep(1500);
    const canvas = await canvasCapture('edit-mode');
    await enabled('#clear-generated');
    await page.click('#clear-generated');
    const rejected = await waitNote(/Existing Blender contents remain available for inspection\.$|^Cleared \d+ generated object/);
    if (/^Cleared/.test(rejected)) throw new Error(`reset was not rejected (Edit Mode not entered): ${rejected}`);
    if (!/exit Edit Mode before resetting/i.test(rejected)) throw new Error(`unexpected reset rejection: ${rejected}`);
    if (await text('#stat-objects') !== '9') throw new Error('rejected reset changed the scene summary');
    await hoverViewport();
    await keys(['Tab']);
    await sleep(1500);
    return { rejected, canvas, objectModeCapture: await canvasCapture('object-mode-again') };
  });

  await phase('linked-duplicate-reset', async () => {
    await toBlenderMode();
    await hoverViewport();
    await keys(['a']);
    await keys(['Alt+d'], 400);
    await keys(['x', '3', 'Enter'], 250);
    await sleep(1500);
    const canvas = await canvasCapture('linked-duplicates');
    await enabled('#clear-generated');
    await page.click('#clear-generated');
    const cleared = await waitNote(/^Cleared \d+ generated objects?\./);
    const m = /^Cleared (\d+) generated objects?\.(?: Kept (\d+) generated datablocks? still used by other Blender data\.)? User-created Blender objects remain\.$/.exec(cleared);
    if (!m || m[1] !== '9' || !(Number(m[2]) >= 9)) throw new Error(`reset oracle: ${cleared}`);
    const diag = (await diagnosticsText()).split('\n').filter(l => l.startsWith('[Blender UI] Cleared generated objects')).at(-1);
    if (diag !== `[Blender UI] Cleared generated objects · removed 9 · missing 0 · relinquished ${m[2]}.`) throw new Error(`reset diagnostic: ${diag}`);
    await sleep(1500);
    return { cleared, removed: Number(m[1]), relinquished: Number(m[2]), diagnostic: diag, canvas, afterResetCapture: await canvasCapture('after-reset') };
  });

  const inspectSource = [
    'import json', 'import bpy', '',
    'rows = []',
    'for obj in sorted(bpy.context.scene.objects, key=lambda o: o.name):',
    '    data = obj.data',
    '    rows.append({"name": obj.name, "type": obj.type, "data": data.name if data else None,',
    '                 "data_users": data.users if data else None, "x": round(obj.location.x, 4),',
    '                 "y": round(obj.location.y, 4), "z": round(obj.location.z, 4)})',
    'print("BLR_INSPECT " + json.dumps({"mode": bpy.context.mode, "objects": rows,',
    '      "meshes": sorted(m.name for m in bpy.data.meshes)}, sort_keys=True))', '',
  ].join('\n');
  async function inspect(label) {
    await page.selectOption('#language-select', 'python');
    await setSource(inspectSource);
    await runCurrent(/^Complete/);
    const line = (await diagnosticsText()).split('\n').filter(l => l.includes('BLR_INSPECT ')).at(-1);
    if (!line) throw new Error('inspection printed no BLR_INSPECT line');
    const data = JSON.parse(line.slice(line.indexOf('BLR_INSPECT ') + 'BLR_INSPECT '.length));
    await writeFile(path.join(evidence, `${label}.json`), `${JSON.stringify(data, null, 1)}\n`);
    return data;
  }

  await phase('python-inspect-after-reset', async () => {
    const data = await inspect('inspect-after-reset');
    const names = new Set(baseline.meshes.map(m => m.name));
    const dupes = data.objects.filter(o => o.type === 'MESH' && /\.\d{3}$/.test(o.name) && names.has(o.name.replace(/\.\d{3}$/, '')));
    const problems = [];
    if (dupes.length !== 9) problems.push(`expected 9 linked duplicates, found ${dupes.length}`);
    if (new Set(dupes.map(o => o.data)).size !== dupes.length) problems.push('duplicates do not keep distinct generated meshes');
    for (const o of dupes) if (o.data_users !== 1) problems.push(`${o.name} mesh users ${o.data_users}`);
    if (data.objects.some(o => names.has(o.name))) problems.push('a generated object survived reset');
    if (problems.length) throw new Error(problems.join('; '));
    userDuplicates = new Set(dupes.map(o => o.name));
    return { mode: data.mode, objects: data.objects.length, duplicates: dupes.map(o => ({ name: o.name, data: o.data, x: o.x })) };
  });

  await phase('python-tower-parity', async () => {
    await page.selectOption('#language-select', 'python');
    await page.click('#reset-button');
    await sleep(500);
    const done = await runCurrent();
    const stats = await statsNow();
    if (stats.objects !== '9') throw new Error(`python tower stats ${JSON.stringify(stats)}`);
    const py = await snapshotAndDownload('python-tower');
    const byName = new Map(baseline.meshes.map(m => [m.name, m]));
    const problems = [];
    for (const m of py.meshes) {
      const b = byName.get(m.name.replace(/\.\d{3}$/, '')) ?? byName.get(m.name);
      if (!b) { problems.push(`unmatched ${m.name}`); continue; }
      for (const axis of [0, 1, 2]) if (!close(m.min[axis], b.min[axis], 1e-3) || !close(m.max[axis], b.max[axis], 1e-3)) problems.push(`${m.name} axis ${axis}`);
      if (m.vertices !== b.vertices || m.triangles !== b.triangles) problems.push(`${m.name} topology`);
    }
    if (py.meshes.length !== 9 || problems.length) throw new Error(`parity: ${problems.join('; ')}`);
    return { done, stats, sha256: py.sha256, meshNames: py.meshes.map(m => m.name) };
  });

  await phase('rust-replace', async () => {
    await toBlenderMode();
    await page.selectOption('#language-select', 'rust');
    await page.click('#reset-button');
    await sleep(500);
    const done = await runCurrent();
    const stats = await statsNow();
    if (stats.objects !== '9') throw new Error(`rust replace stats ${JSON.stringify(stats)}`);
    const data = await inspect('inspect-after-replace');
    // Blender suffixes the new names; the user's linked duplicates keep theirs.
    const towerNames = new Set(baseline.meshes.map(m => m.name));
    const live = data.objects.filter(o => o.type === 'MESH' && !userDuplicates.has(o.name) && towerNames.has(o.name.replace(/\.\d{3}$/, '')));
    const problems = [];
    if (live.length !== 9 || new Set(live.map(o => o.name.replace(/\.\d{3}$/, ''))).size !== 9) problems.push(`replacement left ${live.length} generated tower objects`);
    if (new Set(live.map(o => o.data)).size !== live.length || live.some(o => o.data_users !== 1)) problems.push('replacement objects do not own distinct meshes');
    const kept = data.objects.filter(o => userDuplicates.has(o.name)).length;
    if (kept !== userDuplicates.size) problems.push(`replacement kept ${kept} of ${userDuplicates.size} user duplicates`);
    if (problems.length) throw new Error(problems.join('; '));
    await page.selectOption('#language-select', 'rust');
    await page.click('#reset-button');
    return { done, stats, objects: data.objects.length, meshCount: data.meshes.length };
  });


  await phase('document-load', async () => {
    await toBlenderMode();
    await page.selectOption('#language-select', 'rust');
    await page.click('#reset-button');
    if (await text('#stat-objects') !== '9') { await runCurrent(); }
    await hoverViewport(0.4, 0.5);
    await keys(['Control+n'], 900);
    const menu = await canvasCapture('new-file-menu');
    await keys(['g'], 1200);
    const prompt = await canvasCapture('new-file-prompt');
    // "Don't Save" in the save-changes prompt Blender opens at the cursor.
    const dont = await viewportPoint(0.339, 0.571);
    await page.mouse.move(dont.x, dont.y, { steps: 4 });
    await page.mouse.click(dont.x, dont.y);
    const resumed = await waitNote(/^Blender editor bridge resumed after the document change\./, 120_000);
    const diag = (await diagnosticsText()).split('\n').filter(l => /Document changed|resumed after document load/.test(l));
    if (!diag.some(l => l.startsWith('[Blender UI] Document changed; previous generated-scene lease cleared')) || !diag.includes('[Blender UI] Editor bridge resumed after document load.')) throw new Error(`document-load diagnostics: ${JSON.stringify(diag)}`);
    if (!(await page.locator('#snapshot-glb').isDisabled())) throw new Error('snapshot stayed enabled after the document load cleared the lease');
    const loadBadge = (await text('#preview-badge'))?.trim();
    if (/scene ready/i.test(loadBadge ?? '')) throw new Error(`document-load badge: ${JSON.stringify(loadBadge)}`);
    await sleep(1500);
    const loaded = await canvasCapture('new-document');
    await page.selectOption('#language-select', 'rust');
    const done = await runCurrent();
    const stats = await statsNow();
    if (stats.objects !== '9') throw new Error(`post-load run stats ${JSON.stringify(stats)}`);
    const data = await inspect('inspect-after-document-load');
    if (data.objects.some(o => /\.\d{3}$/.test(o.name))) throw new Error('objects from the previous document survived the load');
    await page.selectOption('#language-select', 'rust');
    await page.click('#reset-button');
    return { menu, prompt, resumed, badge: loadBadge, diagnostics: diag, loaded, done, stats, objectsAfterLoad: data.objects.map(o => o.name) };
  });

  await phase('document-load-reset', async record => {
    await toBlenderMode();
    if (!report.phases.some(p => p.name === 'document-load' && p.ok)) throw new Error('document-load evidence is required');
    // The preceding Python inspection replaces the lease. Establish a fresh Rust lease before
    // testing reset, so this phase cannot pass by clearing an empty inspection result.
    await page.selectOption('#language-select', 'rust');
    await page.click('#reset-button');
    const established = await runCurrent();
    const before = await snapshotAndDownload('document-reset-baseline');
    const beforeNames = before.meshes.map(m => m.name);
    if (beforeNames.length !== 9) throw new Error(`post-load reset baseline has ${beforeNames.length} meshes`);
    await toBlenderMode();
    await enabled('#clear-generated');
    await page.click('#clear-generated');
    const resetNote = await waitNote(/^Cleared \d+ generated objects?\.|Existing Blender contents remain available for inspection\.$|state is uncertain/);
    record.details = { note: resetNote, diagnostics: await diagnosticsText() };
    if (!/^Cleared 9 generated objects\./.test(resetNote)) throw new Error(`post-load reset: ${resetNote}`);
    const diagnostic = (await diagnosticsText()).split('\n').filter(l => l.startsWith('[Blender UI] Cleared generated objects')).at(-1);
    const guards = { snapshotDisabled: await page.locator('#snapshot-glb').isDisabled(),
      clearDisabled: await page.locator('#clear-generated').isDisabled(),
      frames: await page.locator('#blender-gui-host iframe').count(), badge: (await text('#preview-badge'))?.trim() };
    const canvas = await canvasCapture('document-load-reset');
    const after = await inspect('inspect-after-document-reset');
    await page.selectOption('#language-select', 'rust');
    await page.click('#reset-button');
    const recovered = await runCurrent();
    const o = { established, before, note: resetNote, diagnostic, beforeNames, after, ...guards, recovered, canvas };
    record.details = o;
    documentResetOracle(o);
    return o;
  });

  await phase('python-cancel', async () => {
    await toBlenderMode();
    await page.selectOption('#language-select', 'python');
    await setSource('while True:\n    pass\n');
    await enabled('#run-button');
    await page.click('#run-button');
    await page.locator('#cancel-button').waitFor({ state: 'visible', timeout: 120_000 });
    const deadline = Date.now() + 120_000;
    while (Date.now() < deadline && !/close Blender/.test((await text('#cancel-button')) ?? '')) await sleep(200);
    const label = (await text('#cancel-button'))?.trim();
    if (!/close Blender/.test(label)) throw new Error(`cancel button never offered closing Blender: ${label}`);
    await sleep(2000);
    page.once('dialog', d => d.accept());
    await page.click('#cancel-button');
    const stopped = await waitNote(/^Python stopped by closing Blender\./, 60_000);
    const phaseLabel = (await text('#phase'))?.trim();
    if (phaseLabel !== 'Canceled') throw new Error(`phase after cancel: ${phaseLabel}`);
    await sleep(1000);
    if (await page.locator('#blender-gui-host iframe').count() !== 0) throw new Error('editor iframe survived Python cancellation');
    await page.click('#reset-button');
    await page.selectOption('#language-select', 'rust');
    await page.click('#reset-button');
    await toBlenderMode();
    await enabled('#start-blender');
    await page.click('#start-blender');
    await waitPhase(/^Blender editor ready$/, { timeout: 600_000 });
    const restarted = await dismissSplash('post-cancel');
    const done = await runCurrent();
    const stats = await statsNow();
    if (stats.objects !== '9') throw new Error(`post-cancel run stats ${JSON.stringify(stats)}`);
    return { cancelLabel: label, stopped, phaseLabel, restarted, done, stats };
  });

  await phase('close-cancel-confirm-retry', async () => {
    await toBlenderMode();
    await page.selectOption('#language-select', 'rust');
    page.once('dialog', d => d.dismiss());
    await page.click('#close-blender');
    await sleep(1000);
    if (await page.locator('#blender-gui-host iframe').count() !== 1) throw new Error('dismissed Close removed the editor');
    const kept = await text('#start-blender');
    page.once('dialog', d => d.accept());
    await page.click('#close-blender');
    const closed = await waitNote(/^Blender editor closed\./);
    await sleep(1000);
    const frames = await page.locator('#blender-gui-host iframe').count();
    if (frames !== 0) throw new Error(`editor iframe still present after Close (${frames})`);
    await toBlenderMode();
    await enabled('#start-blender');
    await page.click('#start-blender');
    await waitPhase(/^Blender editor ready$/, { timeout: 600_000 });
    const restarted = await dismissSplash('retry');
    const done = await runCurrent();
    const stats = await statsNow();
    if (stats.objects !== '9') throw new Error(`retry run stats ${JSON.stringify(stats)}`);
    await sleep(1500);
    return { keptLabel: kept, closed, restarted, done, stats, canvas: await canvasCapture('after-retry') };
  });

  await phase('device-loss', async () => {
    // The GPU process of the Chrome instance that owns this run's profile, never another browser.
    // Chrome rewrites its process title, so the arguments may be joined by spaces, not NULs.
    const pids = execFileSync('pgrep', ['-f', args.profile]).toString().trim().split('\n')
      .filter(pid => { try { return /(?:^|[\s\0])--type=gpu-process(?:[\s\0]|$)/.test(readFileSync(`/proc/${pid}/cmdline`, 'utf8')); } catch { return false; } });
    if (pids.length !== 1) throw new Error(`expected one owned GPU process, found ${pids.length}`);
    process.kill(Number(pids[0]), 'SIGKILL');
    const fatal = await waitNote(/Blender scene state is uncertain\. The editor remains open; close it explicitly/, 120_000);
    if (!/WebGPU device was lost/.test(fatal)) throw new Error(`fatal note does not name device loss: ${fatal}`);
    const guard = { snapshotDisabled: await page.locator('#snapshot-glb').isDisabled(), clearDisabled: await page.locator('#clear-generated').isDisabled(), startDisabled: await page.locator('#start-blender').isDisabled(), modeHelp: (await text('#mode-help'))?.trim(), badge: (await text('#preview-badge'))?.trim(), phase: await text('#phase'), phaseState: await page.locator('#phase').getAttribute('data-state'), statsLabel: await text('#scene-stats-label'), statsAriaLabel: await page.locator('.scene-stats').getAttribute('aria-label') };
    if (!guard.snapshotDisabled || !guard.clearDisabled || !guard.startDisabled) throw new Error(`unavailable guard: ${JSON.stringify(guard)}`);
    if (/scene ready/i.test(guard.badge ?? '') || !/state uncertain/i.test(guard.badge ?? '')) throw new Error(`device-loss badge: ${JSON.stringify(guard.badge)}`);
    deviceLossOracle(guard);
    const lostCapture = await capture('device-lost');
    await toBlenderMode();
    page.once('dialog', d => d.accept());
    await page.click('#close-blender');
    await waitNote(/^Blender editor closed\./);
    await toBlenderMode();
    await enabled('#start-blender');
    await page.click('#start-blender');
    await waitPhase(/^Blender editor ready$/, { timeout: 600_000 });
    const restarted = await dismissSplash('post-loss');
    const done = await runCurrent();
    const stats = await statsNow();
    if (stats.objects !== '9') throw new Error(`post-loss run stats ${JSON.stringify(stats)}`);
    await sleep(1500);
    return { killedGpuPid: Number(pids[0]), fatal, guard, lostCapture, restarted, done, stats, canvas: await canvasCapture('after-device-loss-recovery') };
  });

  await phase('evidence-audit', async () => {
    const lines = (await readFile(path.join(evidence, 'server-requests.jsonl'), 'utf8')).split('\n').filter(Boolean).map(l => JSON.parse(l));
    return auditEvidence(lines, report);
  });
  ({ complete: report.complete, exitCode } = acceptanceExitCode(report.phases));
} catch (error) {
  report.fatal = String(error?.stack ?? error).slice(0, 4000);
  console.log(`[fatal] ${report.fatal.split('\n')[0]}`);
} finally {
  report.diagnostics = await page.locator('#diagnostics').textContent().catch(() => null);
  report.finished = new Date().toISOString();
  report.exitCode = exitCode;
  await writeFile(path.join(evidence, 'acceptance-report.json'), `${JSON.stringify(report, null, 1)}\n`);
  await context.close().catch(() => {});
}
process.exit(exitCode);
