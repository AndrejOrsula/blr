import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { createHash } from "node:crypto";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const appPath = fileURLToPath(new URL("../site/app.js", import.meta.url));
const viewerPath = fileURLToPath(new URL("../site/scene-viewer.js", import.meta.url));
const highlightSource = await readFile(new URL("../site/syntax-highlight.js", import.meta.url), "utf8");
const appSource = (await readFile(appPath, "utf8")).replace('"./syntax-highlight.js"', JSON.stringify(`data:text/javascript;base64,${Buffer.from(highlightSource).toString("base64")}`));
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
  get textContent() { return this.children.length ? this.children.map(child => child.textContent).join("") : this._text ?? ""; }
  set textContent(value) { this.children = []; this._text = String(value); }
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
    createTextNode(text) { const node = new Element("#text", document); node.textContent = text; return node; },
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

async function setupApp({ outcome = "load", webgl = true, compile, runtime, scene = { schema: "blr-scene-v1", objects: [{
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
    examples: [{ id: "one", title: "One", rustEntryPoint: "scene", source: "pub fn scene() {}", pythonSource: "import bpy", languages: ["rust", "python"] }],
  };
  globalThis.__uiInputs = { manifest, examples: manifest.examples, helper, helperText: "// test helper", helperSha256, library, librarySha256 };

  const validBoundary = {
    wasmImports: ["wasi_snapshot_preview1.fd_write"], memoryMaxBytes: 1024,
    preopens: 0, workerTerminated: true, termination: "completed",
  };
  globalThis.__uiRunOutput = { scene };
  const transformed = appSource
    .replace('import("./compiler.js")', 'Promise.resolve({ compileRust: (...args) => globalThis.__uiCompile(...args) })')
    .replace('import("./blender-runner.js")', 'Promise.resolve({ runBlenderScene: (...args) => globalThis.__uiRuntime(...args), runPythonScene: (...args) => globalThis.__uiRuntime(...args) })')
    .replace('import("./scene-viewer.js")', 'Promise.resolve({ createScenePreview: (host) => globalThis.__uiCreatePreview(host) })')
    .replace('import("./compiler-inputs.js")', 'Promise.resolve({ loadExampleInputs: async () => globalThis.__uiInputs })')
    .replace('import("./gui-capability.js")', 'Promise.resolve({ checkBlenderCapability: async () => ({ supported: false, code: "webgpu_unavailable", reason: "none" }) })')
    .replace("void prepare();", "globalThis.__uiPrepare = prepare();")
    .replace("get ready() { return ready; },", "get ready() { return ready; }, run: runCurrentSource,");
  globalThis.__uiCompile = compile ?? (async (source, options) => {
    options.onStatus("Running compiled Rust guest");
    return { ok: true, exitCode: 0, stage: "run", compilerVersion: "test",
      stdout: 'BLR_SCENE_COMMANDS {"schema":"blr-scene-commands-v1","objects":[]}', guestBoundary: validBoundary };
  });
  globalThis.__uiRuntime = runtime ?? (async () => globalThis.__uiRunOutput);
  globalThis.__uiBoundary = validBoundary;
  globalThis.__uiCreatePreview = (host) => (globalThis.__uiPreview = createScenePreview(host, { loadViewer: async () => {} }));
  await import(`data:text/javascript;base64,${Buffer.from(transformed).toString("base64")}#ui-${++appTestId}`);
  await globalThis.__uiPrepare;
  return { document, window, app: window.__blrPlayground };
}

test("the app waits for viewer readiness and reports the loaded preview", async () => {
  const { document, app } = await setupApp({ outcome: "load" });
  await app.run();
  assert.match(document.querySelector("#preview-badge").textContent, /ready/i);
  assert.equal(document.querySelector("#phase").dataset.state, "ready");
  assert.equal(document.querySelector("#orbit-left").disabled, false);
  assert.equal(document.querySelector("#download-scene").disabled, false);
});

test("late viewer failure updates app status and leaves the GLB download enabled", async () => {
  const { document, app } = await setupApp({ outcome: "error" });
  await app.run();
  assert.match(document.querySelector("#preview-badge").textContent, /viewer unavailable/i);
  assert.equal(document.querySelector("#phase").dataset.state, "ready");
  assert.equal(document.querySelector("#stage-preview").dataset.state, "complete");
  assert.equal(document.querySelector("#orbit-left").disabled, true);
  assert.equal(document.querySelector("#download-scene").disabled, false);
});

test("WebGL fallback and empty scenes complete without claiming an interactive preview", async () => {
  const fallback = await setupApp({ webgl: false });
  await fallback.app.run();
  assert.match(fallback.document.querySelector("#preview-badge").textContent, /viewer unavailable/i);
  assert.equal(fallback.document.querySelector("#download-scene").disabled, false);

  const empty = await setupApp({ scene: { schema: "blr-scene-v1", objects: [] } });
  await empty.app.run();
  assert.match(empty.document.querySelector("#preview-badge").textContent, /empty scene/i);
  assert.equal(empty.document.querySelector("#phase").dataset.state, "ready");
  assert.equal(empty.document.querySelector("#stat-objects").textContent, "0");
  assert.equal(empty.document.querySelector("#download-scene").disabled, true);
  const pending = empty.app.run();
  empty.document.querySelector("#cancel-button").click();
  await pending;
  assert.doesNotMatch(empty.document.querySelector("#runtime-note").textContent, /preview.*available/i);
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
  const frozen = metrics(document);
  staleViewer.dispatch("load");
  assert.deepEqual(metrics(document), frozen);
  for (const value of frozen) assert.match(value, duration);
  assert.match(document.querySelector("#phase").textContent, /cancel/i);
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

const metrics = document => ["compile", "guest", "blender", "preview"].map(name => document.querySelector(`#metric-${name}`).textContent);
const duration = /^\d+\.\d{2} s$/;

test("run metrics cover success and empty scenes, freeze, and skip Rust phases for Python", async () => {
  for (const objects of [undefined, []]) {
    const { document, app } = await setupApp(objects ? { scene: { schema: "blr-scene-v1", objects } } : {});
    await app.run();
    for (const value of metrics(document)) assert.match(value, duration);
    const frozen = metrics(document);
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(metrics(document), frozen);
    const language = document.querySelector("#language-select");
    language.value = "python";
    language.dispatch("change");
    await app.run();
    assert.deepEqual(metrics(document).slice(0, 2), ["—", "—"]);
    for (const value of metrics(document).slice(2)) assert.match(value, duration);
  }
});

test("metrics reset only for accepted runs and freeze on failure and cancellation", async () => {
  const { document, app } = await setupApp();
  await app.run();
  const complete = metrics(document);
  const editor = document.querySelector("#source-editor");
  editor.value = "x".repeat(256 * 1024 + 1);
  await app.run();
  assert.deepEqual(metrics(document), complete, "preflight failure preserves previous metrics");
  editor.value = "pub fn scene() {}";
  let release;
  let lateStatus;
  globalThis.__uiCompile = (source, options) => {
    lateStatus = options.onStatus;
    return new Promise(resolve => { release = resolve; });
  };
  const pending = app.run();
  assert.deepEqual(metrics(document), ["—", "—", "—", "—"]);
  document.querySelector("#cancel-button").click();
  assert.match(document.querySelector("#runtime-note").textContent, /previous GLB preview is still available/i);
  const canceled = metrics(document);
  assert.match(canceled[0], duration);
  assert.deepEqual(canceled.slice(1), ["—", "—", "—"]);
  lateStatus("Running compiled Rust guest");
  release({ ok: false, stage: "compile", exitCode: 1 });
  await pending;
  assert.deepEqual(metrics(document), canceled, "late callbacks cannot change frozen metrics");
  globalThis.__uiCompile = async () => { throw new Error("compile failed"); };
  await app.run();
  assert.equal(document.querySelector("#phase").textContent, "Run failed");
  assert.match(metrics(document)[0], duration);
  assert.deepEqual(metrics(document).slice(1), ["—", "—", "—"]);
  const failed = metrics(document);
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(metrics(document), failed);
});

test("Blender and preview failures freeze only entered phase metrics", async () => {
  const { document, app } = await setupApp({ runtime: async () => { throw new Error("Blender failed"); } });
  await app.run();
  assert.equal(document.querySelector("#phase").textContent, "Run failed");
  for (const value of metrics(document).slice(0, 3)) assert.match(value, duration);
  assert.equal(metrics(document)[3], "—");
  const frozen = metrics(document);
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(metrics(document), frozen);
  const previewFailure = await setupApp();
  // A malformed mesh fails in the actual preview builder.
  globalThis.__uiRunOutput = { scene: { objects: [{ positions: null }] } };
  await previewFailure.app.run();
  assert.equal(previewFailure.document.querySelector("#phase").textContent, "Run failed");
  for (const value of metrics(previewFailure.document)) assert.match(value, duration);
});

const sizes = document => ["wasm", "commands", "glb"].map(name => document.querySelector(`#metric-${name}`).textContent);
const glbSize = () => {
  const bytes = globalThis.__uiPreview.artifact().size;
  return bytes < 1024 ? `${bytes} B` : `${(bytes / 1024).toFixed(1)} KiB`;
};
const commandsWith = name => `{"schema":"blr-scene-commands-v1","objects":[{"kind":"cube","name":${JSON.stringify(name)}}]}`;

test("byte metrics show the run's guest Wasm, scene-command and GLB sizes", async () => {
  const commands = commandsWith("é");
  let wasmByteLength = 1536;
  const { document, app } = await setupApp({ compile: async (source, options) => {
    options.onStatus("Running compiled Rust guest");
    return { ok: true, exitCode: 0, stage: "run", compilerVersion: "test", wasmByteLength,
      stdout: `BLR_SCENE_COMMANDS ${commands}`, guestBoundary: globalThis.__uiBoundary };
  } });
  await app.run();
  assert.equal(document.querySelector("#phase").dataset.state, "ready");
  // Scene-command bytes are the UTF-8 length of the validated JSON, not its UTF-16 length.
  assert.equal(new TextEncoder().encode(commands).byteLength, commands.length + 1);
  assert.deepEqual(sizes(document), ["1.5 KiB", `${commands.length + 1} B`, glbSize()]);
  assert.match(sizes(document)[2], /^\d+(?: B|\.\d KiB)$/);
  for (const [bytes, expected] of [[1023, "1023 B"], [1024, "1.0 KiB"], [1024 * 1024 - 1, "1.0 MiB"], [5 * 1024 * 1024 + 300 * 1024, "5.3 MiB"]]) {
    wasmByteLength = bytes;
    await app.run();
    assert.equal(sizes(document)[0], expected);
  }
  const language = document.querySelector("#language-select");
  language.value = "python";
  language.dispatch("change");
  await app.run();
  assert.equal(document.querySelector("#phase").dataset.state, "ready");
  assert.deepEqual(sizes(document), ["—", "—", glbSize()], "Python runs have no guest module or scene commands");
});

test("byte metrics reset per run, freeze, and stay empty for values a run never produced", async () => {
  const { document, app } = await setupApp();
  await app.run();
  const complete = sizes(document);
  assert.match(complete[1], /^\d+ B$/);
  assert.equal(complete[0], "—", "a result without a module size shows no guest Wasm bytes");
  const editor = document.querySelector("#source-editor");
  editor.value = "x".repeat(256 * 1024 + 1);
  await app.run();
  assert.deepEqual(sizes(document), complete, "preflight failure preserves previous sizes");
  editor.value = "pub fn scene() {}";

  let release;
  globalThis.__uiCompile = () => new Promise(resolve => { release = resolve; });
  const pending = app.run();
  assert.deepEqual(sizes(document), ["—", "—", "—"], "a new run resets every size");
  document.querySelector("#cancel-button").click();
  release({ ok: true, exitCode: 0, stage: "run", compilerVersion: "test", wasmByteLength: 4096,
    stdout: `BLR_SCENE_COMMANDS ${commandsWith("late")}`, guestBoundary: globalThis.__uiBoundary });
  await pending;
  assert.deepEqual(sizes(document), ["—", "—", "—"], "a canceled run's late result cannot write sizes");

  globalThis.__uiCompile = async () => ({ ok: false, stage: "run", exitCode: 1, wasmByteLength: 2048, stdout: "", stderr: "panic", guestBoundary: { ...globalThis.__uiBoundary, termination: "error" } });
  await app.run();
  assert.equal(document.querySelector("#phase").textContent, "Run failed");
  assert.deepEqual(sizes(document), ["2.0 KiB", "—", "—"], "a failed guest still reports its compiled module");

  globalThis.__uiCompile = async () => ({ ok: true, exitCode: 0, stage: "run", compilerVersion: "test", wasmByteLength: 100,
    stdout: `BLR_SCENE_COMMANDS ${commandsWith("rejected")}`, guestBoundary: globalThis.__uiBoundary });
  let releaseRuntime;
  globalThis.__uiRuntime = () => new Promise((resolve, reject) => { releaseRuntime = reject; });
  const rejected = app.run();
  await new Promise(resolve => setImmediate(resolve));
  const validated = sizes(document);
  assert.deepEqual(validated, ["100 B", `${commandsWith("rejected").length} B`, "—"]);
  releaseRuntime(new Error("bridge rejected the commands"));
  await rejected;
  assert.equal(document.querySelector("#phase").textContent, "Run failed");
  assert.deepEqual(sizes(document), validated, "sizes freeze when Blender fails");

  globalThis.__uiRuntime = async () => ({ scene: { schema: "blr-scene-v1", objects: [] } });
  await app.run();
  assert.equal(document.querySelector("#phase").dataset.state, "ready");
  assert.equal(sizes(document)[2], "—", "an empty scene has no GLB");
});


test("generic headless runtime output belongs to Blender diagnostics in both languages", async () => {
  const { document, app } = await setupApp({ runtime: async (source, options) => {
    options.onOutput({ stream: "stdout", text: "Blender startup output" });
    return globalThis.__uiRunOutput;
  } });
  for (const language of ["rust", "python"]) {
    const select = document.querySelector("#language-select");
    select.value = language;
    select.dispatch("change");
    await app.run();
    const groups = document.querySelector("#diagnostics").children;
    const group = groups.find(group => group.children[1].textContent.includes("Blender startup output"));
    assert.ok(group);
    assert.match(group.children[0].textContent, /^Blender · /);
  }
});
