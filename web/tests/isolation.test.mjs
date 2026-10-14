import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'node:test';
import vm from 'node:vm';

const source = await readFile(new URL('../site/isolation.js', import.meta.url), 'utf8');
const baseHref = 'https://blr.test/blr/runtime-frame.html?lang=rust&run=a%2Fb#scene';
const scriptUrl = 'https://blr.test/blr/isolation.js';
const serviceWorkerUrl = 'https://blr.test/blr/coi-serviceworker.js';

function createBrowser({
  href = baseHref,
  isolated = false,
  topLevel = true,
  topIsolated = false,
  topIsolationThrows = false,
  controller = false,
  registration = null,
  storage = new Map(),
  storageThrows = false,
  workerState = 'activated',
} = {}) {
  const events = [];
  const timers = new Map();
  const workerListeners = new Map();
  let nextTimer = 1;
  let registerCalls = 0;
  let registrationUrl;
  let registrationOptions;
  let currentHref = href;
  const ownWorker = {
    scriptURL: serviceWorkerUrl,
    state: workerState,
    addEventListener(type, listener) {
      const listeners = workerListeners.get(type) ?? [];
      listeners.push(listener);
      workerListeners.set(type, listeners);
    },
  };
  const ownRegistration = registration ?? {
    scope: 'https://blr.test/blr/',
    active: ownWorker,
    waiting: null,
    installing: null,
  };
  const serviceWorker = {
    get controller() {
      return controller ? { scriptURL: serviceWorkerUrl } : null;
    },
    async getRegistration() { return registration; },
    async register(url, options) {
      registerCalls++;
      registrationUrl = url;
      registrationOptions = options;
      return ownRegistration;
    },
  };
  const location = {
    get href() { return currentHref; },
    set href(value) { currentHref = value; },
    get pathname() { return new URL(currentHref).pathname; },
    get search() { return new URL(currentHref).search; },
    reload() { events.push({ type: 'reload', href: currentHref }); },
    replace(url) {
      events.push({ type: 'replace', href: url });
      currentHref = url;
    },
  };
  const history = {
    state: { keep: 'history-state' },
    replaceState(state, _title, url) {
      events.push({ type: 'replaceState', state, href: url });
      this.state = state;
      currentHref = new URL(url, currentHref).href;
    },
  };
  const parent = {
    get crossOriginIsolated() {
      if (topIsolationThrows) throw new Error('cross-origin ancestor');
      return topIsolated;
    },
  };
  const window = {
    isSecureContext: true,
    get crossOriginIsolated() { return isolated; },
    parent: topLevel ? null : parent,
    top: topLevel ? null : parent,
    history,
    addEventListener() {},
  };
  window.parent = topLevel ? window : parent;
  window.top = topLevel ? window : parent;
  const sessionStorage = {
    getItem(key) {
      if (storageThrows) throw new Error('blocked');
      return storage.get(key) ?? null;
    },
    removeItem(key) {
      if (storageThrows) throw new Error('blocked');
      storage.delete(key);
    },
    setItem(key, value) {
      if (storageThrows) throw new Error('blocked');
      storage.set(key, value);
    },
  };
  const document = {
    currentScript: { src: scriptUrl },
    querySelector() { return null; },
  };
  const sandbox = {
    window,
    navigator: { serviceWorker },
    document,
    location,
    history,
    sessionStorage,
    URL,
    SharedArrayBuffer,
    setTimeout(callback, delay) {
      const id = nextTimer++;
      timers.set(id, { callback, delay });
      return id;
    },
    clearTimeout(id) { timers.delete(id); },
    Error,
    Promise,
  };
  vm.runInNewContext(source, sandbox, { filename: 'web/site/isolation.js' });
  return {
    events,
    timers,
    storage,
    workerListeners,
    window,
    location,
    history,
    get registerCalls() { return registerCalls; },
    get registrationUrl() { return registrationUrl; },
    get registrationOptions() { return registrationOptions; },
    emitStateChange() {
      for (const listener of workerListeners.get('statechange') ?? []) listener();
    },
  };
}

const tick = () => new Promise(resolve => setImmediate(resolve));
const rejectedMessage = async (browser, promise, { fireTimers = true } = {}) => {
  await tick();
  if (fireTimers) {
    for (const timer of browser.timers.values()) timer.callback();
  }
  return promise.then(
    () => assert.fail('expected isolation setup to reject'),
    error => String(error?.message ?? error),
  );
};

test('bootstrap performs one changed-URL navigation and keeps the original URL bytes', async () => {
  const browser = createBrowser({ storageThrows: true });
  await tick();

  assert.equal(browser.registerCalls, 1);
  assert.equal(browser.registrationUrl, serviceWorkerUrl);
  assert.equal(browser.registrationOptions.scope, '/blr/');
  assert.equal(browser.registrationOptions.updateViaCache, 'none');
  const navigation = browser.events.find(event => event.type === 'replace');
  assert.ok(navigation, JSON.stringify(browser.events));
  assert.equal(navigation.href,
    'https://blr.test/blr/runtime-frame.html?lang=rust&run=a%2Fb&__blr_coi_setup=1#scene');
  assert.equal(browser.events.some(event => event.type === 'reload'), false);
});

test('attempt marker is removed from a failed navigation and gives distinct controller diagnostics', async () => {
  const failedUrl = `${baseHref.replace('#scene', '&__blr_coi_setup=1#scene')}`;
  for (const [controller, diagnostic] of [
    [false, /did not route.*service worker/i],
    [true, /embedding page or browser policy/i],
  ]) {
    const browser = createBrowser({ href: failedUrl, controller });
    const message = await rejectedMessage(browser, browser.window.blrIsolationReady, { fireTimers: true });
    assert.match(message, diagnostic);
    assert.equal(browser.location.href, baseHref);
    assert.equal(browser.events.filter(event => event.type === 'replaceState').length, 1);
    assert.equal(browser.registerCalls, 0);
    assert.equal(browser.events.some(event => event.type === 'reload' || event.type === 'replace'), false);
    assert.equal(browser.events.at(-1).state, browser.history.state);
  }
});

test('an incoming reserved marker is a spent attempt; a later manual load may retry', async () => {
  const attemptedHref = baseHref.replace('#scene', '&__blr_coi_setup=1#scene');
  const spent = createBrowser({ href: attemptedHref });
  assert.match(await rejectedMessage(spent, spent.window.blrIsolationReady), /did not route.*service worker/i);
  assert.equal(spent.location.href, baseHref);
  assert.equal(spent.registerCalls, 0);
  assert.equal(spent.events.some(event => event.type === 'reload' || event.type === 'replace'), false);

  const manualRetry = createBrowser({ href: spent.location.href });
  await tick();
  assert.equal(manualRetry.registerCalls, 1);
  assert.equal(manualRetry.events.filter(event => event.type === 'replace').length, 1);
});

test('a direct URL with the reserved marker is cleaned before failure and permits manual retry', async () => {
  const reservedUrl = 'https://blr.test/blr/?__blr_coi_setup=1#x';
  const spent = createBrowser({ href: reservedUrl });
  assert.match(await rejectedMessage(spent, spent.window.blrIsolationReady), /did not route.*service worker/i);
  assert.equal(spent.location.href, 'https://blr.test/blr/#x');
  assert.equal(spent.events.filter(event => event.type === 'replaceState').length, 1);
  assert.equal(spent.events.some(event => event.type === 'reload' || event.type === 'replace'), false);

  const manualRetry = createBrowser({ href: spent.location.href });
  await tick();
  assert.equal(manualRetry.registerCalls, 1);
  assert.equal(manualRetry.events.filter(event => event.type === 'replace').length, 1);
});

test('isolated arrival removes the reserved marker and preserves history state', async () => {
  const attemptedHref = baseHref.replace('#scene', '&__blr_coi_setup=1#scene');
  const browser = createBrowser({ href: attemptedHref, isolated: true });
  const result = await browser.window.blrIsolationReady;
  assert.equal(result.crossOriginIsolated, true);
  assert.equal(browser.location.href, baseHref);
  assert.equal(browser.history.state.keep, 'history-state');
  assert.equal(browser.registerCalls, 0);
});

test('marker insertion preserves duplicate parameters and an empty question mark', async () => {
  for (const href of [
    'https://blr.test/blr/?tag=one&tag=two%20words#anchor',
    'https://blr.test/blr/?#anchor',
    'https://blr.test/blr/#anchor',
  ]) {
    const browser = createBrowser({ href });
    await tick();
    const markedHref = browser.events.find(event => event.type === 'replace')?.href;
    assert.ok(markedHref, JSON.stringify(browser.events));
    const marker = createBrowser({ href: markedHref, controller: true });
    await rejectedMessage(marker, marker.window.blrIsolationReady);
    assert.equal(marker.location.href, href, `URL round trip for ${href}`);
    assert.equal(marker.history.state.keep, 'history-state');
  }
});

test('hard refresh ignores a stale legacy session marker and starts one new attempt', async () => {
  const legacyKey = 'blr-coi-reload:/blr/:/blr/runtime-frame.html?lang=rust&run=a%2Fb';
  const storage = new Map([[legacyKey, '1']]);
  const browser = createBrowser({ storage });
  await tick();

  assert.equal(browser.registerCalls, 1);
  assert.equal(browser.events.filter(event => event.type === 'replace').length, 1);
  assert.equal(browser.events.some(event => event.type === 'reload'), false);
  assert.equal(storage.has(legacyKey), false);
});

test('known nonisolated ancestor fails; isolated or unknown embeds get the appropriate path', async () => {
  const nested = createBrowser({ topLevel: false });
  const nestedMessage = await rejectedMessage(nested, nested.window.blrIsolationReady);
  assert.match(nestedMessage, /top-level page is not cross-origin isolated/i);
  assert.match(nestedMessage, /https:\/\/blr\.test\/blr\//);
  assert.equal(nested.registerCalls, 0);
  assert.equal(nested.events.length, 0);

  const delegated = createBrowser({ topLevel: false, isolated: true });
  const result = await delegated.window.blrIsolationReady;
  assert.equal(result.crossOriginIsolated, true);
  assert.equal(result.sharedArrayBuffer, true);
  assert.equal(delegated.registerCalls, 0);

  const childNeedsSetup = createBrowser({ topLevel: false, topIsolated: true });
  await tick();
  assert.equal(childNeedsSetup.registerCalls, 1);
  assert.equal(childNeedsSetup.events.some(event => event.type === 'replace'), true);

  const crossOriginParent = createBrowser({ topLevel: false, topIsolationThrows: true });
  await tick();
  assert.equal(crossOriginParent.registerCalls, 1);
  assert.equal(crossOriginParent.events.some(event => event.type === 'replace'), true);
});

test('same-script registration is accepted and foreign inherited registration is actionable', async () => {
  const own = createBrowser({
    registration: {
      scope: 'https://blr.test/blr/',
      active: { scriptURL: serviceWorkerUrl, state: 'activated' },
      waiting: null,
      installing: null,
    },
  });
  await tick();
  assert.equal(own.registerCalls, 1);

  const foreign = createBrowser({
    registration: {
      scope: 'https://blr.test/',
      active: { scriptURL: 'https://blr.test/host-worker.js', state: 'activated' },
      waiting: null,
      installing: null,
    },
  });
  assert.match(await rejectedMessage(foreign, foreign.window.blrIsolationReady), /another service worker already owns \/blr\//);
  assert.equal(foreign.registerCalls, 0);
});

test('service-worker activation timeout remains bounded', async () => {
  const browser = createBrowser({ workerState: 'activating' });
  await tick();
  const activationTimer = [...browser.timers.values()].find(timer => timer.delay === 10000);
  assert.ok(activationTimer, 'activation wait uses a finite timeout');
  activationTimer.callback();
  assert.match(await rejectedMessage(browser, browser.window.blrIsolationReady), /activation timed out/i);
  assert.equal(browser.events.some(event => event.type === 'replace' || event.type === 'reload'), false);
});
