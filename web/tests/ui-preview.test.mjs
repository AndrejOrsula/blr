import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { createHash } from "node:crypto";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const appPath = fileURLToPath(new URL("../site/app.js", import.meta.url));
const viewerPath = fileURLToPath(new URL("../site/scene-viewer.js", import.meta.url));
const appSource = await readFile(appPath, "utf8");
const viewerSource = await readFile(viewerPath, "utf8");
const { createScenePreview } = await import(`data:text/javascript;base64,${Buffer.from(viewerSource).toString("base64")}`);
let appTestId = 0;

class Element {
  constructor(tagName, ownerDocument) {
    this.tagName = tagName;
    this.ownerDocument = ownerDocument;
    this.children = [];
    this.attributes = new Map();
    this.listeners = new Map();
    this.dataset = {};
    this.style = {};
    this.hidden = false;
    this.disabled = false;
    this.value = "";
    this.textContent = "";
    this.scrollTop = 0;
    this.scrollHeight = 0;
    this.selectionStart = 0;
    this.selectionEnd = 0;
  }
  append(...children) { for (const child of children) this.add(child); }
  prepend(...children) { for (const child of [...children].reverse()) this.add(child, true); }
  add(child, first = false) {
    child.parentNode = this;
    if (first) this.children.unshift(child);
    else this.children.push(child);
  }
  remove() {
    if (this.parentNode) this.parentNode.children = this.parentNode.children.filter((child) => child !== this);
    this.parentNode = undefined;
  }
  replaceChildren(...children) { this.children = []; this.append(...children); }
  setAttribute(name, value) { this.attributes.set(name, String(value)); }
  removeAttribute(name) { this.attributes.delete(name); }
  addEventListener(name, listener, options = {}) {
    const listeners = this.listeners.get(name) ?? [];
    listeners.push({ listener, once: options.once === true });
    this.listeners.set(name, listeners);
  }
  dispatch(name) {
    const listeners = this.listeners.get(name) ?? [];
    this.listeners.set(name, listeners.filter((entry) => !entry.once));
    for (const { listener } of listeners) listener({ type: name, preventDefault() {} });
  }
  click() { this.dispatch("click"); }
  querySelector() { return this.queryChild ??= new Element("span", this.ownerDocument); }
  get lastChild() { return this.children.at(-1); }
  getContext() { return this.ownerDocument.webgl ? {} : null; }
  focus() {}
  setRangeText(value, start, end) { this.value = `${this.value.slice(0, start)}${value}${this.value.slice(end)}`; }
  scrollIntoView() {}
}

class ModelViewer extends Element {
  constructor(document) { super("model-viewer", document); }
  set src(value) {
    this._src = value;
    if (this.ownerDocument.viewerOutcome !== "pending") {
      const outcome = this.ownerDocument.viewerOutcome;
      queueMicrotask(() => this.dispatch(outcome));
    }
  }
  get src() { return this._src; }
  getCameraOrbit() { return { theta: 0, phi: 1, radius: 3 }; }
  getCameraTarget() { return { x: 0, y: 0, z: 0 }; }
  jumpCameraToGoal() {}
}

function createDocument() {
  const document = {
    webgl: true,
    viewerOutcome: "pending",
    nodes: new Map(),
    defaultView: null,
    createElement(tagName) {
      const element = tagName === "model-viewer" ? new ModelViewer(document) : new Element(tagName, document);
      return element;
    },
    querySelector(selector) {
      if (selector === "#preview-host model-viewer") {
        const host = document.nodes.get("#preview-host");
        const visit = (node) => node?.tagName === "model-viewer" || node?.children.some(visit);
        return visit(host) ? findViewer(host) : null;
      }
      if (!document.nodes.has(selector)) document.nodes.set(selector, new Element(selector, document));
      return document.nodes.get(selector);
    },
  };
  const listeners = new Map();
  const window = {
    document,
    URL,
    crossOriginIsolated: true,
    blrIsolationReady: Promise.resolve(),
    customElements: { get: (name) => name === "model-viewer" ? ModelViewer : undefined },
    addEventListener(name, listener) { const list = listeners.get(name) ?? []; list.push(listener); listeners.set(name, list); },
    removeEventListener(name, listener) { listeners.set(name, (listeners.get(name) ?? []).filter((item) => item !== listener)); },
    setTimeout,
    clearTimeout,
  };
  document.defaultView = window;
  return { document, window };
}

function findViewer(node) {
  if (node?.tagName === "model-viewer") return node;
  for (const child of node?.children ?? []) {
    const found = findViewer(child);
    if (found) return found;
  }
  return null;
}

async function setupApp({ outcome = "load", webgl = true, scene = { schema: "blr-scene-v1", objects: [{
  name: "Triangle", positions: [[0, 0, 0], [1, 0, 0], [0, 1, 0]], triangles: [[0, 1, 2]], color: [1, 0, 0, 1],
}] } } = {}) {
  const { document, window } = createDocument();
  document.webgl = webgl;
  document.viewerOutcome = outcome;
  globalThis.document = document;
  globalThis.window = window;
  globalThis.localStorage = { getItem: () => null, setItem() {}, removeItem() {} };
  globalThis.Worker = class Worker {};
  const helper = new TextEncoder().encode("// test helper");
  const helperSha256 = createHash("sha256").update(helper).digest("hex");
  const library = new Uint8Array([1]);
  const librarySha256 = createHash("sha256").update(library).digest("hex");
  const manifest = {
    schema: "blr-rust-demo-examples-v2", helperModule: "blr_demo.rs", helperSha256,
    compilerTarget: "wasm32-wasip1",
    authoringLibrary: {
      file: "libblr.rlib", bytes: library.byteLength, sha256: librarySha256, compilerVersion: "rustc 1.83.0-dev",
      target: "wasm32-wasip1", rustcAssetSha256: "b".repeat(64), sysrootAssetSha256: "c".repeat(64),
    },
    examples: [{ id: "one", title: "One", rustEntryPoint: "scene", source: "pub fn scene() {}" }],
  };
  globalThis.__uiInputs = { manifest, examples: manifest.examples, helper, helperText: "// test helper", helperSha256, library, librarySha256 };

  const validBoundary = {
    wasmImports: ["wasi_snapshot_preview1.fd_write"], memoryMaxBytes: 1024,
    preopens: 0, workerTerminated: true, termination: "completed",
  };
  globalThis.__uiRunOutput = { scene };
  const transformed = appSource
    .replace('import("./compiler.js")', 'Promise.resolve({ compileRust: async () => ({ ok: true, exitCode: 0, stage: "run", compilerVersion: "test", stdout: "BLR_SCENE_COMMANDS {\\"schema\\":\\"blr-scene-commands-v1\\",\\"objects\\":[]}", guestBoundary: globalThis.__uiBoundary }) })')
    .replace('import("./blender-runner.js")', 'Promise.resolve({ runBlenderScene: async () => globalThis.__uiRunOutput, runPythonScene: async () => globalThis.__uiRunOutput })')
    .replace('import("./scene-viewer.js")', 'Promise.resolve({ createScenePreview: (host) => globalThis.__uiCreatePreview(host) })')
    .replace('import("./compiler-inputs.js")', 'Promise.resolve({ loadExampleInputs: async () => globalThis.__uiInputs })')
    .replace('import("./gui-capability.js")', 'Promise.resolve({ checkBlenderCapability: async () => ({ supported: false, code: "webgpu_unavailable", reason: "none" }) })')
    .replace("void prepare();", "globalThis.__uiPrepare = prepare();")
    .replace("get ready() { return ready; },", "get ready() { return ready; }, run: runCurrentSource,");
  globalThis.__uiBoundary = validBoundary;
  globalThis.__uiCreatePreview = (host) => createScenePreview(host, { loadViewer: async () => {} });
  await import(`data:text/javascript;base64,${Buffer.from(transformed).toString("base64")}#ui-${++appTestId}`);
  await globalThis.__uiPrepare;
  return { document, window, app: window.__blrPlayground };
}

test("the app waits for viewer readiness and reports the loaded preview", async () => {
  const { document, app } = await setupApp({ outcome: "load" });
  await app.run();
  assert.equal(document.querySelector("#preview-badge").textContent, "Preview ready");
  assert.equal(document.querySelector("#phase").textContent, "Complete");
  assert.equal(document.querySelector("#orbit-left").disabled, false);
  assert.equal(document.querySelector("#download-scene").disabled, false);
});

test("late viewer failure updates app status and leaves the GLB download enabled", async () => {
  const { document, app } = await setupApp({ outcome: "error" });
  await app.run();
  assert.equal(document.querySelector("#preview-badge").textContent, "Mesh ready · viewer unavailable");
  assert.equal(document.querySelector("#phase").textContent, "Complete · download available");
  assert.equal(document.querySelector("#stage-preview").dataset.state, "complete");
  assert.equal(document.querySelector("#orbit-left").disabled, true);
  assert.equal(document.querySelector("#download-scene").disabled, false);
});

test("WebGL fallback and empty scenes complete without claiming an interactive preview", async () => {
  const fallback = await setupApp({ webgl: false });
  await fallback.app.run();
  assert.equal(fallback.document.querySelector("#preview-badge").textContent, "Mesh ready · viewer unavailable");
  assert.equal(fallback.document.querySelector("#download-scene").disabled, false);

  const empty = await setupApp({ scene: { schema: "blr-scene-v1", objects: [] } });
  await empty.app.run();
  assert.equal(empty.document.querySelector("#preview-badge").textContent, "Empty scene · run complete");
  assert.equal(empty.document.querySelector("#stat-objects").textContent, "0");
  assert.equal(empty.document.querySelector("#download-scene").disabled, true);
});

test("cancel clears a pending generation and ignores its late load event", async () => {
  const { document, app } = await setupApp({ outcome: "pending" });
  const running = app.run();
  for (let attempt = 0; attempt < 20 && !findViewer(document.querySelector("#preview-host")); attempt += 1) {
    await new Promise((resolve) => setImmediate(resolve));
  }
  const staleViewer = findViewer(document.querySelector("#preview-host"));
  assert.ok(staleViewer, "viewer was mounted before cancellation");
  document.querySelector("#cancel-button").click();
  await running;
  staleViewer.dispatch("load");
  assert.equal(document.querySelector("#phase").textContent, "Canceled");
  assert.equal(document.querySelector("#preview-badge").textContent, "Waiting for a run");
  assert.equal(document.querySelector("#download-scene").disabled, true);
});

test("a newer preview generation ignores load events from the replaced viewer", async () => {
  const { document } = createDocument();
  const host = document.querySelector("#preview-host");
  const preview = createScenePreview(host, { loadViewer: async () => {} });
  const scene = { schema: "blr-scene-v1", objects: [{
    name: "Triangle", positions: [[0, 0, 0], [1, 0, 0], [0, 1, 0]], triangles: [[0, 1, 2]], color: [1, 0, 0, 1],
  }] };
  const first = preview.show(scene);
  await new Promise((resolve) => setImmediate(resolve));
  const staleViewer = findViewer(host);
  const second = preview.show(scene);
  await new Promise((resolve) => setImmediate(resolve));
  const currentViewer = findViewer(host);
  assert.ok(staleViewer);
  assert.ok(currentViewer);
  assert.notEqual(staleViewer, currentViewer);
  await first;
  staleViewer.dispatch("load");
  preview.orbit(0.25);
  assert.match(currentViewer.cameraOrbit, /rad/);
  assert.equal(staleViewer.cameraOrbit, undefined);
  currentViewer.dispatch("load");
  await second;
  assert.ok(preview.artifact());
  preview.dispose();
});

test("clear releases a show waiting for the viewer module", async () => {
  const { document } = createDocument();
  const preview = createScenePreview(document.querySelector("#preview-host"), { loadViewer: () => new Promise(() => {}) });
  const scene = { schema: "blr-scene-v1", objects: [{
    name: "Triangle", positions: [[0, 0, 0], [1, 0, 0], [0, 1, 0]], triangles: [[0, 1, 2]], color: [1, 0, 0, 1],
  }] };
  const pending = preview.show(scene);
  preview.clear();
  await pending;
  assert.equal(preview.artifact(), undefined);
  preview.dispose();
});

test("an old module completion cannot settle the current preview generation", async () => {
  const { document } = createDocument();
  let releaseFirstModule;
  let moduleCalls = 0;
  const preview = createScenePreview(document.querySelector("#preview-host"), {
    loadViewer: () => ++moduleCalls === 1 ? new Promise((resolve) => { releaseFirstModule = resolve; }) : Promise.resolve(),
  });
  const scene = { schema: "blr-scene-v1", objects: [{
    name: "Triangle", positions: [[0, 0, 0], [1, 0, 0], [0, 1, 0]], triangles: [[0, 1, 2]], color: [1, 0, 0, 1],
  }] };
  const oldGeneration = preview.show(scene);
  await new Promise((resolve) => setImmediate(resolve));
  const currentGeneration = preview.show(scene);
  await new Promise((resolve) => setImmediate(resolve));
  const currentViewer = findViewer(document.querySelector("#preview-host"));
  assert.ok(currentViewer);
  let currentSettled = false;
  const currentComplete = currentGeneration.then(() => { currentSettled = true; });
  releaseFirstModule();
  await oldGeneration;
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(currentSettled, false);
  currentViewer.dispatch("load");
  await currentComplete;
  assert.equal(currentSettled, true);
  preview.dispose();
});
